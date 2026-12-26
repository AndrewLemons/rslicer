//! Pictures from libraries of presets, decoded when they come into view.

use std::collections::HashMap;

use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use rslicer_presets::{Libraries, LibraryId};

use crate::state::models::{Model, asset};

/// Pictures are shrunk to at most this many pixels on a side, which is sharp at the size they are shown.
const SIDE: u32 = 256;

#[derive(Default)]
pub struct Images {
    /// `None` for what could not be read.
    loaded: HashMap<(LibraryId, String), Option<TextureHandle>>,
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
}

fn decode(bytes: &[u8]) -> Option<ColorImage> {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png).ok()?;
    let image = if image.width().max(image.height()) > SIDE { image.thumbnail(SIDE, SIDE) } else { image };
    let image = image.into_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, &image))
}
