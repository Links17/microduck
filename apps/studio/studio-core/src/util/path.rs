use std::path::{Component, Path, PathBuf};

use crate::{Error, Result};

/// Expand a leading `~` against the process home directory. Only the `~/`
/// form is expanded; `~user` is left alone on purpose.
pub fn expand_home(value: impl AsRef<Path>) -> PathBuf {
    let value = value.as_ref();
    let Some(text) = value.to_str() else {
        return value.to_path_buf();
    };
    let Some(rest) = text.strip_prefix("~/") else {
        return value.to_path_buf();
    };
    match home_dir() {
        Some(home) => home.join(rest),
        None => value.to_path_buf(),
    }
}

/// Join an untrusted relative path under a trusted base. Absolute paths and
/// `..` are rejected instead of normalized, so a manifest or a transcript
/// cannot escape the directory the caller chose.
pub fn safe_join(base: impl AsRef<Path>, relative: impl AsRef<Path>) -> Result<PathBuf> {
    let relative = relative.as_ref();
    if relative.is_absolute() {
        return Err(Error::message("absolute paths are not allowed"));
    }

    let mut joined = base.as_ref().to_path_buf();
    for component in relative.components() {
        match component {
            Component::Normal(part) => joined.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(Error::message("path traversal is not allowed"));
            }
        }
    }
    Ok(joined)
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_join_keeps_paths_under_the_base() {
        assert_eq!(
            safe_join("/data", "models/duck.onnx").unwrap(),
            PathBuf::from("/data/models/duck.onnx")
        );
        assert_eq!(
            safe_join("/data", "./models/./duck.onnx").unwrap(),
            PathBuf::from("/data/models/duck.onnx")
        );
    }

    #[test]
    fn safe_join_rejects_escapes() {
        assert!(safe_join("/data", "../etc/passwd").is_err());
        assert!(safe_join("/data", "/etc/passwd").is_err());
        assert!(safe_join("/data", "models/../../etc/passwd").is_err());
    }

    #[test]
    fn expand_home_only_handles_the_tilde_slash_form() {
        let home = home_dir().unwrap();
        assert_eq!(expand_home("~/models"), home.join("models"));
        assert_eq!(expand_home("~other/models"), PathBuf::from("~other/models"));
        assert_eq!(expand_home("/abs/models"), PathBuf::from("/abs/models"));
    }
}
