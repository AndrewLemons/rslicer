use crate::Backdrop;

/// Colors of the studio: everything in the picture that is neither model nor toolpath. The theme decides; [`SceneLook::light`]
/// and [`SceneLook::dark`] are the values of `docs/DESIGN.md`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SceneLook {
    pub top: [u8; 3],
    pub bottom: [u8; 3],
    pub plate: [u8; 3],
    pub grid: [u8; 3],
    /// What is printed on the plate.
    pub text: [u8; 3],
    /// Outline of selected objects, and the marked heights of an object.
    pub outline: [u8; 3],
    /// Outline of the object under the pointer.
    pub hover: [u8; 3],
    /// How dark the darkest shadow on the plate is, 0 to 1.
    pub shadow: f32,
}

impl SceneLook {
    pub const fn light() -> Self {
        Self {
            top: [0xF3, 0xF4, 0xF6],
            bottom: [0xDD, 0xE0, 0xE5],
            plate: [0xFB, 0xFB, 0xFC],
            grid: [0xB4, 0xBA, 0xC4],
            text: [0x87, 0x8D, 0x96],
            outline: [0x2B, 0x59, 0xE8],
            hover: [0x8F, 0xA9, 0xF4],
            shadow: 0.46,
        }
    }

    pub const fn dark() -> Self {
        Self {
            top: [0x22, 0x25, 0x2A],
            bottom: [0x13, 0x14, 0x17],
            plate: [0x2A, 0x2D, 0x32],
            grid: [0x5A, 0x60, 0x6A],
            text: [0x7B, 0x82, 0x8C],
            outline: [0x8F, 0xA9, 0xFF],
            hover: [0x5C, 0x6E, 0xAA],
            shadow: 0.62,
        }
    }
}

impl From<Backdrop> for SceneLook {
    fn from(b: Backdrop) -> Self {
        let is_dark = b.bed.iter().map(|&c| u32::from(c)).sum::<u32>() < 3 * 128;
        let mean = |a: u8, b: u8| a.midpoint(b);
        Self {
            top: b.top,
            bottom: b.bottom,
            plate: b.bed,
            grid: b.grid,
            text: b.grid,
            outline: b.accent,
            hover: std::array::from_fn(|i| mean(b.accent[i], b.bed[i])),
            shadow: if is_dark { Self::dark() } else { Self::light() }.shadow,
        }
    }
}
