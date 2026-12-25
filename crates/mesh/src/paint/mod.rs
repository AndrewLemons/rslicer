//! Painted triangles: which filament, or which treatment, each part of a surface gets.
//!
//! Painting may divide a triangle again and again to follow the brush. Three forms serve three purposes: [`Paint`] stores
//! that compactly, [`Painter`] changes it, and [`Facets`] lists the resulting pieces.

mod brush;
mod coarsen;
mod facets;
mod painter;
mod transfer;

use rslicer_geometry::glam::Vec3;

pub use brush::{Brush, Stroke};
pub(crate) use brush::{closest_between_segments, closest_on_segment, normal_matrix};
pub use coarsen::{MAX_PIECES, Painted, limit_pieces};
pub use facets::{Facets, Fill, Patch, Selection};
pub use painter::Painter;

/// What a piece of surface is painted with: 0 for nothing, up to [`MAX_STATE`].
///
/// For colours it is the number of the filament. For supports and seams 1 enforces and 2 blocks, for fuzzy skin 1 enables.
pub type State = u8;

pub const MAX_STATE: State = 32;

/// Painting never divides a triangle this often; a deeper tree is damaged or malicious.
const MAX_DEPTH: usize = 64;

/// The paint of a mesh, compact and unchanging apart from adding triangles. This is what a project stores.
///
/// Each painted triangle has a tree of divisions, written as 4-bit digits as in 3MF files.
// Orca: TriangleSelector.hpp::TriangleSplittingData
#[derive(Clone, Default)]
pub struct Paint {
    /// Painted triangles in ascending order, and where their digits start.
    triangles: Vec<(u32, u32)>,
    /// Two to a byte, the lower half first.
    digits: Vec<u8>,
    digit_count: u32,
}

/// Paint that does not follow the format. The triangle it is for stays unpainted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("damaged paint data")]
pub struct BadPaint;

/// How a triangle is divided: the number of sides split in half, and the corner that sets the split sides apart from the
/// others. That is the corner opposite the only split side, or the one between two split sides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Division {
    sides: u8,
    corner: u8,
}

/// One step through a tree, parents first and the children of each from last to first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Leaf(State),
    Divided(Division),
}

impl Division {
    fn children(self) -> usize {
        self.sides as usize + 1
    }

    /// The corners of the children. Unused ones repeat the last.
    // Orca: TriangleSelector.cpp::perform_split
    fn split<T: Copy>(self, corners: [T; 3], mut middle: impl FnMut(T, T) -> T) -> [[T; 3]; 4] {
        let c = self.corner as usize;
        let [i, j, k] = [corners[c], corners[(c + 1) % 3], corners[(c + 2) % 3]];
        match self.sides {
            1 => {
                let m = middle(j, k);
                [[i, j, m], [m, k, i], [m, k, i], [m, k, i]]
            }
            2 => {
                let (m, n) = (middle(i, j), middle(k, i));
                [[i, m, n], [m, j, n], [j, k, n], [j, k, n]]
            }
            _ => {
                let [i, j, k] = corners;
                let (m, n, o) = (middle(i, j), middle(j, k), middle(k, i));
                [[i, m, o], [m, j, n], [n, k, o], [m, n, o]]
            }
        }
    }
}

fn midpoint(a: Vec3, b: Vec3) -> Vec3 {
    0.5 * (a + b)
}

/// Reads the digits of trees.
struct Reader<'a> {
    paint: &'a Paint,
    at: u32,
}

impl Reader<'_> {
    fn digit(&mut self) -> Option<u8> {
        if self.at >= self.paint.digit_count {
            return None;
        }
        let byte = self.paint.digits[self.at as usize / 2];
        self.at += 1;
        Some(if self.at % 2 == 1 { byte & 15 } else { byte >> 4 })
    }

    fn step(&mut self) -> Option<Step> {
        let code = self.digit()?;
        let (sides, rest) = (code & 3, code >> 2);
        Some(match (sides, rest) {
            (0, 3) => Step::Leaf(match self.digit()? {
                15 => match self.digit()? {
                    15 => return None,
                    more => 18 + more,
                },
                state => 3 + state,
            }),
            (0, state) => Step::Leaf(state),
            (1 | 2, 3) => return None,
            (3, _) => Step::Divided(Division { sides, corner: 0 }),
            _ => Step::Divided(Division { sides, corner: rest }),
        })
    }

    /// Calls `leaf` for each leaf of a tree. Returns `None` if it is damaged.
    fn leaves(&mut self, mut leaf: impl FnMut(State)) -> Option<()> {
        // How many children each open division still lacks.
        let mut open: Vec<u8> = Vec::new();
        loop {
            match self.step()? {
                Step::Divided(division) => {
                    if open.len() == MAX_DEPTH {
                        return None;
                    }
                    open.push(division.children() as u8);
                    continue;
                }
                Step::Leaf(state) => leaf(state),
            }
            loop {
                let Some(missing) = open.last_mut() else { return Some(()) };
                *missing -= 1;
                if *missing > 0 {
                    break;
                }
                open.pop();
            }
        }
    }
}

impl Paint {
    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }

    /// The painted triangles, in ascending order.
    pub fn triangles(&self) -> impl ExactSizeIterator<Item = u32> + '_ {
        self.triangles.iter().map(|t| t.0)
    }

    fn push_digit(&mut self, digit: u8) {
        if self.digit_count.is_multiple_of(2) {
            self.digits.push(digit);
        } else if let Some(last) = self.digits.last_mut() {
            *last |= digit << 4;
        }
        self.digit_count += 1;
    }

    fn push_step(&mut self, step: Step) {
        match step {
            Step::Divided(Division { sides, corner }) => self.push_digit(sides | corner << 2),
            Step::Leaf(state @ 0..=2) => self.push_digit(state << 2),
            Step::Leaf(state) => {
                self.push_digit(0b1100);
                match state {
                    ..=17 => self.push_digit(state - 3),
                    _ => {
                        self.push_digit(15);
                        self.push_digit(state - 18);
                    }
                }
            }
        }
    }

    fn truncate(&mut self, digits: u32) {
        self.digit_count = digits;
        self.digits.truncate(digits.div_ceil(2) as usize);
        if digits % 2 == 1
            && let Some(last) = self.digits.last_mut()
        {
            *last &= 15;
        }
    }

    /// Where the tree of a triangle starts, or where it would go in the list.
    fn find(&self, triangle: u32) -> Result<usize, usize> {
        self.triangles.binary_search_by_key(&triangle, |t| t.0)
    }

    /// Enters a tree that starts at `start` and was just written. Trees without any paint are left out.
    fn enter(&mut self, triangle: u32, start: u32) -> Result<(), BadPaint> {
        let mut painted = false;
        let mut reader = Reader { paint: self, at: start };
        let whole = reader.leaves(|state| painted |= state != 0);
        let end = reader.at;
        self.truncate(if whole.is_some() && painted { end } else { start });
        whole.ok_or(BadPaint)?;
        match self.find(triangle) {
            Ok(i) if painted => self.triangles[i].1 = start,
            Ok(i) => drop(self.triangles.remove(i)),
            Err(i) if painted => self.triangles.insert(i, (triangle, start)),
            Err(_) => {}
        }
        Ok(())
    }

    /// Sets the paint of a triangle from an attribute of a 3MF file, such as `paint_color`.
    // Orca: Model.cpp::FacetsAnnotation::set_triangle_from_string
    pub fn set_hex(&mut self, triangle: u32, hex: &str) -> Result<(), BadPaint> {
        let start = self.digit_count;
        for c in hex.bytes().rev() {
            match (c as char).to_digit(16) {
                Some(digit) => self.push_digit(digit as u8),
                None => {
                    self.truncate(start);
                    return Err(BadPaint);
                }
            }
        }
        self.enter(triangle, start)
    }

    /// The paint of a triangle as 3MF files have it, or `None` if it has none.
    // Orca: Model.cpp::FacetsAnnotation::get_triangle_as_string
    pub fn hex(&self, triangle: u32) -> Option<String> {
        let start = self.triangles[self.find(triangle).ok()?].1;
        let mut reader = Reader { paint: self, at: start };
        reader.leaves(|_| {})?;
        let end = reader.at;
        reader.at = start;
        let digits: Vec<u8> = (start..end).filter_map(|_| reader.digit()).collect();
        Some(
            digits
                .iter()
                .rev()
                .map(|&d| char::from_digit(d as u32, 16).unwrap_or('0').to_ascii_uppercase())
                .collect(),
        )
    }

    /// Paints a whole triangle.
    pub fn set(&mut self, triangle: u32, state: State) {
        assert!(state <= MAX_STATE, "no such paint: {state}");
        let start = self.digit_count;
        self.push_step(Step::Leaf(state));
        // A single leaf is never damaged.
        let _ = self.enter(triangle, start);
    }

    /// The states in use, from low to high, without 0.
    pub fn states(&self) -> impl Iterator<Item = State> + use<> {
        let mut used = 0u64;
        for &(_, start) in &self.triangles {
            Reader { paint: self, at: start }.leaves(|state| used |= 1 << state);
        }
        (1..=MAX_STATE).filter(move |state| used >> state & 1 == 1)
    }

    /// Replaces each state, for example after filaments were moved or removed.
    // Orca: TriangleSelector.cpp::{remap_triangle_state, shift_states_above}
    pub fn map(&self, change: impl Fn(State) -> State) -> Self {
        let mut out = Self::default();
        for &(triangle, start) in &self.triangles {
            let begin = out.digit_count;
            let mut reader = Reader { paint: self, at: start };
            let mut missing = 1usize;
            while missing > 0
                && let Some(step) = reader.step()
            {
                missing -= 1;
                match step {
                    Step::Divided(division) => {
                        missing += division.children();
                        out.push_step(step);
                    }
                    Step::Leaf(state) => {
                        let state = change(state);
                        assert!(state <= MAX_STATE, "no such paint: {state}");
                        out.push_step(Step::Leaf(state));
                    }
                }
            }
            let _ = out.enter(triangle, begin);
        }
        out
    }
}

/// Same paint, however it came about.
impl PartialEq for Paint {
    fn eq(&self, other: &Self) -> bool {
        self.triangles.len() == other.triangles.len()
            && self.triangles.iter().zip(&other.triangles).all(|(a, b)| {
                let (mut x, mut y) = (Reader { paint: self, at: a.1 }, Reader { paint: other, at: b.1 });
                let mut missing = 1usize;
                while missing > 0 {
                    let step = x.step();
                    if step != y.step() {
                        return false;
                    }
                    missing -= 1;
                    if let Some(Step::Divided(division)) = step {
                        missing += division.children();
                    }
                }
                a.0 == b.0
            })
    }
}

impl std::fmt::Debug for Paint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Paint({} triangles, {} digits)", self.triangles.len(), self.digit_count)
    }
}
