//! Spacing, sizes, radii and times.

use egui::{Context, Rect, Ui};

use super::{Density, current};

/// Distances. Everything is on a grid of 4 pt, with 2 and 6 for what belongs closely together.
pub mod space {
    pub const HAIR: f32 = 2.0;
    pub const XS: f32 = 4.0;
    pub const S: f32 = 6.0;
    pub const M: f32 = 8.0;
    pub const L: f32 = 12.0;
    pub const XL: f32 = 16.0;
    pub const XXL: f32 = 24.0;
    pub const XXXL: f32 = 32.0;
    /// Between panels, and between a panel and the edge of the window.
    pub const GAP: f32 = M;
    /// Between the edge of a panel and what is in it.
    pub const INSET: f32 = L;
}

pub mod radius {
    pub const PANEL: u8 = 12;
    /// Cards, thumbnails and tiles in a panel.
    pub const CARD: u8 = 8;
    pub const CONTROL: u8 = 6;
    /// Small marks: badges, swatches, key caps.
    pub const MARK: u8 = 4;
    pub const POPOVER: u8 = 10;
    pub const SHEET: u8 = 14;

    /// The radius of something that lies `inset` points inside a corner of radius `outer`, so that both share a center.
    pub const fn inside(outer: u8, inset: u8) -> u8 {
        let radius = outer.saturating_sub(inset);
        if radius < 2 { 2 } else { radius }
    }
}

pub mod size {
    /// The capsules of the top row.
    pub const CAPSULE: f32 = 44.0;
    pub const PRIMARY: f32 = 32.0;
    /// Rows with two lines and a picture or a sign beside them.
    pub const TALL_ROW: f32 = 48.0;
    /// The color of a filament, with its number, in a row or button.
    pub const SWATCH: f32 = 18.0;
    pub const DOCK_TOOL: egui::Vec2 = egui::vec2(44.0, 48.0);
    /// The least size of anything to click, and the height of controls within a row or a line of text.
    pub const TARGET: f32 = 24.0;
    /// In rows and buttons.
    pub const ICON: f32 = 16.0;
    pub const ICON_DOCK: f32 = 18.0;
    /// Chevrons and signs within a line.
    pub const ICON_SMALL: f32 = 14.0;
    /// The dot of what is changed.
    pub const DOT: f32 = 6.0;
}

pub const RADIUS: u8 = radius::CONTROL;

/// The height of rows and controls at the density in use.
pub fn row_height(ui: &Ui) -> f32 {
    match current(ui.ctx()).density {
        Density::Comfortable => 28.0,
        Density::Compact => size::TARGET,
    }
}

/// `rect` moved to whole pixels, for sharp hairlines.
pub fn snapped(ctx: &Context, rect: Rect) -> Rect {
    use egui::emath::GuiRounding as _;
    rect.round_to_pixels(ctx.pixels_per_point())
}

pub mod motion {
    use egui::{Context, Id};

    /// Hover and press.
    pub const QUICK: f32 = 0.10;
    /// Panels, pages, disclosure, sliding segments.
    pub const PANEL: f32 = 0.17;
    pub const CAMERA: f32 = 0.25;

    pub fn ease_out_cubic(t: f32) -> f32 {
        1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
    }

    #[derive(Clone, Copy)]
    struct Way {
        from: f32,
        to: f32,
        start: f64,
    }

    /// Where the way to `target` is now. The first call for an `id` is there at once, and so is every one with reduced
    /// motion.
    pub fn eased(ctx: &Context, id: Id, target: f32, seconds: f32) -> f32 {
        let now = ctx.input(|i| i.time);
        let id = id.with("eased");
        let settled = Way { from: target, to: target, start: f64::NEG_INFINITY };
        if super::super::reduced_motion(ctx) {
            ctx.data_mut(|d| d.insert_temp(id, settled));
            return target;
        }
        let old: Option<Way> = ctx.data(|d| d.get_temp(id));
        let at = |way: Way| {
            let t = if way.start.is_finite() { (now - way.start) as f32 / seconds } else { 1.0 };
            (egui::lerp(way.from..=way.to, ease_out_cubic(t)), t < 1.0)
        };
        let way = match old {
            None => settled,
            Some(way) if way.to == target => way,
            Some(way) => Way { from: at(way).0, to: target, start: now },
        };
        if old.is_none_or(|old| old.to != way.to) {
            ctx.data_mut(|d| d.insert_temp(id, way));
        }
        let (value, is_moving) = at(way);
        if is_moving {
            ctx.request_repaint();
        }
        value
    }

    /// The same from 0 for false to 1 for true.
    pub fn toggled(ctx: &Context, id: Id, on: bool, seconds: f32) -> f32 {
        eased(ctx, id, if on { 1.0 } else { 0.0 }, seconds)
    }

    #[cfg(test)]
    mod tests {
        use egui::RawInput;

        use super::*;

        #[test]
        fn values_arrive_and_turn_back_without_a_jump() {
            let ctx = Context::default();
            crate::theme::install(&ctx);
            let id = Id::unique("value");
            let step = |time: f64, target: f32| {
                let mut value = 0.0;
                let input = RawInput { time: Some(time), ..RawInput::default() };
                ctx.run_ui(input, |ui| value = eased(ui.ctx(), id, target, 0.2))
                    .drop_without_applying_deltas();
                value
            };
            assert_eq!(step(0.0, 1.0), 1.0);
            assert_eq!(step(1.0, 3.0), 1.0);
            let halfway = step(1.1, 3.0);
            assert!(halfway > 2.0 && halfway < 3.0, "{halfway}");
            assert_eq!(step(1.1, 0.0), halfway);
            assert_eq!(step(1.5, 0.0), 0.0);
            crate::theme::set_reduced_motion(&ctx, true);
            assert_eq!(step(1.6, 5.0), 5.0);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn corners_share_a_center() {
        use super::radius::{PANEL, inside};
        assert_eq!(inside(PANEL, 4), 8);
        assert_eq!(inside(PANEL, 12), 2);
    }
}
