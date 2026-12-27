//! Pictures from libraries of presets, decoded when they come into view.

use std::collections::HashMap;

use egui::{Color32, ColorImage, Context, Rect, TextureHandle, TextureOptions, Ui, pos2};
use rslicer_presets::{Libraries, LibraryId};
use rslicer_ui::theme::colors;

use crate::state::models::{Model, asset};

/// Pictures are shrunk to at most this many pixels on a side, which is sharp at the size they are shown.
const SIDE: u32 = 256;

#[derive(Default)]
pub struct Images {
    /// `None` for what could not be read.
    loaded: HashMap<(LibraryId, String), Option<TextureHandle>>,
    logo: Option<TextureHandle>,
    /// The frame in which a picture was last decoded.
    busy: Option<u64>,
}

impl Images {
    /// The picture of a printer if it is ready. Decodes one per frame, so that opening a long list never stalls.
    pub fn of(&mut self, ctx: &Context, libraries: &Libraries, model: &Model) -> Option<&TextureHandle> {
        let id = model.image.as_ref()?;
        if !self.loaded.contains_key(id) {
            let frame = ctx.cumulative_pass_nr();
            ctx.request_repaint();
            if self.busy == Some(frame) {
                return None;
            }
            self.busy = Some(frame);
            let bytes = libraries.get(&id.0).and_then(|library| asset(library, &id.1));
            let image = bytes.and_then(|bytes| decode(&bytes));
            let texture =
                image.map(|image| ctx.load_texture(format!("{id:?}"), image, TextureOptions::LINEAR));
            self.loaded.insert(id.clone(), texture);
        }
        self.loaded.get(id)?.as_ref()
    }

    /// Draws the icon of the app.
    pub fn logo(&mut self, ui: &Ui, rect: Rect) {
        const FILE: &[u8] = include_bytes!("../../../../assets/icon.png");
        if self.logo.is_none() {
            let image = decode(FILE);
            self.logo = image.map(|image| ui.ctx().load_texture("logo", image, TextureOptions::LINEAR));
        }
        if let Some(logo) = &self.logo {
            fit(ui, logo, rect);
        }
    }
}

fn decode(bytes: &[u8]) -> Option<ColorImage> {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png).ok()?;
    let image = if image.width().max(image.height()) > SIDE { image.thumbnail(SIDE, SIDE) } else { image };
    let image = image.into_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, &image))
}

/// The ground of a picture of a printer. Many of them are black, so it is light in the dark too.
pub fn tile(ui: &Ui, rect: Rect, corner: u8) {
    let c = colors(ui);
    let fill = if ui.visuals().dark_mode { c.ink_2 } else { c.sunken };
    ui.painter().rect_filled(rect, corner, fill);
}

/// Draws a picture as large as fits, in the middle.
pub fn fit(ui: &Ui, texture: &TextureHandle, rect: Rect) {
    let size = texture.resolution_vec2();
    let scale = (rect.width() / size.x).min(rect.height() / size.y);
    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let place = Rect::from_center_size(rect.center(), size * scale);
    ui.painter().image(texture.id(), place, whole, Color32::WHITE);
}
