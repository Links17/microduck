//! The Tauri command boundary. Each command is a thin wrapper over
//! [`StudioState`]; the UI never sees a JSON-RPC envelope.

use serde::Serialize;
use serde_json::json;
use studio_core::Error;
use tauri::{AppHandle, Emitter, State};
use tokio::sync::broadcast;
use tracing::{debug, warn};

use crate::session::{
    ConnectRequest, FetchRequest, FetchSummary, IntentOutcome, IntentRequest, PolicySummary,
    SessionFacts, SkillSummary, StudioState,
};

/// A failure the UI can show as `[code] message`.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandError {
    pub code: u32,
    pub message: String,
}

impl From<Error> for CommandError {
    fn from(error: Error) -> Self {
        Self {
            code: error.code().as_u32(),
            message: error.to_string(),
        }
    }
}

#[tauri::command]
pub async fn connect(
    app: AppHandle,
    state: State<'_, StudioState>,
    request: ConnectRequest,
) -> Result<SessionFacts, CommandError> {
    let facts = state.connect(request).await?;
    start_forwarding(&app, state.inner(), facts.generation).await?;
    Ok(facts)
}

#[tauri::command]
pub async fn disconnect(
    state: State<'_, StudioState>,
) -> Result<Option<SessionFacts>, CommandError> {
    Ok(state.disconnect().await)
}

#[tauri::command]
pub async fn session(state: State<'_, StudioState>) -> Result<Option<SessionFacts>, CommandError> {
    Ok(state.current().await)
}

#[tauri::command]
pub async fn robot_policies(state: State<'_, StudioState>) -> Result<PolicySummary, CommandError> {
    Ok(state.policies().await?)
}

#[tauri::command]
pub async fn robot_skills(
    state: State<'_, StudioState>,
) -> Result<Vec<SkillSummary>, CommandError> {
    Ok(state.skills().await?)
}

#[tauri::command]
pub async fn robot_intent(
    state: State<'_, StudioState>,
    request: IntentRequest,
) -> Result<IntentOutcome, CommandError> {
    Ok(state.intent(request).await?)
}

#[tauri::command]
pub async fn fetch_policy(
    state: State<'_, StudioState>,
    request: FetchRequest,
) -> Result<FetchSummary, CommandError> {
    Ok(state.fetch_policy(request).await?)
}

/// Forward the session's live channels to the webview until a newer session
/// replaces it. State arrives as `robot-state`; everything else as
/// `robot-notification`.
async fn start_forwarding(
    app: &AppHandle,
    state: &StudioState,
    generation: u64,
) -> Result<(), CommandError> {
    let Some((current, mut states, mut events)) = state.channels().await else {
        return Ok(());
    };
    if current != generation {
        return Ok(());
    }
    let app = app.clone();
    let state = state.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::select! {
                changed = states.changed() => {
                    if changed.is_err() || state.generation() != generation {
                        break;
                    }
                    if let Some(snapshot) = states.borrow_and_update().clone() {
                        let _ = app.emit("robot-state", snapshot);
                    }
                }
                event = events.recv() => match event {
                    Ok(notification) if notification.method != "robot.state" => {
                        let _ = app.emit(
                            "robot-notification",
                            json!({
                                "method": notification.method,
                                "params": notification.params,
                            }),
                        );
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(missed)) => {
                        warn!(missed, "robot notification stream lagged");
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                },
            }
        }
        debug!(generation, "robot event forwarder stopped");
    });
    Ok(())
}
