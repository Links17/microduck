//! The wasm half of the Tauri 2 command and event boundary.
//!
//! `app.withGlobalTauri` exposes `window.__TAURI__`; this module is the only
//! place that touches it. A plain browser has no such object, so every call
//! fails cleanly and the shell still renders.

use js_sys::{Object, Promise, Reflect};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

/// A command failure, shaped like `src-tauri`'s `CommandError`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiError {
    pub code: u32,
    pub message: String,
}

impl UiError {
    pub fn coded(&self) -> String {
        if self.code == 0 {
            self.message.clone()
        } else {
            format!("[{}] {}", self.code, self.message)
        }
    }

    fn from_js(value: JsValue) -> Self {
        if let Ok(error) = serde_wasm_bindgen::from_value::<Self>(value.clone()) {
            return error;
        }
        let message = Reflect::get(&value, &JsValue::from_str("message"))
            .ok()
            .and_then(|message| message.as_string())
            .or_else(|| value.as_string())
            .unwrap_or_else(|| "the desktop command failed".to_owned());
        Self { code: 0, message }
    }

    fn decode(error: serde_wasm_bindgen::Error) -> Self {
        Self {
            code: 0,
            message: error.to_string(),
        }
    }
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "core"], js_name = invoke, catch)]
    fn invoke_raw(command: &str, args: JsValue) -> Result<Promise, JsValue>;

    #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "event"], js_name = listen, catch)]
    fn listen_raw(event: &str, handler: &Closure<dyn FnMut(JsValue)>) -> Result<Promise, JsValue>;
}

pub async fn invoke<T: DeserializeOwned>(
    command: &str,
    args: impl Serialize,
) -> Result<T, UiError> {
    let args = serde_wasm_bindgen::to_value(&args).map_err(UiError::decode)?;
    let promise = invoke_raw(command, args).map_err(UiError::from_js)?;
    let value = JsFuture::from(promise).await.map_err(UiError::from_js)?;
    serde_wasm_bindgen::from_value(value).map_err(UiError::decode)
}

pub async fn invoke_no_args<T: DeserializeOwned>(command: &str) -> Result<T, UiError> {
    let promise = invoke_raw(command, Object::new().into()).map_err(UiError::from_js)?;
    let value = JsFuture::from(promise).await.map_err(UiError::from_js)?;
    serde_wasm_bindgen::from_value(value).map_err(UiError::decode)
}

/// Listen for an app event for the lifetime of the page. The closure is leaked
/// deliberately: the registration is never removed, and `Trunk` reloads the
/// whole document.
pub async fn listen<T, F>(event: &str, mut on_payload: F) -> Result<(), UiError>
where
    T: DeserializeOwned + 'static,
    F: FnMut(T) + 'static,
{
    let closure = Closure::<dyn FnMut(JsValue)>::new(move |message: JsValue| {
        let payload =
            Reflect::get(&message, &JsValue::from_str("payload")).unwrap_or(JsValue::NULL);
        match serde_wasm_bindgen::from_value::<T>(payload) {
            Ok(value) => on_payload(value),
            Err(error) => leptos::logging::debug_warn!("ignoring a robot event: {error}"),
        }
    });
    let promise = listen_raw(event, &closure).map_err(UiError::from_js)?;
    JsFuture::from(promise).await.map_err(UiError::from_js)?;
    closure.forget();
    Ok(())
}
