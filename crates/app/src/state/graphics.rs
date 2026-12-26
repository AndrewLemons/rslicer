//! What the user has to know when the graphics card gives up on something.

use super::workspace::Workspace;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shortage {
    Model,
    Paint,
    Toolpaths,
    /// The card reported something that nothing else tells of.
    Unknown,
}

impl Shortage {
    /// What is wrong, and that nothing is lost by it.
    pub fn text(self) -> &'static str {
        match self {
            Self::Model => {
                "The graphics memory has no room for a model, so it is shown as a box. It is sliced and saved as usual."
            }
            Self::Paint => {
                "The graphics memory has no room for all of the paint, so some of it is not shown. It is still there."
            }
            Self::Toolpaths => {
                "The graphics memory has no room for the toolpaths, so they are not shown. The G-code is complete."
            }
            Self::Unknown => {
                "The graphics card reported an error, so the view may be incomplete. Save your project and start again."
            }
        }
    }
}

impl Workspace {
    pub fn tell_shortages(&mut self, shortages: impl IntoIterator<Item = Shortage>) {
        shortages.into_iter().for_each(|shortage| self.fail(shortage.text()));
    }
}
