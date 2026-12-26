//! How serious something is that is said to the user. Views turn it into a color and an icon.

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Tone {
    /// Just so that it is known.
    #[default]
    Plain,
    Good,
    /// It is going on now.
    Active,
    Warning,
    Danger,
}

/// A few sentences that stand where they matter.
#[derive(Clone, PartialEq, Debug)]
pub struct Notice {
    pub tone: Tone,
    pub text: String,
}

impl Notice {
    pub fn new(tone: Tone, text: impl Into<String>) -> Self {
        Self { tone, text: text.into() }
    }
}
