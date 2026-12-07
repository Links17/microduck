//! Record `robot.state` to a stable CSV.
//!
//! A recording follows the session's watch, so it sees exactly the snapshots
//! the UI does and stops when that session is replaced or closed. The schema is
//! fixed: fifteen joints and fifteen targets, because that is the duck this
//! workbench targets. A shorter snapshot leaves blanks; a longer one is
//! truncated, never written as extra columns.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use studio_core::{Error, ErrorCode};
use tokio::io::AsyncWriteExt;
use tokio::sync::{Mutex, oneshot};
use tokio::task::JoinHandle;
use tracing::info;

const JOINTS: usize = 15;

pub const HEADER: &str = concat!(
    "t,policy,loop_hz,loop_missed,fallen,limp,gain,",
    "move_x,move_y,move_yaw,applied_x,applied_y,applied_yaw,",
    "gravity_x,gravity_y,gravity_z,odom_x,odom_y,odom_z,yaw,",
    "j0,j1,j2,j3,j4,j5,j6,j7,j8,j9,j10,j11,j12,j13,j14,",
    "t0,t1,t2,t3,t4,t5,t6,t7,t8,t9,t10,t11,t12,t13,t14\n"
);

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RecordingStarted {
    pub path: String,
    pub generation: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RecordingSummary {
    pub path: String,
    pub rows: u64,
}

struct Recording {
    path: PathBuf,
    stop: oneshot::Sender<()>,
    task: JoinHandle<studio_core::Result<u64>>,
}

/// The shell's one active recording.
#[derive(Clone, Default)]
pub struct RecorderState {
    current: Arc<Mutex<Option<Recording>>>,
}

impl RecorderState {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn start(
        &self,
        generation: u64,
        mut states: tokio::sync::watch::Receiver<Option<Value>>,
        path: PathBuf,
    ) -> studio_core::Result<RecordingStarted> {
        let mut slot = self.current.lock().await;
        if slot.is_some() {
            return Err(state_error("a recording is already running"));
        }
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|error| write_error(&path, error))?;
        }
        let file = tokio::fs::File::create(&path)
            .await
            .map_err(|error| write_error(&path, error))?;
        let (stop, mut stopped) = oneshot::channel();
        let recording_path = path.clone();
        let task = tokio::spawn(async move {
            let mut writer = tokio::io::BufWriter::new(file);
            writer
                .write_all(HEADER.as_bytes())
                .await
                .map_err(|error| write_error(&recording_path, error))?;
            let mut rows = 0u64;
            loop {
                tokio::select! {
                    _ = &mut stopped => {
                        let last = if states.has_changed().unwrap_or(false) {
                            states.borrow_and_update().clone()
                        } else {
                            None
                        };
                        if let Some(value) = last {
                            write_row(&mut writer, &value, &recording_path).await?;
                            rows += 1;
                        }
                        break;
                    }
                    changed = states.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        let snapshot = states.borrow_and_update().clone();
                        let Some(value) = snapshot else { continue };
                        write_row(&mut writer, &value, &recording_path).await?;
                        rows += 1;
                    }
                }
            }
            writer
                .flush()
                .await
                .map_err(|error| write_error(&recording_path, error))?;
            Ok(rows)
        });
        info!(path = %path.display(), generation, "recording robot.state");
        *slot = Some(Recording {
            path: path.clone(),
            stop,
            task,
        });
        Ok(RecordingStarted {
            path: path.to_string_lossy().into_owned(),
            generation,
        })
    }

    pub async fn stop(&self) -> studio_core::Result<Option<RecordingSummary>> {
        let Some(recording) = self.current.lock().await.take() else {
            return Ok(None);
        };
        let path = recording.path;
        let _ = recording.stop.send(());
        let rows = recording
            .task
            .await
            .map_err(|error| state_error(format!("the recording task stopped: {error}")))??;
        info!(path = %path.display(), rows, "recording finished");
        Ok(Some(RecordingSummary {
            path: path.to_string_lossy().into_owned(),
            rows,
        }))
    }
}

/// One row with the schema's exact column count. Missing values are blank, so
/// a daemon that omits an optional fact does not shift the columns.
pub fn row(value: &Value) -> String {
    let mut fields = vec![
        number(value, &["t"]),
        escape(value.get("policy").and_then(Value::as_str).unwrap_or("")),
        number(value, &["loop", "hz"]),
        number(value, &["loop", "missed"]),
        flag(value, &["safety", "fallen"]),
        flag(value, &["safety", "limp"]),
        number(value, &["safety", "gain"]),
        number(value, &["move", "requested", "0"]),
        number(value, &["move", "requested", "1"]),
        number(value, &["move", "requested", "2"]),
        number(value, &["move", "applied", "0"]),
        number(value, &["move", "applied", "1"]),
        number(value, &["move", "applied", "2"]),
        number(value, &["safety", "gravity", "0"]),
        number(value, &["safety", "gravity", "1"]),
        number(value, &["safety", "gravity", "2"]),
        number(value, &["odom", "position", "0"]),
        number(value, &["odom", "position", "1"]),
        number(value, &["odom", "position", "2"]),
        number(value, &["odom", "yaw"]),
    ];
    for index in 0..JOINTS {
        fields.push(number(value, &["joints", &index.to_string()]));
    }
    for index in 0..JOINTS {
        fields.push(number(value, &["targets", &index.to_string()]));
    }
    let mut line = fields.join(",");
    line.push('\n');
    line
}

async fn write_row(
    writer: &mut tokio::io::BufWriter<tokio::fs::File>,
    value: &Value,
    path: &Path,
) -> studio_core::Result<()> {
    writer
        .write_all(row(value).as_bytes())
        .await
        .map_err(|error| write_error(path, error))
}

fn number(value: &Value, path: &[&str]) -> String {
    at(value, path)
        .and_then(Value::as_f64)
        .map(|number| number.to_string())
        .unwrap_or_default()
}

fn flag(value: &Value, path: &[&str]) -> String {
    at(value, path)
        .and_then(Value::as_bool)
        .map(|flag| if flag { "1" } else { "0" }.to_owned())
        .unwrap_or_default()
}

fn at<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut current = value;
    for key in path {
        current = match current {
            Value::Array(items) => items.get(key.parse::<usize>().ok()?)?,
            _ => current.get(*key)?,
        };
    }
    Some(current)
}

fn escape(text: &str) -> String {
    if text.contains([',', '"', '\n']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_owned()
    }
}

fn state_error(message: impl Into<String>) -> Error {
    Error::with_code(ErrorCode::WorkspaceState, message.into())
}

fn write_error(path: &Path, error: std::io::Error) -> Error {
    Error::with_code(
        ErrorCode::WorkspaceState,
        format!("writing {}: {error}", path.display()),
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn columns(line: &str) -> usize {
        line.trim_end().split(',').count()
    }

    #[test]
    fn the_header_and_a_full_row_have_the_same_columns() {
        let value = json!({
            "t": 1.5,
            "policy": "walk",
            "loop": {"hz": 50.0, "missed": 2},
            "move": {"requested": [0.1, 0.0, 0.2], "applied": [0.1, 0.0, 0.1]},
            "safety": {"fallen": false, "limp": true, "gravity": [0.0, 0.0, -1.0], "gain": 32},
            "joints": (0..15).map(|n| n as f64).collect::<Vec<_>>(),
            "targets": (0..15).map(|n| (n as f64) * 2.0).collect::<Vec<_>>(),
            "odom": {"position": [1.0, 2.0, 3.0], "yaw": 0.5}
        });
        let line = row(&value);
        assert_eq!(columns(HEADER), 50);
        assert_eq!(columns(&line), 50);
        assert!(line.starts_with("1.5,walk,50,2,0,1,32,"));
        let fields: Vec<&str> = line.trim_end().split(',').collect();
        assert_eq!(fields[34], "14");
        assert_eq!(fields[49], "28");
    }

    #[test]
    fn missing_facts_leave_blank_columns_without_shifting_later_ones() {
        let value = json!({
            "t": 3.0,
            "safety": {"gravity": [0.0, -1.0, 0.0]},
            "joints": [1.0, 2.0],
            "odom": {"yaw": 0.25}
        });
        let line = row(&value);
        assert_eq!(columns(&line), 50);
        let fields: Vec<&str> = line.trim_end().split(',').collect();
        assert_eq!(fields[0], "3");
        assert_eq!(fields[1], "");
        assert_eq!(fields[12], "");
        assert_eq!(fields[13], "0");
        assert_eq!(fields[14], "-1");
        assert_eq!(fields[15], "0");
        assert_eq!(fields[19], "0.25");
        assert_eq!(fields[20], "1");
        assert_eq!(fields[21], "2");
        assert_eq!(fields[22], "");
        assert_eq!(fields[49], "");
    }

    #[test]
    fn a_policy_name_with_a_comma_is_quoted() {
        assert_eq!(escape("walk,fast"), "\"walk,fast\"");
        assert_eq!(escape("a\"b"), "\"a\"\"b\"");
        assert_eq!(escape("walk"), "walk");
    }

    #[tokio::test]
    async fn a_snapshot_is_flushed_to_the_file_when_the_recording_stops() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("run.csv");
        let (sender, receiver) = tokio::sync::watch::channel(None);
        let recorder = RecorderState::new();
        recorder.start(3, receiver, path.clone()).await.unwrap();

        sender
            .send(Some(json!({"t": 2.0, "loop": {"hz": 50.0}})))
            .unwrap();
        tokio::task::yield_now().await;
        let summary = recorder.stop().await.unwrap().unwrap();

        assert_eq!(summary.rows, 1);
        assert_eq!(summary.path, path.to_string_lossy());
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(text.starts_with(HEADER));
        assert!(text.lines().nth(1).unwrap().starts_with("2,,"));
    }
}
