//! How the mouse and the trackpad move the camera: like here, or like in another program that somebody is used to.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Button {
    Left,
    Middle,
    Right,
}

/// The keys that are held.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Held {
    pub shift: bool,
    /// Ctrl outside macOS.
    pub command: bool,
    pub alt: bool,
}

const FREE: Held = Held { shift: false, command: false, alt: false };
const SHIFT: Held = Held { shift: true, ..FREE };
const COMMAND: Held = Held { command: true, ..FREE };
const ALT: Held = Held { alt: true, ..FREE };

/// What a drag or a swipe does to the camera.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Does {
    Orbit,
    Pan,
    /// Up is closer.
    Zoom,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scheme {
    #[default]
    Rslicer,
    Orca,
    Prusa,
    Blender,
    Fusion,
    Solidworks,
    Tinkercad,
}

/// What a scheme consists of. The first entry that fits counts; keys that no entry names are ignored.
struct Table {
    drags: &'static [(Button, Held, Does)],
    /// Two fingers on a trackpad.
    swipes: &'static [(Held, Does)],
    is_wheel_reversed: bool,
    zooms_to_pointer: bool,
}

impl Scheme {
    pub const ALL: [Self; 7] = [
        Self::Rslicer,
        Self::Orca,
        Self::Prusa,
        Self::Blender,
        Self::Fusion,
        Self::Solidworks,
        Self::Tinkercad,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Rslicer => "rslicer",
            Self::Orca => "OrcaSlicer, Bambu Studio",
            Self::Prusa => "PrusaSlicer",
            Self::Blender => "Blender",
            Self::Fusion => "Fusion",
            Self::Solidworks => "SolidWorks",
            Self::Tinkercad => "Tinkercad",
        }
    }

    fn table(self) -> Table {
        use Button::{Left, Middle, Right};
        use Does::{Orbit, Pan, Zoom};
        let (drags, swipes): (&[_], &[_]) = match self {
            Self::Rslicer => (
                &[(Right, SHIFT, Pan), (Left, FREE, Orbit), (Right, FREE, Orbit), (Middle, FREE, Pan)],
                &[(ALT, Orbit), (FREE, Pan)],
            ),
            // Orca: AppConfig.cpp::AppConfig::set_defaults, `left_mouse_drag_action` and the two after it
            Self::Orca | Self::Prusa => {
                (&[(Left, FREE, Orbit), (Middle, FREE, Pan), (Right, FREE, Pan)], &[(FREE, Zoom)])
            }
            Self::Blender => (
                &[(Middle, SHIFT, Pan), (Middle, COMMAND, Zoom), (Middle, FREE, Orbit)],
                &[(SHIFT, Pan), (COMMAND, Zoom), (FREE, Orbit)],
            ),
            Self::Fusion => (&[(Middle, SHIFT, Orbit), (Middle, FREE, Pan)], &[(SHIFT, Orbit), (FREE, Pan)]),
            Self::Solidworks => (
                &[(Middle, COMMAND, Pan), (Middle, SHIFT, Zoom), (Middle, FREE, Orbit)],
                &[(COMMAND, Pan), (FREE, Zoom)],
            ),
            Self::Tinkercad => {
                (&[(Right, SHIFT, Pan), (Right, FREE, Orbit), (Middle, FREE, Pan)], &[(FREE, Zoom)])
            }
        };
        let is_wheel_reversed = self == Self::Solidworks;
        Table { drags, swipes, is_wheel_reversed, zooms_to_pointer: self != Self::Prusa }
    }

    /// What dragging with a button does, for telling the user. Pairs of the keys to hold and what follows.
    pub fn drags(self, button: Button) -> impl Iterator<Item = (Held, Does)> {
        let table = self.table();
        table.drags.iter().filter(move |(of, ..)| *of == button).map(|(_, held, does)| (*held, *does))
    }
}

/// The user's choice. Picking a scheme sets the rest as that program has it.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Mouse {
    pub scheme: Scheme,
    /// Two fingers always zoom, whatever the scheme says.
    pub swipe_zooms: bool,
    /// Turning the wheel away from the hand moves away from the model.
    pub is_wheel_reversed: bool,
    pub zooms_to_pointer: bool,
}

impl Default for Mouse {
    fn default() -> Self {
        Self::like(Scheme::default())
    }
}

/// What the hand did.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Input {
    /// In points, to the right and down. `is_free` if a drag here means nothing else, such as moving an object.
    Drag { button: Button, by: [f32; 2], is_free: bool },
    /// In points; positive is away from the hand.
    Wheel(f32),
    /// Two fingers, in points.
    Swipe([f32; 2]),
    /// By which factor the fingers went apart.
    Pinch(f32),
    /// Two fingers turned around each other, in radians, clockwise.
    Twist(f32),
}

/// What the camera does.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum CameraAction {
    Orbit([f32; 2]),
    Pan([f32; 2]),
    /// More than 1 is closer. Around the pointer, or else the middle of the view.
    Zoom {
        factor: f32,
        at_pointer: bool,
    },
}

/// Something the hand can do, and what comes of it, for a table.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Gesture {
    pub held: Held,
    pub hand: &'static str,
    pub does: &'static str,
}

impl Held {
    /// In the notation of shortcuts: "shift". Empty if none is held.
    pub fn keys(self) -> &'static str {
        match self {
            Self { shift: true, .. } => "shift",
            Self { command: true, .. } => "cmd",
            Self { alt: true, .. } => "alt",
            _ => "",
        }
    }
}

/// How much closer one point of scrolling goes, as a power of e.
const PER_POINT: f32 = 0.004;

/// Points of a drag that turn the view by one radian. See `Camera::orbit`.
const PER_RADIAN: f32 = 125.0;

impl Mouse {
    pub fn like(scheme: Scheme) -> Self {
        let Table { is_wheel_reversed, zooms_to_pointer, .. } = scheme.table();
        Self { scheme, swipe_zooms: false, is_wheel_reversed, zooms_to_pointer }
    }

    /// Whether dragging on nothing with the left button is left for selecting with a box.
    pub fn leaves_left(&self) -> bool {
        self.scheme.drags(Button::Left).next().is_none()
    }

    /// Everything that moves the camera, by button, the simplest first.
    pub fn gestures(&self) -> Vec<Gesture> {
        let word = |does: Does| match does {
            Does::Orbit => "Turn the view",
            Does::Pan => "Move the view",
            Does::Zoom => "Zoom",
        };
        let mut all = Vec::new();
        for (button, hand) in [
            // Elsewhere it selects and moves objects.
            (Button::Left, "Drag beside the objects"),
            (Button::Middle, "Drag with the wheel pressed"),
            (Button::Right, "Drag with the right button"),
        ] {
            let mut drags: Vec<_> = self.scheme.drags(button).collect();
            drags.sort_by_key(|(held, _)| *held != FREE);
            if button == Button::Left && drags.is_empty() {
                all.push(Gesture { held: FREE, hand, does: "Select with a box" });
            }
            all.extend(drags.into_iter().map(|(held, does)| Gesture { held, hand, does: word(does) }));
        }
        let far = if self.is_wheel_reversed { "Zoom, away is farther" } else { "Zoom, away is closer" };
        all.push(Gesture { held: FREE, hand: "Turn the wheel", does: far });
        let swipes = self.scheme.table().swipes;
        let mut swipes: Vec<_> = swipes.iter().filter(|_| !self.swipe_zooms).copied().collect();
        if self.swipe_zooms {
            swipes.push((FREE, Does::Zoom));
        }
        swipes.sort_by_key(|(held, _)| *held != FREE);
        let hand = "Two fingers on a trackpad";
        all.extend(swipes.into_iter().map(|(held, does)| Gesture { held, hand, does: word(does) }));
        all.push(Gesture { held: FREE, hand: "Pinch", does: "Zoom" });
        all
    }

    pub fn camera(&self, input: Input, held: Held) -> Option<CameraAction> {
        let table = self.scheme.table();
        let zoom = |by: f32| {
            let factor = (by * PER_POINT).exp();
            CameraAction::Zoom { factor, at_pointer: self.zooms_to_pointer }
        };
        let act = |does: Does, by: [f32; 2]| match does {
            Does::Orbit => CameraAction::Orbit(by),
            Does::Pan => CameraAction::Pan(by),
            Does::Zoom => zoom(-by[1]),
        };
        match input {
            Input::Drag { by, .. } | Input::Swipe(by) if by == [0.0; 2] => None,
            Input::Drag { button: Button::Left, is_free: false, .. } => None,
            Input::Drag { button, by, .. } => {
                let entry = table.drags.iter().find(|(of, keys, _)| *of == button && fits(*keys, held))?;
                Some(act(entry.2, by))
            }
            // The plate follows the fingers, whatever drags and swipes do.
            Input::Twist(by) => {
                (by != 0.0 && by.is_finite()).then(|| CameraAction::Orbit([-by * PER_RADIAN, 0.0]))
            }
            Input::Wheel(0.0) => None,
            Input::Wheel(by) => Some(zoom(if self.is_wheel_reversed { -by } else { by })),
            // Fingers push the picture: up is what the wheel does when turned away.
            Input::Swipe(by) if self.swipe_zooms => self.camera(Input::Wheel(by[1]), held),
            Input::Swipe(by) => match table.swipes.iter().find(|(keys, _)| fits(*keys, held))?.1 {
                Does::Zoom => self.camera(Input::Wheel(by[1]), held),
                does => Some(act(does, by)),
            },
            Input::Pinch(factor) if factor == 1.0 || !factor.is_finite() || factor <= 0.0 => None,
            Input::Pinch(factor) => Some(CameraAction::Zoom { factor, at_pointer: self.zooms_to_pointer }),
        }
    }
}

/// Whether all keys that are asked for are held.
fn fits(wanted: Held, held: Held) -> bool {
    (held.shift || !wanted.shift) && (held.command || !wanted.command) && (held.alt || !wanted.alt)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drag(scheme: Scheme, button: Button, held: Held) -> Option<Does> {
        let input = Input::Drag { button, by: [3.0, -4.0], is_free: true };
        Mouse::like(scheme).camera(input, held).map(kind)
    }

    fn kind(action: CameraAction) -> Does {
        match action {
            CameraAction::Orbit(_) => Does::Orbit,
            CameraAction::Pan(_) => Does::Pan,
            CameraAction::Zoom { .. } => Does::Zoom,
        }
    }

    #[test]
    fn two_fingers_turn_the_plate_whatever_the_scheme() {
        for scheme in [Scheme::Rslicer, Scheme::Blender, Scheme::Prusa] {
            let mouse = Mouse::like(scheme);
            let turned = mouse.camera(Input::Twist(0.5), FREE).unwrap();
            assert_eq!(turned, CameraAction::Orbit([-0.5 * PER_RADIAN, 0.0]));
            assert_eq!(mouse.camera(Input::Twist(0.0), FREE), None);
            assert_eq!(mouse.camera(Input::Twist(f32::NAN), FREE), None);
        }
    }

    #[test]
    fn drags_do_what_they_do_in_the_program_of_that_name() {
        use Button::{Left, Middle, Right};
        use Does::{Orbit, Pan, Zoom};
        for (scheme, button, held, does) in [
            (Scheme::Rslicer, Left, FREE, Some(Orbit)),
            (Scheme::Rslicer, Right, FREE, Some(Orbit)),
            (Scheme::Rslicer, Right, SHIFT, Some(Pan)),
            (Scheme::Rslicer, Middle, FREE, Some(Pan)),
            (Scheme::Orca, Left, FREE, Some(Orbit)),
            (Scheme::Orca, Right, FREE, Some(Pan)),
            (Scheme::Prusa, Middle, FREE, Some(Pan)),
            (Scheme::Blender, Left, FREE, None),
            (Scheme::Blender, Middle, FREE, Some(Orbit)),
            (Scheme::Blender, Middle, SHIFT, Some(Pan)),
            (Scheme::Blender, Middle, COMMAND, Some(Zoom)),
            (Scheme::Fusion, Middle, FREE, Some(Pan)),
            (Scheme::Fusion, Middle, SHIFT, Some(Orbit)),
            (Scheme::Solidworks, Middle, FREE, Some(Orbit)),
            (Scheme::Solidworks, Middle, COMMAND, Some(Pan)),
            (Scheme::Solidworks, Middle, SHIFT, Some(Zoom)),
            (Scheme::Tinkercad, Right, FREE, Some(Orbit)),
            (Scheme::Tinkercad, Right, SHIFT, Some(Pan)),
            (Scheme::Tinkercad, Left, FREE, None),
        ] {
            assert_eq!(drag(scheme, button, held), does, "{scheme:?} {button:?} {held:?}");
        }
    }

    #[test]
    fn the_table_says_what_happens() {
        let told = |mouse: Mouse, hand: &str| -> Vec<(&'static str, &'static str)> {
            let all = mouse.gestures().into_iter().filter(|gesture| gesture.hand.contains(hand));
            all.map(|gesture| (gesture.held.keys(), gesture.does)).collect()
        };
        let rslicer = Mouse::like(Scheme::Rslicer);
        assert_eq!(told(rslicer, "right"), [("", "Turn the view"), ("shift", "Move the view")]);
        assert_eq!(told(Mouse::like(Scheme::Blender), "beside"), [("", "Select with a box")]);
        assert_eq!(told(rslicer, "fingers").len(), 2);
        assert_eq!(told(Mouse { swipe_zooms: true, ..rslicer }, "fingers"), [("", "Zoom")]);
        assert_eq!(told(Mouse::like(Scheme::Solidworks), "Turn"), [("", "Zoom, away is farther")]);
    }

    #[test]
    fn every_scheme_can_reach_everything() {
        for scheme in Scheme::ALL {
            let mouse = Mouse::like(scheme);
            let all =
                [Button::Left, Button::Middle, Button::Right].map(|b| scheme.drags(b).collect::<Vec<_>>());
            for does in [Does::Orbit, Does::Pan] {
                assert!(all.iter().flatten().any(|(_, d)| *d == does), "{scheme:?} cannot {does:?}");
            }
            assert!(mouse.camera(Input::Wheel(10.0), FREE).is_some());
            for button in [Button::Left, Button::Middle, Button::Right] {
                for (held, does) in scheme.drags(button) {
                    assert_eq!(drag(scheme, button, held), Some(does), "{scheme:?} never gets to an entry");
                }
            }
        }
    }

    #[test]
    fn a_drag_that_means_something_else_leaves_the_camera_alone() {
        let input = |button| Input::Drag { button, by: [1.0, 0.0], is_free: false };
        let mouse = Mouse::default();
        assert_eq!(mouse.camera(input(Button::Left), FREE), None);
        assert!(mouse.camera(input(Button::Right), FREE).is_some(), "only the left button does other things");
        assert!(!mouse.leaves_left() && Mouse::like(Scheme::Blender).leaves_left());
    }

    #[test]
    fn the_wheel_and_the_fingers_zoom_the_way_they_are_told() {
        let factor = |mouse: Mouse, input| match mouse.camera(input, FREE) {
            Some(CameraAction::Zoom { factor, at_pointer }) => (factor, at_pointer),
            other => panic!("{other:?}"),
        };
        let usual = Mouse::default();
        assert!(factor(usual, Input::Wheel(50.0)).0 > 1.0 && factor(usual, Input::Wheel(50.0)).1);
        let reversed = Mouse { is_wheel_reversed: true, zooms_to_pointer: false, ..usual };
        assert!(factor(reversed, Input::Wheel(50.0)).0 < 1.0 && !factor(reversed, Input::Wheel(50.0)).1);
        assert_eq!(factor(reversed, Input::Pinch(1.2)).0, 1.2, "fingers going apart always enlarge");
        assert_eq!(usual.camera(Input::Swipe([1.0, 2.0]), FREE), Some(CameraAction::Pan([1.0, 2.0])));
        assert_eq!(usual.camera(Input::Swipe([1.0, 2.0]), ALT), Some(CameraAction::Orbit([1.0, 2.0])));
        assert!(factor(Mouse { swipe_zooms: true, ..usual }, Input::Swipe([0.0, 9.0])).0 > 1.0);
        for nothing in [Input::Wheel(0.0), Input::Swipe([0.0; 2]), Input::Pinch(1.0), Input::Pinch(f32::NAN)]
        {
            assert_eq!(usual.camera(nothing, FREE), None);
        }
    }
}
