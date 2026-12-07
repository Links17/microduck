//! HTTP range reads for runtime components.
//!
//! The installer only ever asks for `(offset, buffer)`, so this source is the
//! HTTP `Range` request and nothing else. A 206 is read at its requested
//! offset; a 200 means the server ignored the range, and the leading bytes are
//! discarded so the caller still gets the slice it asked for. Redirects are
//! followed by the agent, and a 3xx body is never returned as artifact bytes.
//!
//! 429 and 5xx are retried with a bounded backoff. Everything else is a
//! runtime install failure, because a missing or forbidden artifact is not a
//! transport problem the caller can retry its way out of.

use std::io::{self, Read};
use std::time::Duration;

use studio_core::{Error, ErrorCode, Result};
use tracing::warn;
use ureq::{Agent, AgentBuilder};

use super::Source;

const DEFAULT_ATTEMPTS: u32 = 3;
const DEFAULT_BASE_DELAY: Duration = Duration::from_millis(250);
const DEFAULT_MAX_DELAY: Duration = Duration::from_secs(2);
const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_READ_TIMEOUT: Duration = Duration::from_secs(30);
const REDIRECT_LIMIT: u32 = 5;

/// How retryable HTTP failures are handled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RetryPolicy {
    pub attempts: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            attempts: DEFAULT_ATTEMPTS,
            base_delay: DEFAULT_BASE_DELAY,
            max_delay: DEFAULT_MAX_DELAY,
        }
    }
}

/// A blocking HTTP [`Source`].
pub struct HttpSource {
    agent: Agent,
    policy: RetryPolicy,
}

impl Default for HttpSource {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpSource {
    /// An agent with a connect timeout, a read timeout and a bounded redirect
    /// chain. Proxy environment variables are deliberately ignored: the
    /// manifest names the artifact, and a proxy that rewrites it is not part of
    /// the contract this source can verify.
    pub fn new() -> Self {
        let agent = AgentBuilder::new()
            .timeout_connect(DEFAULT_CONNECT_TIMEOUT)
            .timeout_read(DEFAULT_READ_TIMEOUT)
            .redirects(REDIRECT_LIMIT)
            .try_proxy_from_env(false)
            .build();
        Self {
            agent,
            policy: RetryPolicy::default(),
        }
    }

    pub fn with_policy(policy: RetryPolicy) -> Self {
        let mut source = Self::new();
        source.policy = RetryPolicy {
            attempts: policy.attempts.max(1),
            ..policy
        };
        source
    }

    fn send<T>(
        &self,
        url: &str,
        mut call: impl FnMut() -> std::result::Result<T, ureq::Error>,
    ) -> Result<T> {
        let mut delay = self.policy.base_delay;
        for attempt in 0..self.policy.attempts {
            match call() {
                Ok(value) => return Ok(value),
                Err(ureq::Error::Status(code, _))
                    if retryable(code) && attempt + 1 < self.policy.attempts =>
                {
                    warn!(
                        url,
                        code,
                        attempt = attempt + 1,
                        "retrying a runtime download"
                    );
                    std::thread::sleep(delay);
                    delay = delay.saturating_mul(2).min(self.policy.max_delay);
                }
                Err(error) => return Err(http_error(url, error)),
            }
        }
        unreachable!("the last attempt returns or fails")
    }
}

impl Source for HttpSource {
    fn read_at(&mut self, url: &str, offset: u64, buffer: &mut [u8]) -> Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        let end = offset.saturating_add(buffer.len() as u64 - 1);
        let range = format!("bytes={offset}-{end}");
        let response = self.send(url, || self.agent.get(url).set("Range", &range).call())?;
        let status = response.status();
        let content_range = response.header("Content-Range").map(str::to_owned);
        let mut reader = response.into_reader();

        match status {
            206 => {
                if let Some(value) = content_range
                    && let Some(start) = content_range_start(&value)
                    && start != offset
                {
                    return Err(install_error(format!(
                        "{url}: server answered from byte {start}, asked for {offset}"
                    )));
                }
            }
            200 => {
                let skipped = io::copy(&mut (&mut reader).take(offset), &mut io::sink())
                    .map_err(|error| transport_error(url, error))?;
                if skipped < offset {
                    return Ok(0);
                }
            }
            other => {
                return Err(install_error(format!(
                    "{url}: unexpected HTTP status {other} for a range request"
                )));
            }
        }

        let mut read = 0;
        while read < buffer.len() {
            match reader.read(&mut buffer[read..]) {
                Ok(0) => break,
                Ok(count) => read += count,
                Err(error) => return Err(transport_error(url, error)),
            }
        }
        Ok(read)
    }

    fn content_length(&mut self, url: &str) -> Result<Option<u64>> {
        if let Ok(response) = self.send(url, || self.agent.head(url).call())
            && let Some(length) = response
                .header("Content-Length")
                .and_then(|value| value.parse::<u64>().ok())
        {
            return Ok(Some(length));
        }

        let response = self.send(url, || self.agent.get(url).set("Range", "bytes=0-0").call())?;
        let total = response
            .header("Content-Range")
            .and_then(content_range_total);
        Ok(total)
    }
}

fn retryable(status: u16) -> bool {
    status == 429 || (500..=599).contains(&status)
}

fn http_error(url: &str, error: ureq::Error) -> Error {
    match error {
        ureq::Error::Status(status, _) => install_error(format!("{url}: HTTP status {status}")),
        ureq::Error::Transport(transport) => transport_error(url, transport),
    }
}

fn transport_error(url: &str, error: impl std::fmt::Display) -> Error {
    Error::with_code(
        ErrorCode::TransportIo,
        format!("{url}: range read failed: {error}"),
    )
}

fn install_error(message: impl Into<String>) -> Error {
    Error::with_code(ErrorCode::RuntimeInstall, message.into())
}

fn content_range_start(value: &str) -> Option<u64> {
    let (range, _total) = value.strip_prefix("bytes ")?.split_once('/')?;
    let (start, _end) = range.split_once('-')?;
    start.parse().ok()
}

fn content_range_total(value: &str) -> Option<u64> {
    let (range, total) = value.strip_prefix("bytes ")?.split_once('/')?;
    if range.is_empty() || total == "*" {
        return None;
    }
    total.parse().ok()
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;

    use super::*;

    struct Request {
        method: String,
        path: String,
        range: Option<String>,
    }

    struct Response {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    }

    impl Response {
        fn ok(body: impl Into<Vec<u8>>) -> Self {
            Self {
                status: 200,
                headers: Vec::new(),
                body: body.into(),
            }
        }

        fn status(status: u16) -> Self {
            Self {
                status,
                headers: Vec::new(),
                body: Vec::new(),
            }
        }

        fn with_header(mut self, name: &str, value: impl Into<String>) -> Self {
            self.headers.push((name.to_owned(), value.into()));
            self
        }
    }

    fn read_request(stream: &mut TcpStream) -> Option<Request> {
        let mut reader = BufReader::new(stream.try_clone().ok()?);
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let mut parts = line.split_whitespace();
        let method = parts.next()?.to_owned();
        let path = parts.next()?.to_owned();
        let mut range = None;
        loop {
            line.clear();
            if reader.read_line(&mut line).ok()? == 0 {
                break;
            }
            if line == "\r\n" || line == "\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("range")
            {
                range = Some(value.trim().to_owned());
            }
        }
        Some(Request {
            method,
            path,
            range,
        })
    }

    fn write_response(stream: &mut TcpStream, response: Response) {
        let reason = match response.status {
            200 => "OK",
            206 => "Partial Content",
            302 => "Found",
            404 => "Not Found",
            405 => "Method Not Allowed",
            429 => "Too Many Requests",
            500 => "Internal Server Error",
            _ => "Status",
        };
        let mut head = format!(
            "HTTP/1.1 {} {reason}\r\nConnection: close\r\n",
            response.status
        );
        if !response
            .headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        {
            head.push_str(&format!("Content-Length: {}\r\n", response.body.len()));
        }
        for (name, value) in &response.headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&response.body);
        let _ = stream.flush();
    }

    fn serve(handler: impl Fn(&Request) -> Response + Send + 'static) -> (String, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a local listener");
        let address = listener.local_addr().expect("a local address");
        let handle = std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                if let Some(request) = read_request(&mut stream) {
                    let response = handler(&request);
                    write_response(&mut stream, response);
                }
            }
        });
        (format!("http://{address}"), handle)
    }

    fn ranged(request: &Request, body: &[u8]) -> Response {
        let Some(range) = &request.range else {
            return Response::ok(body);
        };
        let Some((start, end)) = range
            .strip_prefix("bytes=")
            .and_then(|value| value.split_once('-'))
        else {
            return Response::status(416);
        };
        let start: u64 = start.parse().unwrap_or(0);
        let end: u64 = end.parse().unwrap_or(body.len() as u64 - 1);
        if start as usize >= body.len() {
            return Response::status(416);
        }
        let end = (end as usize).min(body.len() - 1);
        let slice = body[start as usize..=end].to_vec();
        Response {
            status: 206,
            headers: vec![(
                "Content-Range".to_owned(),
                format!("bytes {start}-{end}/{}", body.len()),
            )],
            body: slice,
        }
    }

    fn source() -> HttpSource {
        HttpSource::with_policy(RetryPolicy {
            attempts: 3,
            base_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(5),
        })
    }

    #[test]
    fn a_range_read_returns_only_the_requested_slice() {
        let (base, _server) = serve(|request| ranged(request, b"0123456789"));
        let mut source = source();
        let mut buffer = [0u8; 4];

        let read = source
            .read_at(&format!("{base}/artifact"), 3, &mut buffer)
            .unwrap();

        assert_eq!(read, 4);
        assert_eq!(&buffer, b"3456");
    }

    #[test]
    fn a_server_that_ignores_range_still_returns_the_requested_slice() {
        let (base, _server) = serve(|_| Response::ok(b"0123456789"));
        let mut source = source();
        let mut buffer = [0u8; 3];

        let read = source
            .read_at(&format!("{base}/artifact"), 7, &mut buffer)
            .unwrap();

        assert_eq!(read, 3);
        assert_eq!(&buffer, b"789");
    }

    #[test]
    fn redirects_are_followed_before_a_body_is_read() {
        let (base, _server) = serve(|request| {
            if request.path == "/redirect" {
                Response::status(302).with_header("Location", "/artifact")
            } else {
                ranged(request, b"payload")
            }
        });
        let mut source = source();
        let mut buffer = [0u8; 7];

        let read = source
            .read_at(&format!("{base}/redirect"), 0, &mut buffer)
            .unwrap();

        assert_eq!(read, 7);
        assert_eq!(&buffer, b"payload");
    }

    #[test]
    fn a_429_is_retried_before_the_body_is_accepted() {
        let attempts = Arc::new(Mutex::new(0u32));
        let counter = attempts.clone();
        let (base, _server) = serve(move |request| {
            let mut count = counter.lock().unwrap();
            *count += 1;
            if *count == 1 {
                Response::status(429)
            } else {
                ranged(request, b"retried")
            }
        });
        let mut source = source();
        let mut buffer = [0u8; 7];

        let read = source
            .read_at(&format!("{base}/artifact"), 0, &mut buffer)
            .unwrap();

        assert_eq!(read, 7);
        assert_eq!(&buffer, b"retried");
        assert_eq!(*attempts.lock().unwrap(), 2);
    }

    #[test]
    fn a_rejected_range_is_an_install_error_not_an_empty_body() {
        let (base, _server) = serve(|_| Response::status(416));
        let mut source = source();
        let mut buffer = [0u8; 4];

        let error = source
            .read_at(&format!("{base}/artifact"), 0, &mut buffer)
            .unwrap_err();

        assert_eq!(error.code(), ErrorCode::RuntimeInstall);
    }

    #[test]
    fn content_length_uses_head_and_falls_back_to_a_range_probe() {
        let (head_base, _head_server) =
            serve(|_| Response::ok(Vec::new()).with_header("Content-Length", "1234"));
        let mut source = source();
        assert_eq!(
            source
                .content_length(&format!("{head_base}/artifact"))
                .unwrap(),
            Some(1234)
        );

        let (probe_base, _probe_server) = serve(|request| {
            if request.method == "HEAD" {
                Response::status(405)
            } else {
                Response::status(206).with_header("Content-Range", "bytes 0-0/4321")
            }
        });
        assert_eq!(
            source
                .content_length(&format!("{probe_base}/artifact"))
                .unwrap(),
            Some(4321)
        );
    }
}
