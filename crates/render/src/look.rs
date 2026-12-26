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
    /// What cannot be printed as it is: outlines and hatching.
    pub wrong: [u8; 3],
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
            wrong: [0xB3, 0x26, 0x1E],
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
            wrong: [0xFF, 0x9A, 0x8F],
            shadow: 0.62,
        }
    }
}
