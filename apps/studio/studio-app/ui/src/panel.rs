//! The four workbench panels. Connect is a dialog, not a panel.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Panel {
    Connect,
    Simulate,
    Train,
    Models,
    Deploy,
}

impl Panel {
    pub const ALL: [Self; 4] = [Self::Train, Self::Models, Self::Simulate, Self::Deploy];

    /// The row in the localized copy catalog.
    pub fn index(self) -> usize {
        match self {
            Self::Connect => 0,
            Self::Simulate => 1,
            Self::Train => 2,
            Self::Models => 3,
            Self::Deploy => 4,
        }
    }

    /// The two-digit marker shown beside the label.
    pub fn number(self) -> &'static str {
        match self {
            Self::Train => "01",
            Self::Models => "02",
            Self::Simulate => "03",
            Self::Deploy => "04",
            Self::Connect => "05",
        }
    }
}
