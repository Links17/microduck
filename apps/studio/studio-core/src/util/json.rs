use serde_json::{Map, Value};

use crate::{Error, Result};

const SECRET_KEYS: &[&str] = &[
    "token",
    "password",
    "secret",
    "authorization",
    "api_key",
    "apikey",
];

/// Treat a JSON value as an object or fail with one message that names the
/// expectation, rather than an `Option` every caller unwraps differently.
pub fn object(value: &Value) -> Result<&Map<String, Value>> {
    value
        .as_object()
        .ok_or_else(|| Error::message("expected a JSON object"))
}

/// Replace secret-looking values in place before a request or response is
/// logged. Keys are matched case-insensitively at every depth.
pub fn redact(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, child) in map.iter_mut() {
                if is_secret(key) {
                    *child = Value::String("[redacted]".to_owned());
                } else {
                    redact(child);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                redact(item);
            }
        }
        _ => {}
    }
}

fn is_secret(key: &str) -> bool {
    SECRET_KEYS
        .iter()
        .any(|candidate| key.eq_ignore_ascii_case(candidate))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn object_reports_a_useful_error() {
        assert!(object(&json!({"a": 1})).is_ok());
        let error = object(&json!([])).unwrap_err();
        assert!(error.to_string().contains("JSON object"));
    }

    #[test]
    fn redact_hides_secrets_at_every_depth() {
        let mut value = json!({
            "token": "abc",
            "nested": {
                "Authorization": "Bearer x",
                "keep": "visible"
            },
            "list": [{"password": "p"}, {"keep": "visible"}]
        });

        redact(&mut value);

        assert_eq!(value["token"], "[redacted]");
        assert_eq!(value["nested"]["Authorization"], "[redacted]");
        assert_eq!(value["nested"]["keep"], "visible");
        assert_eq!(value["list"][0]["password"], "[redacted]");
        assert_eq!(value["list"][1]["keep"], "visible");
    }
}
