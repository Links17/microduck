//! L0 domain types. This layer knows nothing about transport, runtime files,
//! storage or UI; adapters depend on it, never the other way round.

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct WorkspaceId(String);

impl WorkspaceId {
    /// Workspace ids are stable directory names, so keep them to the character
    /// set a filesystem and a URL path both accept without escaping.
    pub fn new(value: impl Into<String>) -> Option<Self> {
        let value = value.into();
        let valid = !value.is_empty()
            && value.len() <= 128
            && value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        valid.then_some(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_a_stable_directory_name() {
        let id = WorkspaceId::new("microduck_2026-12").unwrap();
        assert_eq!(id.as_str(), "microduck_2026-12");
    }

    #[test]
    fn rejects_path_characters() {
        assert!(WorkspaceId::new("../escape").is_none());
        assert!(WorkspaceId::new("two words").is_none());
        assert!(WorkspaceId::new("").is_none());
    }
}
