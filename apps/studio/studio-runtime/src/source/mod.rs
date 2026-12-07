//! Where runtime component bytes come from.
//!
//! [`Source::read_at`] is the transport seam. Taking `(offset, buffer)` makes
//! it the direct analogue of an HTTP `Range: bytes=<offset>-<end>` request, so
//! a resumed download is just a caller that starts at the number of bytes it
//! already persisted. The trait is synchronous on purpose: this slice has no
//! async runtime dependency, every read is bounded by the component size, and
//! the install loop does not care whether the implementation blocks or waits.
//!
//! A real source (W4) owns everything HTTP-shaped:
//!
//! - `Range` requests and `Content-Range` / `206 Partial Content` parsing;
//! - the *total* object length, surfaced by [`Source::content_length`], which
//!   is what lets the installer tell a truncated transfer from an artifact of
//!   the wrong size;
//! - redirects, followed with a hop limit (a 3xx body is never the artifact);
//! - retries and backoff for `429 Too Many Requests` and `5xx`;
//! - read timeouts. A stalled socket is the async analogue of
//!   [`std::io::ErrorKind::WouldBlock`] and surfaces as a retryable install
//!   error.
//!
//! The store currently discards a partial object when a transfer fails, so a
//! new attempt starts at offset zero. When W4 keeps the partial file, it only
//! has to seed the install loop's offset with that file's length: the range
//! seam already exists.

use std::collections::HashMap;

use studio_core::{Error, ErrorCode, Result};

mod http;

pub use http::{HttpSource, RetryPolicy};

/// One readable runtime component, addressed by URL.
pub trait Source {
    /// Read up to `buffer.len()` bytes starting at `offset` from `url`.
    ///
    /// Returns how many bytes were written into `buffer`. `Ok(0)` means the
    /// object ended before `offset`. A short read (`0 < n < buffer.len()`) is
    /// normal; the caller loops until it has the length the manifest names.
    fn read_at(&mut self, url: &str, offset: u64, buffer: &mut [u8]) -> Result<usize>;

    /// Total length of the object, when the transport can report it without
    /// reading the body (HTTP `Content-Length`, or the total in a
    /// `Content-Range` response). `None` means the length is unknown and the
    /// caller must rely on what the body yields.
    fn content_length(&mut self, _url: &str) -> Result<Option<u64>> {
        Ok(None)
    }
}

/// What a [`FakeSource`] does for one URL.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FakeRoute {
    /// Serve the bytes and advertise their length.
    Body(Vec<u8>),
    /// Advertise the full body but stop after `available` bytes, modelling a
    /// transfer that ends early.
    Truncated { body: Vec<u8>, available: u64 },
    /// Serve normally until `after`, then fail with a `WouldBlock`-shaped
    /// error, modelling a read timeout or a stalled socket.
    Stalled { body: Vec<u8>, after: u64 },
    /// Return an HTTP-like failure status such as `429` or `500`.
    Status(u16),
    /// Return a redirect the caller must follow. The fake never follows it, so
    /// a 3xx response can never be mistaken for the artifact.
    Redirect { location: String },
    /// Fail the download as if the local disk filled.
    DiskFull,
}

/// A [`Source`] whose other end is a test.
///
/// The failure modes are the point: a happy-path double would not exercise the
/// checks the store and installer exist to enforce. Use [`FakeSource::serve`]
/// for a good object, and pair [`FakeSource::wrong_hash`] or
/// [`FakeSource::wrong_size`] with a manifest that names a different digest or
/// size to model a corrupt or wrong-sized artifact.
#[derive(Clone, Debug, Default)]
pub struct FakeSource {
    routes: HashMap<String, FakeRoute>,
}

impl FakeSource {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, url: impl Into<String>, route: FakeRoute) {
        self.routes.insert(url.into(), route);
    }

    /// Serve `body` unchanged and advertise its length.
    pub fn serve(&mut self, url: impl Into<String>, body: impl Into<Vec<u8>>) {
        self.insert(url, FakeRoute::Body(body.into()));
    }

    /// Serve `body` unchanged. Pair it with a manifest whose `sha256` names
    /// different bytes for the same URL to model a corrupt object.
    pub fn wrong_hash(&mut self, url: impl Into<String>, body: impl Into<Vec<u8>>) {
        self.serve(url, body);
    }

    /// Serve `body` unchanged. Pair it with a manifest whose `size` differs
    /// from the body to model an artifact of the wrong size.
    pub fn wrong_size(&mut self, url: impl Into<String>, body: impl Into<Vec<u8>>) {
        self.serve(url, body);
    }

    /// Advertise the whole body but only ever deliver `available` bytes.
    pub fn truncated(&mut self, url: impl Into<String>, body: impl Into<Vec<u8>>, available: u64) {
        self.insert_limited(url, body, available, |body, available| {
            FakeRoute::Truncated { body, available }
        });
    }

    /// Serve `after` bytes, then fail every later read with `WouldBlock`.
    pub fn stalled(&mut self, url: impl Into<String>, body: impl Into<Vec<u8>>, after: u64) {
        self.insert_limited(url, body, after, |body, after| FakeRoute::Stalled {
            body,
            after,
        });
    }

    fn insert_limited(
        &mut self,
        url: impl Into<String>,
        body: impl Into<Vec<u8>>,
        limit: u64,
        build: impl FnOnce(Vec<u8>, u64) -> FakeRoute,
    ) {
        self.insert(url, build(body.into(), limit));
    }

    /// Return an HTTP status failure such as `429` or `500`.
    pub fn status(&mut self, url: impl Into<String>, code: u16) {
        self.insert(url, FakeRoute::Status(code));
    }

    /// Return a redirect to `location` instead of following it.
    pub fn redirect(&mut self, url: impl Into<String>, location: impl Into<String>) {
        self.insert(
            url,
            FakeRoute::Redirect {
                location: location.into(),
            },
        );
    }

    /// Fail the download as if the disk under the store filled.
    pub fn disk_full(&mut self, url: impl Into<String>) {
        self.insert(url, FakeRoute::DiskFull);
    }
}

impl Source for FakeSource {
    fn read_at(&mut self, url: &str, offset: u64, buffer: &mut [u8]) -> Result<usize> {
        let route = self.routes.get(url).ok_or_else(|| {
            Error::with_code(
                ErrorCode::RuntimeInstall,
                format!("fake source has no route for {url}"),
            )
        })?;
        match route {
            FakeRoute::Status(code) => Err(status_error(*code)),
            FakeRoute::Redirect { location } => Err(redirect_error(location)),
            FakeRoute::DiskFull => Err(disk_error()),
            FakeRoute::Stalled { body, after } => {
                if offset >= *after {
                    return Err(stall_error());
                }
                Ok(copy_range(
                    body,
                    offset,
                    (*after).min(body.len() as u64),
                    buffer,
                ))
            }
            FakeRoute::Truncated { body, available } => Ok(copy_range(
                body,
                offset,
                (*available).min(body.len() as u64),
                buffer,
            )),
            FakeRoute::Body(body) => Ok(copy_range(body, offset, body.len() as u64, buffer)),
        }
    }

    fn content_length(&mut self, url: &str) -> Result<Option<u64>> {
        let route = self.routes.get(url).ok_or_else(|| {
            Error::with_code(
                ErrorCode::RuntimeInstall,
                format!("fake source has no route for {url}"),
            )
        })?;
        match route {
            FakeRoute::Status(code) => Err(status_error(*code)),
            FakeRoute::Redirect { location } => Err(redirect_error(location)),
            FakeRoute::DiskFull => Err(disk_error()),
            FakeRoute::Body(body)
            | FakeRoute::Truncated { body, .. }
            | FakeRoute::Stalled { body, .. } => Ok(Some(body.len() as u64)),
        }
    }
}

fn copy_range(body: &[u8], offset: u64, limit: u64, buffer: &mut [u8]) -> usize {
    let start = offset.min(limit) as usize;
    let end = (limit as usize).min(body.len());
    if start >= end {
        return 0;
    }
    let len = buffer.len().min(end - start);
    buffer[..len].copy_from_slice(&body[start..start + len]);
    len
}

fn status_error(code: u16) -> Error {
    Error::with_code(
        ErrorCode::RuntimeInstall,
        format!("source returned HTTP {code}"),
    )
}

fn redirect_error(location: &str) -> Error {
    Error::with_code(
        ErrorCode::RuntimeInstall,
        format!("source redirected to {location}; a real source must follow redirects"),
    )
}

fn stall_error() -> Error {
    Error::with_code(
        ErrorCode::RuntimeInstall,
        "source read stalled (WouldBlock)",
    )
}

fn disk_error() -> Error {
    Error::with_code(ErrorCode::RuntimeDisk, "disk full while downloading")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body() -> Vec<u8> {
        b"0123456789".to_vec()
    }

    #[test]
    fn reads_at_an_offset_and_stops_at_eof() {
        let mut source = FakeSource::new();
        source.serve("fake://object", body());
        let mut buffer = [0u8; 4];
        assert_eq!(source.read_at("fake://object", 0, &mut buffer).unwrap(), 4);
        assert_eq!(&buffer, b"0123");
        assert_eq!(source.read_at("fake://object", 8, &mut buffer).unwrap(), 2);
        assert_eq!(&buffer[..2], b"89");
        assert_eq!(source.read_at("fake://object", 10, &mut buffer).unwrap(), 0);
        assert_eq!(source.content_length("fake://object").unwrap(), Some(10));
    }

    #[test]
    fn a_truncated_object_reports_its_full_length_but_stops_early() {
        let mut source = FakeSource::new();
        source.truncated("fake://object", body(), 4);
        assert_eq!(source.content_length("fake://object").unwrap(), Some(10));
        let mut buffer = [0u8; 8];
        assert_eq!(source.read_at("fake://object", 0, &mut buffer).unwrap(), 4);
        assert_eq!(source.read_at("fake://object", 4, &mut buffer).unwrap(), 0);
    }

    #[test]
    fn a_stalled_object_fails_after_the_stall_point() {
        let mut source = FakeSource::new();
        source.stalled("fake://object", body(), 3);
        let mut buffer = [0u8; 8];
        assert_eq!(source.read_at("fake://object", 0, &mut buffer).unwrap(), 3);
        let error = source.read_at("fake://object", 3, &mut buffer).unwrap_err();
        assert_eq!(error.code(), ErrorCode::RuntimeInstall);
        assert!(error.to_string().contains("WouldBlock"));
    }

    #[test]
    fn http_status_errors_carry_the_install_code() {
        for status in [429u16, 500] {
            let mut source = FakeSource::new();
            source.status("fake://object", status);
            let error = source.content_length("fake://object").unwrap_err();
            assert_eq!(error.code(), ErrorCode::RuntimeInstall);
            assert!(error.to_string().contains(&status.to_string()));
        }
    }

    #[test]
    fn redirects_are_not_silently_followed() {
        let mut source = FakeSource::new();
        source.redirect("fake://object", "fake://elsewhere");
        let error = source
            .read_at("fake://object", 0, &mut [0u8; 1])
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::RuntimeInstall);
        assert!(error.to_string().contains("fake://elsewhere"));
    }

    #[test]
    fn a_disk_full_source_uses_the_disk_code() {
        let mut source = FakeSource::new();
        source.disk_full("fake://object");
        let error = source
            .read_at("fake://object", 0, &mut [0u8; 1])
            .unwrap_err();
        assert_eq!(error.code(), ErrorCode::RuntimeDisk);
    }
}
