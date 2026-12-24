/// How G-code refers to one copy of an object, so that firmware can skip it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ObjectLabel {
    /// As in `; printing object benchy.stl id:0 copy 0`, or empty.
    pub comment: String,
    /// Klipper's name for it.
    pub name: String,
    /// Number for `M486` and Bambu's `M624`.
    pub number: u32,
}

impl ObjectLabel {
    /// Whether what `other` says about an object fits this one.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        if !other.comment.is_empty() {
            self.comment == other.comment
        } else if !other.name.is_empty() {
            self.name == other.name
        } else {
            self.number == other.number
        }
    }
}
