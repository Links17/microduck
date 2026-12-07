//! The five workbench panels. The order here is the sidebar order.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Panel {
    Connect,
    Simulate,
    Train,
    Models,
    Deploy,
}

impl Panel {
    pub const ALL: [Self; 5] = [
        Self::Connect,
        Self::Simulate,
        Self::Train,
        Self::Models,
        Self::Deploy,
    ];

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
            Self::Connect => "01",
            Self::Simulate => "02",
            Self::Train => "03",
            Self::Models => "04",
            Self::Deploy => "05",
        }
    }
}
