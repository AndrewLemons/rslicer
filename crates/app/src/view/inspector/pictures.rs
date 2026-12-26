//! Small drawings of choices that are easier to recognize than to read: patterns, seams, brims, supports.
//!
//! Each is drawn in one ink into a rectangle of any size, a bit wider than high.

use std::f32::consts::{PI, TAU};

use egui::{Align2, Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2, pos2, vec2};
use rslicer_ui::Type;

/// What is drawn first where not all pictures fit: the names of the settings, and their most useful values.
const FIRST: &[(&str, &[&str])] = &[
    ("sparse_infill.pattern", &["grid", "gyroid", "cubic", "honeycomb", "cross_hatch", "lightning"]),
    ("solid_infill.pattern", &["monotonic", "rectilinear", "concentric"]),
    ("top_surface.pattern", &["monotonic_line", "monotonic", "concentric"]),
    ("bottom_surface.pattern", &["monotonic", "monotonic_line", "concentric"]),
    ("seam.position", &["aligned", "nearest", "random", "back", "aligned_back"]),
    ("wall.order", &[]),
    ("brim.type", &["auto", "none", "outer", "ears"]),
    ("support.type", &["tree_auto", "normal_auto", "tree_manual", "normal_manual"]),
    ("support.style", &["default", "organic", "snug", "tree_slim"]),
    ("support.pattern", &["default", "rectilinear", "hollow"]),
    ("support.interface.pattern", &["auto", "rectilinear", "concentric"]),
    ("support.ironing.pattern", &[]),
    ("ironing.type", &[]),
    ("ironing.pattern", &[]),
];

/// The values of a setting to show when there is room for some of them only. `None` for settings without pictures.
pub fn first(setting: &str) -> Option<&'static [&'static str]> {
    FIRST.iter().find(|(name, _)| *name == setting).map(|(_, first)| *first)
}

/// Draws the choice `value` of a setting.
pub fn draw(setting: &str, value: &str, painter: &Painter, rect: Rect, ink: Color32) {
    let pen = Pen { painter, rect, ink };
    match setting {
        "seam.position" => pen.seam(value),
        "wall.order" => pen.wall_order(value),
        "brim.type" => pen.brim(value),
        "support.type" => pen.support_type(value),
        "support.style" => pen.support_style(value),
        "ironing.type" => pen.ironing(value),
        _ => pen.pattern(value),
    }
}

struct Pen<'a> {
    painter: &'a Painter,
    rect: Rect,
    ink: Color32,
}

/// How strong lines are that stand behind others: another layer, or the part that a brim is for.
const FAINT: f32 = 0.38;
const LINE: f32 = 1.0;

impl Pen<'_> {
    fn stroke(&self, width: f32) -> Stroke {
        Stroke::new(width, self.ink)
    }

    fn faint(&self, width: f32) -> Stroke {
        Stroke::new(width, self.ink.gamma_multiply(FAINT))
    }

    fn line(&self, points: Vec<Pos2>, stroke: Stroke) {
        self.painter.add(Shape::line(points, stroke));
    }

    /// From the middle, in halves of the height.
    fn at(&self, x: f32, y: f32) -> Pos2 {
        self.rect.center() + vec2(x, y) * (self.rect.height() / 2.0)
    }

    /// How far the edge at the side is from the middle, in halves of the height.
    fn side(&self) -> f32 {
        self.rect.width() / self.rect.height()
    }

    /// Parallel lines across all of it. `angle` in degrees, `offset` as a part of the distance between them.
    fn lines(&self, angle: f32, spacing: f32, offset: f32, stroke: Stroke) {
        let along = Vec2::angled(angle.to_radians());
        let across = along.rot90();
        let reach = self.rect.size().length() / 2.0;
        let count = (reach / spacing).ceil() as i32 + 1;
        for i in -count..=count {
            let middle = self.rect.center() + across * ((i as f32 + offset) * spacing);
            self.painter.line_segment([middle - along * reach, middle + along * reach], stroke);
        }
    }

    /// A curve from left to right: `y` for each `x`, both in points.
    fn curve(&self, y: impl Fn(f32) -> f32, stroke: Stroke) {
        let steps = (self.rect.width() / 1.5) as usize;
        let x = |i: usize| self.rect.left() + self.rect.width() * i as f32 / steps as f32;
        self.line((0..=steps).map(|i| pos2(x(i), y(x(i) - self.rect.left()))).collect(), stroke);
    }

    fn word(&self, text: &str) {
        self.painter.text(self.rect.center(), Align2::CENTER_CENTER, text, Type::Small.font(), self.ink);
    }

    fn dot(&self, at: Pos2, radius: f32) {
        self.painter.circle_filled(at, radius, self.ink);
    }

    // ---- Patterns ----

    fn pattern(&self, value: &str) {
        let (h, pen) = (self.rect.height(), self.stroke(LINE));
        match value {
            "rectilinear" => {
                self.lines(45.0, h * 0.24, 0.0, self.faint(LINE));
                self.lines(-45.0, h * 0.24, 0.0, pen);
            }
            "aligned_rectilinear" => self.lines(-45.0, h * 0.24, 0.0, pen),
            "rectilinear_interlaced" => {
                self.lines(-45.0, h * 0.36, 0.0, pen);
                self.lines(-45.0, h * 0.36, 0.5, self.faint(LINE));
            }
            "monotonic" => {
                self.lines(-45.0, h * 0.24, 0.0, self.faint(LINE));
                // All in one direction, from one side to the other.
                let (from, to) = (self.at(-self.side() * 0.55, 0.0), self.at(self.side() * 0.55, 0.0));
                self.painter.line_segment([from, to], self.stroke(1.75));
                let back = |y: f32| to + vec2(-h * 0.18, h * y);
                self.line(vec![back(-0.18), to, back(0.18)], self.stroke(1.75));
            }
            "monotonic_line" => {
                for i in -6..=6 {
                    let x = i as f32 * 0.36;
                    self.painter
                        .line_segment([self.at(x - 0.3, 0.62), self.at(x + 0.3, -0.62)], self.stroke(1.75));
                }
            }
            "line" => {
                self.lines(-38.0, h * 0.34, 0.0, pen);
                self.lines(-52.0, h * 0.34, 0.3, pen);
            }
            "zig_zag" => self.zigzag(1.0, pen),
            "cross_zag" => {
                self.zigzag(-1.0, self.faint(LINE));
                self.zigzag(1.0, pen);
            }
            "locked_zag" => {
                self.zigzag(1.0, pen);
                for y in [-0.86, -0.66, 0.66, 0.86] {
                    let y = self.at(0.0, y).y;
                    self.painter.hline(self.rect.x_range(), y, self.stroke(1.75));
                }
            }
            "grid" | "rectilinear_grid" => {
                self.lines(0.0, h * 0.32, 0.5, pen);
                self.lines(90.0, h * 0.32, 0.5, pen);
            }
            "triangles" => (0..3).for_each(|i| self.lines(60.0 * i as f32, h * 0.38, 0.0, pen)),
            "tri_hexagon" => (0..3).for_each(|i| self.lines(60.0 * i as f32, h * 0.46, 0.5, pen)),
            "cubic" => self.cubes(h * 0.34, |_| true),
            "adaptive_cubic" => {
                self.cubes(h * 0.6, |_| true);
                self.cubes(h * 0.3, |at| at.x < -0.45 * self.side() || at.x > 0.45 * self.side());
            }
            "support_cubic" => {
                self.cubes(h * 0.6, |_| true);
                self.cubes(h * 0.3, |at| at.y < -0.1);
            }
            "quarter_cubic" => {
                for i in 0..3 {
                    self.lines(60.0 * i as f32, h * 0.5, 0.25, pen);
                    self.lines(60.0 * i as f32, h * 0.5, 0.5, self.faint(LINE));
                }
            }
            "lightning" => {
                let bolt = |points: &[(f32, f32)], stroke| {
                    self.line(points.iter().map(|(x, y)| self.at(*x, *y)).collect(), stroke);
                };
                bolt(&[(-1.7, -1.0), (-1.1, -0.35), (-0.5, -0.2), (0.0, 0.5), (0.1, 1.0)], self.stroke(1.75));
                bolt(&[(1.8, -1.0), (1.2, -0.3), (0.5, 0.0), (0.0, 0.5)], self.stroke(1.75));
                bolt(&[(-0.3, -1.0), (-0.5, -0.2)], pen);
                bolt(&[(0.6, -1.0), (0.5, 0.0)], pen);
                bolt(&[(-1.9, 0.3), (-1.1, 0.2), (-0.35, 0.05)], pen);
                bolt(&[(1.9, 0.6), (1.0, 0.45), (0.5, 0.0)], pen);
            }
            "honeycomb" => self.honeycomb(1.0, 1.0),
            "lateral_honeycomb" => self.honeycomb(1.7, 0.8),
            "honeycomb_3d" => {
                let step = h * 0.52;
                self.tiles(step, |center| {
                    let octagon =
                        (0..=8).map(|i| center + Vec2::angled(PI / 8.0 + i as f32 * PI / 4.0) * step * 0.541);
                    self.line(octagon.collect(), pen);
                });
            }
            "lateral_lattice" => {
                self.lines(28.0, h * 0.42, 0.0, pen);
                self.lines(-28.0, h * 0.42, 0.0, pen);
            }
            "cross_hatch" => {
                let side = h * 0.5;
                self.tiles(side, |center| {
                    let place = Rect::from_center_size(center, Vec2::splat(side));
                    let cell = (place.center() - self.rect.center()) / side;
                    let is_across = (cell.x.round() + cell.y.round()) as i32 % 2 == 0;
                    let pen = Pen {
                        painter: &self.painter.with_clip_rect(place.intersect(self.painter.clip_rect())),
                        rect: place,
                        ..*self
                    };
                    pen.lines(if is_across { 0.0 } else { 90.0 }, side / 3.0, 0.5, self.stroke(LINE));
                });
            }
            "gyroid" => {
                let step = h * 0.42;
                for i in -1..=(self.rect.width() / step) as i32 + 1 {
                    let wave = |y: f32| {
                        let x = self.rect.left() + (i as f32 + 0.5) * step;
                        pos2(x + (y / h * TAU * 1.15).sin() * step * 0.42, self.rect.top() + y)
                    };
                    self.line((0..=24).map(|i| wave(h * i as f32 / 24.0)).collect(), pen);
                }
            }
            "tpms_d" => {
                for i in -2..=4 {
                    for phase in [0.0, PI] {
                        let middle = self.rect.top() + (i as f32 + 0.5) * h * 0.4;
                        self.curve(|x| middle + (x / h * TAU * 1.1 + phase).sin() * h * 0.2, pen);
                    }
                }
            }
            "tpms_fk" => {
                let step = h * 0.5;
                self.tiles(step, |center| {
                    self.painter.circle_stroke(center, step * 0.4, pen);
                    self.painter.circle_stroke(center + Vec2::splat(step / 2.0), step * 0.16, pen);
                });
            }
            "concentric" => (0..4).for_each(|i| self.ring(1.5 + i as f32 * h * 0.13, pen)),
            "spiral_inset" => {
                let gap = h * 0.14;
                let mut inside = self.rect.shrink(1.5);
                let mut points = vec![inside.left_top()];
                while inside.height() > gap {
                    points.extend([inside.right_top(), inside.right_bottom(), inside.left_bottom()]);
                    inside.min.y += gap;
                    points.push(inside.left_top());
                    inside.min.x += gap;
                    points.push(inside.left_top());
                    inside.max -= Vec2::splat(gap);
                }
                self.line(points, pen);
            }
            "hilbert_curve" => {
                let mut points = Vec::new();
                let size = h * 0.96;
                let half = vec2(size / 2.0, 0.0);
                for middle in [self.rect.center() - half, self.rect.center() + half] {
                    let corner = middle - Vec2::splat(size / 2.0);
                    let cell = size / 8.0;
                    let curve = (0..64)
                        .map(|i| hilbert(8, i))
                        .map(|(x, y)| corner + vec2(x as f32 + 0.5, 7.0 - y as f32 + 0.5) * cell);
                    points.extend(curve);
                }
                self.line(points, pen);
            }
            "archimedean_chords" => {
                let turns = self.side() * 3.6;
                let at = |i: usize| {
                    let turn = i as f32 / 20.0;
                    self.rect.center() + Vec2::angled(turn * TAU) * (turn * h * 0.14)
                };
                self.line((0..=(turns * 20.0) as usize).map(at).collect(), pen);
            }
            "octagram_spiral" => {
                for ring in 1..=5 {
                    let radius = ring as f32 * h * 0.2;
                    let corner = |i: usize| {
                        let long = if i.is_multiple_of(2) { 1.0 } else { 0.74 };
                        self.rect.center() + Vec2::angled(i as f32 * PI / 8.0) * radius * long
                    };
                    self.line((0..=16).map(corner).collect(), pen);
                }
            }
            "hollow" => self.ring(h * 0.16, self.stroke(1.75)),
            "auto" | "default" => self.word("Auto"),
            _ => self.word("?"),
        }
    }

    fn zigzag(&self, up: f32, stroke: Stroke) {
        let count = (self.side() * 5.0) as i32;
        let corner = |i: i32| {
            let x = self.rect.left() + self.rect.width() * i as f32 / count as f32;
            pos2(x, self.at(0.0, if i % 2 == 0 { up } else { -up } * 0.86).y)
        };
        self.line((0..=count).map(corner).collect(), stroke);
    }

    /// Cubes that stand on a corner, cut through: lines in three directions that leave small and large triangles.
    /// `is_here` says where, from -1 to 1 in height.
    fn cubes(&self, spacing: f32, is_here: impl Fn(Vec2) -> bool) {
        let middle = self.rect.center();
        let wide = spacing * 2.0 / 3.0_f32.sqrt();
        let rows = (self.rect.height() / spacing) as i32 + 1;
        let columns = (self.rect.width() / wide) as i32 + 1;
        for row in -rows..=rows {
            for column in -columns..=columns {
                let shift = if row % 2 == 0 { 0.0 } else { 0.5 };
                let center = middle + vec2((column as f32 + shift) * wide, row as f32 * spacing);
                if !is_here((center - middle) / (self.rect.height() / 2.0)) {
                    continue;
                }
                // A cube seen from its corner: an outline of which every edge belongs to two, and three edges inside.
                for i in 0..3 {
                    let edge = Vec2::angled(PI / 6.0 + i as f32 * TAU / 3.0) * (wide / 3.0_f32.sqrt());
                    self.painter.line_segment([center, center + edge], self.stroke(LINE));
                    let next =
                        Vec2::angled(PI / 6.0 + i as f32 * TAU / 3.0 + PI / 3.0) * (wide / 3.0_f32.sqrt());
                    self.painter.line_segment([center + edge, center + next], self.stroke(LINE));
                    let last =
                        Vec2::angled(PI / 6.0 + i as f32 * TAU / 3.0 - PI / 3.0) * (wide / 3.0_f32.sqrt());
                    self.painter.line_segment([center + edge, center + last], self.stroke(LINE));
                }
            }
        }
    }

    fn honeycomb(&self, wide: f32, high: f32) {
        let side = self.rect.height() * 0.21;
        let (across, down) = (side * 3.0_f32.sqrt() * wide, side * 1.5 * high);
        let rows = (self.rect.height() / down) as i32 / 2 + 1;
        let columns = (self.rect.width() / across) as i32 / 2 + 1;
        for row in -rows..=rows {
            for column in -columns..=columns {
                let shift = if row % 2 == 0 { 0.0 } else { 0.5 };
                let center = self.rect.center() + vec2((column as f32 + shift) * across, row as f32 * down);
                // Three of the six edges; the others are drawn by the neighbors.
                let corner = |i: i32| {
                    let at = Vec2::angled(PI / 6.0 + i as f32 * PI / 3.0) * side;
                    center + vec2(at.x * wide, at.y * high)
                };
                self.line((-1..=2).map(corner).collect(), self.stroke(LINE));
            }
        }
    }

    /// Calls `each` with the centers of squares that cover everything.
    fn tiles(&self, step: f32, each: impl Fn(Pos2)) {
        let reach = |length: f32| (length / step / 2.0).ceil() as i32;
        for row in -reach(self.rect.height())..=reach(self.rect.height()) {
            for column in -reach(self.rect.width())..=reach(self.rect.width()) {
                each(self.rect.center() + vec2(column as f32, row as f32) * step);
            }
        }
    }

    fn ring(&self, inset: f32, stroke: Stroke) {
        let place = self.rect.shrink(inset);
        self.painter.rect_stroke(
            place,
            (self.rect.height() * 0.3 - inset).max(1.0),
            stroke,
            StrokeKind::Middle,
        );
    }

    // ---- Seams and walls ----

    /// A standing cylinder with the places where its layers begin.
    fn seam(&self, value: &str) {
        let (r, top, bottom) = (0.82, -0.58, 0.56);
        let oval = |y: f32, from: f32, to: f32| -> Vec<Pos2> {
            let at = |i: usize| {
                let angle = from + (to - from) * i as f32 / 24.0;
                self.at(angle.cos() * r, y + angle.sin() * 0.26)
            };
            (0..=24).map(at).collect()
        };
        let faint = self.faint(LINE);
        self.line(oval(top, 0.0, TAU), faint);
        self.line(oval(bottom, 0.0, PI), faint);
        for x in [-r, r] {
            self.painter.line_segment([self.at(x, top), self.at(x, bottom)], faint);
        }
        // On the front, as an angle from the left, and a height from 0 to 1.
        let front = |angle: f32, height: f32| {
            let angle = PI - angle * PI;
            self.at(angle.cos() * r, top + (bottom - top) * height + angle.sin() * 0.26)
        };
        let radius = self.rect.height() * 0.05;
        let heights = (0..6).map(|i| 0.06 + i as f32 * 0.175);
        match value {
            "aligned" => heights.for_each(|h| self.dot(front(0.3, h), radius)),
            "nearest" => {
                let places = [0.24, 0.32, 0.29, 0.4, 0.46, 0.42];
                heights.zip(places).for_each(|(h, at)| self.dot(front(at, h), radius));
            }
            "random" => {
                let places = [0.7, 0.2, 0.52, 0.88, 0.12, 0.62];
                heights.zip(places).for_each(|(h, at)| self.dot(front(at, h), radius));
            }
            // Seen through the front: wherever each layer reaches farthest back, or one above the other.
            "back" | "aligned_back" => {
                let is_aligned = value == "aligned_back";
                let back = |x: f32, h: f32| self.at(x, top - 0.24 + (bottom - top) * h);
                if is_aligned {
                    self.line(vec![back(0.0, 0.0), back(0.0, 1.0)], self.stroke(1.0));
                }
                let places = [-0.1, 0.12, -0.02, 0.16, -0.14, 0.06];
                heights.zip(places).for_each(|(h, x)| {
                    let at = back(if is_aligned { 0.0 } else { x }, h + 0.06);
                    if is_aligned {
                        self.dot(at, radius);
                    } else {
                        self.painter.circle_stroke(at, radius * 0.9, self.stroke(1.0));
                    }
                });
            }
            _ => self.word("?"),
        }
    }

    /// The corner of three walls, with the turn of each.
    fn wall_order(&self, value: &str) {
        // From the outside in.
        let turns = match value {
            "inner_outer" => ["3", "2", "1"],
            "outer_inner" => ["1", "2", "3"],
            "inner_outer_inner" => ["2", "1", "3"],
            _ => return self.word("?"),
        };
        let (h, wide) = (self.rect.height(), self.rect.width());
        for (i, turn) in turns.into_iter().enumerate() {
            let inset = h * (0.2 + 0.3 * i as f32);
            let y = self.rect.top() + inset;
            let is_first = turn == "1";
            let stroke = if is_first { self.stroke(2.5) } else { self.faint(2.5) };
            let end = pos2(self.rect.right(), y);
            self.painter.line_segment([pos2(self.rect.left() + wide * 0.34, y), end], stroke);
            // Side by side too, because the lines are closer than digits are high.
            let at = pos2(self.rect.left() + wide * (0.06 + 0.11 * i as f32), y);
            self.painter.text(at, Align2::CENTER_CENTER, turn, Type::Caption.font(), self.ink);
        }
    }

    // ---- Brims ----

    /// A part with a hole from above, on what holds it to the plate.
    fn brim(&self, value: &str) {
        if value == "auto" {
            return self.word("Auto");
        }
        let part = Rect::from_center_size(
            self.rect.center(),
            vec2(self.rect.width() * 0.56, self.rect.height() * 0.5),
        );
        let hole = Rect::from_center_size(part.center(), part.size() * vec2(0.62, 0.52));
        let (thin, step) = (self.stroke(1.0), self.rect.height() * 0.085);
        if matches!(value, "outer" | "outer_and_inner") {
            for i in 1..=3 {
                self.painter.rect_stroke(
                    part.expand(i as f32 * step),
                    2.0 + i as f32,
                    thin,
                    StrokeKind::Middle,
                );
            }
        }
        if matches!(value, "ears" | "painted") {
            let corners: &[Pos2] = if value == "ears" {
                &[part.left_top(), part.right_top(), part.left_bottom(), part.right_bottom()]
            } else {
                &[part.left_bottom(), part.right_top()]
            };
            for corner in corners {
                self.painter.circle(*corner, step * 2.6, self.ink.gamma_multiply(0.25), thin);
            }
        }
        if value == "leading_edge" {
            for i in 1..=3 {
                let x = part.left() - i as f32 * step * 1.3;
                self.painter.vline(x, part.y_range(), thin);
            }
        }
        // The part itself, as a frame around its hole.
        let wall = |min: Pos2, max: Pos2| {
            let place = Rect::from_min_max(min, max);
            self.painter.rect_filled(place, 0.0, self.ink.gamma_multiply(0.55));
        };
        wall(part.min, pos2(part.right(), hole.top()));
        wall(pos2(part.left(), hole.bottom()), part.max);
        wall(pos2(part.left(), hole.top()), hole.left_bottom());
        wall(hole.right_top(), pos2(part.right(), hole.bottom()));
        if matches!(value, "inner" | "outer_and_inner") {
            for i in 1..=2 {
                self.painter.rect_stroke(hole.shrink(i as f32 * step), 1.0, thin, StrokeKind::Middle);
            }
        }
    }

    // ---- Supports ----

    /// A part from the side that reaches out to the right, over what is to hold it up.
    fn overhang(&self) {
        let ink = self.ink.gamma_multiply(0.55);
        let post = Rect::from_min_max(self.at(-self.side() * 0.8, -0.8), self.at(-self.side() * 0.36, 0.86));
        let arm = Rect::from_min_max(self.at(-self.side() * 0.8, -0.8), self.at(self.side() * 0.8, -0.44));
        self.painter.rect_filled(arm, 1.0, ink);
        self.painter.rect_filled(post.with_min_y(arm.bottom()), 0.0, ink);
        self.painter.hline(self.rect.x_range(), self.at(0.0, 0.92).y, self.faint(1.0));
    }

    /// The room below the arm, from 0 to 1 in both directions.
    fn below(&self, x: f32, y: f32) -> Pos2 {
        self.at(self.side() * (-0.24 + 1.04 * x), -0.38 + 1.24 * y)
    }

    fn posts(&self, count: usize, floors: usize, stroke: Stroke) {
        for i in 0..count {
            let x = (i as f32 + 0.5) / count as f32;
            self.painter.line_segment([self.below(x, 0.0), self.below(x, 1.0)], stroke);
        }
        for i in 0..floors {
            let y = (i as f32 + 0.5) / floors as f32;
            self.painter.line_segment([self.below(0.0, y), self.below(1.0, y)], stroke);
        }
    }

    fn tree(&self, trunk: f32, is_curved: bool) {
        let branch = |to: f32, from: f32| {
            let points = (0..=10).map(|i| {
                let t = i as f32 / 10.0;
                let bend = if is_curved { t * t * (3.0 - 2.0 * t) } else { t };
                self.below(0.5 + (to - 0.5) * bend, from * (1.0 - t))
            });
            self.line(points.collect(), self.stroke(trunk * 0.62));
        };
        self.painter.line_segment([self.below(0.5, 0.5), self.below(0.5, 1.0)], self.stroke(trunk));
        for (to, from) in [(0.06, 0.72), (0.34, 0.55), (0.66, 0.55), (0.94, 0.72)] {
            branch(to, from);
        }
    }

    fn support_type(&self, value: &str) {
        self.overhang();
        if value.starts_with("tree") {
            self.tree(2.5, true);
        } else {
            self.posts(6, 0, self.stroke(LINE));
        }
        // Where somebody painted, rather than wherever it is needed.
        if value.ends_with("manual") {
            let y = self.at(0.0, -0.44).y;
            let (from, to) = (self.below(0.0, 0.0).x, self.below(1.0, 0.0).x);
            self.painter.line_segment([pos2(from, y), pos2(to, y)], self.stroke(3.5));
        }
    }

    fn support_style(&self, value: &str) {
        if value == "default" {
            return self.word("Auto");
        }
        self.overhang();
        match value {
            "grid" => self.posts(4, 3, self.stroke(LINE)),
            "snug" => {
                self.posts(5, 0, self.stroke(LINE));
                let place = Rect::from_min_max(self.below(0.0, 0.0), self.below(1.0, 1.0));
                self.painter.rect_stroke(place, 0.0, self.stroke(LINE), StrokeKind::Middle);
            }
            "organic" => self.tree(3.0, true),
            "tree_slim" => self.tree(1.5, false),
            "tree_strong" => self.tree(4.5, false),
            "tree_hybrid" => {
                self.tree(2.0, false);
                self.posts(6, 0, self.faint(1.0));
            }
            _ => self.word("?"),
        }
    }

    // ---- Ironing ----

    /// Steps from the side. What is ironed is thick.
    fn ironing(&self, value: &str) {
        let s = self.side() * 0.86;
        let steps = [(-s, 0.4), (-s * 0.34, -0.1), (s * 0.34, -0.6)];
        let mut outline = vec![self.at(-s, 0.84)];
        for (i, (x, y)) in steps.into_iter().enumerate() {
            let end = steps.get(i + 1).map_or(s, |next| next.0);
            outline.extend([self.at(x, y), self.at(end, y)]);
        }
        outline.extend([self.at(s, 0.84), self.at(-s, 0.84)]);
        self.line(outline, self.faint(LINE));
        let is_ironed = |i: usize| match value {
            "topmost" => i == 2,
            "top" | "solid" => true,
            _ => false,
        };
        for (i, (x, y)) in steps.into_iter().enumerate() {
            let end = steps.get(i + 1).map_or(s, |next| next.0);
            if is_ironed(i) {
                self.painter.line_segment([self.at(x, y), self.at(end, y)], self.stroke(3.0));
            }
            if value == "solid" {
                self.painter.line_segment([self.at(x, y + 0.2), self.at(s, y + 0.2)], self.stroke(LINE));
            }
        }
    }
}

/// The cell that a curve through `side` × `side` cells reaches after `step` steps.
fn hilbert(side: usize, step: usize) -> (usize, usize) {
    let (mut x, mut y, mut rest) = (0, 0, step);
    let mut size = 1;
    while size < side {
        let right = 1 & (rest / 2);
        let up = 1 & (rest ^ right);
        if up == 0 {
            if right == 1 {
                (x, y) = (size - 1 - x, size - 1 - y);
            }
            (x, y) = (y, x);
        }
        x += size * right;
        y += size * up;
        rest /= 4;
        size *= 2;
    }
    (x, y)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::state::catalogue::catalogue;

    #[test]
    fn every_choice_has_a_picture_of_its_own() {
        let ctx = egui::Context::default();
        for (name, first) in FIRST {
            let setting = catalogue().get(name).unwrap();
            let values: Vec<&str> = setting.choices().iter().map(|choice| choice.value).collect();
            assert!(first.iter().all(|value| values.contains(value)), "{name}: {first:?} of {values:?}");
            let mut seen: HashMap<String, &str> = HashMap::new();
            for value in values {
                let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    let rect = Rect::from_min_size(pos2(10.0, 10.0), vec2(56.0, 28.0));
                    draw(name, value, ui.painter(), rect, Color32::BLACK);
                });
                output.textures_delta.clear();
                let shapes = format!("{:?}", output.shapes);
                assert!(
                    !output.shapes.is_empty() && !shapes.contains("\"?\""),
                    "{name}: nothing for {value}"
                );
                if let Some(other) = seen.insert(shapes, value) {
                    panic!("{name}: {other} looks like {value}");
                }
            }
        }
    }

    #[test]
    fn a_hilbert_curve_goes_to_a_neighbor_with_every_step() {
        let cells: Vec<_> = (0..64).map(|i| hilbert(8, i)).collect();
        let is_near = |two: &[(usize, usize)]| two[0].0.abs_diff(two[1].0) + two[0].1.abs_diff(two[1].1) == 1;
        assert!(cells.windows(2).all(is_near));
        assert_eq!((cells[0], cells[63]), ((0, 0), (7, 0)), "two side by side are one line");
    }
}
