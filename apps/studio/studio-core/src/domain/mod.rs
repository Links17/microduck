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

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelSlot {
    Walking,
    Standing,
    SitStand,
    GroundPick,
    KickLeft,
    KickRight,
}

impl ModelSlot {
    pub const ALL: [Self; 6] = [
        Self::Walking,
        Self::Standing,
        Self::SitStand,
        Self::GroundPick,
        Self::KickLeft,
        Self::KickRight,
    ];

    pub fn index(self) -> usize {
        match self {
            Self::Walking => 0,
            Self::Standing => 1,
            Self::SitStand => 2,
            Self::GroundPick => 3,
            Self::KickLeft => 4,
            Self::KickRight => 5,
        }
    }

    pub fn basic(self) -> bool {
        matches!(self, Self::Walking | Self::Standing)
    }

    /// Slot identifiers returned by the WonderDuck model console.
    pub fn console_id(self) -> &'static str {
        ["walk", "stand", "sitstand", "groundpick", "kickL", "kickR"][self.index()]
    }

    pub fn matches(self, task: &str) -> bool {
        let task = task.to_ascii_lowercase();
        match self {
            Self::Walking => task.contains("walk") || task.contains("velocity"),
            Self::Standing => task.contains("stand") && !task.contains("sit"),
            Self::SitStand => task.contains("sit"),
            Self::GroundPick => task.contains("pick"),
            Self::KickLeft => {
                (task.contains("kick") || task.contains("ball")) && task.contains("left")
            }
            Self::KickRight => {
                (task.contains("kick") || task.contains("ball")) && task.contains("right")
            }
        }
    }
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelFileChoice {
    Import,
    Checkpoint,
    Motion,
    SaveOnnx,
    Project,
}
