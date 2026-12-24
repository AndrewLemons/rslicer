//! Pictures of the print in the comments of a file, for the screens of printers.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::fmt::Write;
use std::io::Cursor;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::{FilterType, resize};
use image::{ExtendedColorType, ImageEncoder, ImageError, RgbImage, RgbaImage};
use rslicer_config::enums::ThumbnailFormat;

const ROW: usize = 78;
const JPEG_QUALITY: u8 = 85;

/// Encodes pictures as comments, in the order in which the settings list them.
// Orca: Thumbnails.hpp::export_thumbnails_to_file
pub fn write_thumbnails(pictures: &[(ThumbnailFormat, RgbaImage)]) -> Result<String, ImageError> {
    let mut out = String::new();
    let mut is_first_qidi = true;
    for (i, (format, picture)) in pictures.iter().enumerate() {
        let mut data = Cursor::new(Vec::new());
        let tag = match format {
            ThumbnailFormat::Png => {
                picture.write_to(&mut data, image::ImageFormat::Png)?;
                "thumbnail"
            }
            ThumbnailFormat::Qoi => {
                picture.write_to(&mut data, image::ImageFormat::Qoi)?;
                "thumbnail_QOI"
            }
            ThumbnailFormat::Jpg => {
                // JPEG has no transparency.
                let pixels = picture.pixels().flat_map(|p| [p[0], p[1], p[2]]).collect();
                let opaque =
                    RgbImage::from_raw(picture.width(), picture.height(), pixels).unwrap_or_default();
                JpegEncoder::new_with_quality(&mut data, JPEG_QUALITY).write_image(
                    &opaque,
                    opaque.width(),
                    opaque.height(),
                    ExtendedColorType::Rgb8,
                )?;
                "thumbnail_JPG"
            }
            ThumbnailFormat::BttTft => {
                bigtree(picture, &mut out);
                if i + 1 == pictures.len() {
                    out.push_str("; bigtree thumbnail end\r\n\r\n");
                }
                continue;
            }
            ThumbnailFormat::ColPic => {
                let tag = if std::mem::take(&mut is_first_qidi) { "gimage" } else { "simage" };
                let _ = write!(out, "\n\n;{tag}:{}\n\n", col_pic(picture));
                continue;
            }
        };
        let text = BASE64_STANDARD.encode(data.into_inner());
        let (width, height, len) = (picture.width(), picture.height(), text.len());
        let _ = write!(out, "; THUMBNAIL_BLOCK_START\n\n;\n; {tag} begin {width}x{height} {len}\n");
        for row in text.as_bytes().chunks(ROW) {
            out.push_str("; ");
            out.extend(row.iter().map(|&b| char::from(b)));
            out.push('\n');
        }
        let _ = write!(out, "; {tag} end\n; THUMBNAIL_BLOCK_END\n\n");
    }
    Ok(out)
}

const fn rgb565(r: u8, g: u8, b: u8) -> u16 {
    (r as u16 >> 3) << 11 | (g as u16 >> 2) << 5 | b as u16 >> 3
}

/// Rows of hexadecimal colors, for BIGTREETECH's screens.
// Orca: Thumbnails.cpp::compress_thumbnail_btt_tft
fn bigtree(picture: &RgbaImage, out: &mut String) {
    let _ = write!(out, ";{:04x}{:04x}\r\n", picture.width(), picture.height());
    for row in picture.rows() {
        out.push(';');
        for pixel in row {
            let [r, g, b, a] = pixel.0;
            let dim = |v: u8| (u16::from(v) * u16::from(a) / 255) as u8;
            let color = match rgb565(dim(r), dim(g), dim(b)) {
                // Nearly black. The firmware takes these for something else.
                0x0020 | 0x0841 | 0x0861 => 0,
                color => color,
            };
            let _ = write!(out, "{color:04x}");
        }
        out.push_str("\r\n");
    }
}

/// Run lengths of palette colors, for QIDI's and Elegoo's screens.
// Orca: Thumbnails.cpp::compress_thumbnail_colpic, ColPicEncode
fn col_pic(picture: &RgbaImage) -> String {
    const MAX_SIZE: u32 = 512;
    const MAX_COLORS: usize = 1024;
    const BACKGROUND: u16 = rgb565(46, 51, 72);

    let (w, h) = picture.dimensions();
    let scaled;
    let picture = if w.max(h) > MAX_SIZE {
        let fit = |size: u32| (size * MAX_SIZE / w.max(h)).max(1);
        scaled = resize(picture, fit(w), fit(h), FilterType::Triangle);
        &scaled
    } else {
        picture
    };
    let colors: Vec<u16> =
        picture.pixels().map(|p| if p[3] == 0 { BACKGROUND } else { rgb565(p[0], p[1], p[2]) }).collect();

    // The most frequent colors come first, and later ones before earlier ones.
    let mut counts: HashMap<u16, (usize, usize)> = HashMap::new();
    for (i, &color) in colors.iter().enumerate() {
        counts.entry(color).or_insert((0, i)).0 += 1;
    }
    let mut palette: Vec<u16> = counts.keys().copied().collect();
    palette.sort_unstable_by_key(|color| Reverse(counts[color]));
    let rest = palette.split_off(palette.len().min(MAX_COLORS));
    let mut index: HashMap<u16, usize> = palette.iter().enumerate().map(|(i, &c)| (c, i)).collect();
    for color in rest {
        let channels = |c: u16| [c >> 11, c >> 5 & 0x3F, c & 0x1F];
        let distance = |i: usize| -> u16 {
            channels(palette[i]).iter().zip(channels(color)).map(|(a, b)| a.abs_diff(b)).sum()
        };
        index.insert(color, (0..palette.len()).min_by_key(|&i| distance(i)).unwrap_or(0));
    }

    let mut data = Vec::new();
    let mut page = 0;
    let indices: Vec<usize> = colors.iter().map(|c| index[c]).collect();
    for run in indices.chunk_by(|a, b| a == b) {
        let color = run[0];
        for part in run.chunks(255) {
            if page != color / 32 {
                page = color / 32;
                data.push(7 << 5 | page as u8);
            }
            let low = (color % 32) as u8;
            if part.len() <= 6 {
                data.push((part.len() as u8) << 5 | low);
            } else {
                data.extend([low, part.len() as u8]);
            }
        }
    }

    // Version 3, then the size of the picture, a signature, and the sizes of palette and data
    let mut bytes = vec![3, 0, 0, 0];
    for v in
        [picture.width(), picture.height(), 0x05DD_C33C, palette.len() as u32 * 2, data.len() as u32, 0, 0]
    {
        bytes.extend(v.to_le_bytes());
    }
    bytes.extend(palette.iter().flat_map(|c| c.to_le_bytes()));
    bytes.extend(data);
    bytes.resize(bytes.len() + 3 - bytes.len() % 3, 0);
    let mut text = String::with_capacity(bytes.len() * 4 / 3);
    for &[a, b, c] in bytes.as_chunks().0 {
        for bits in [a >> 2, (a & 3) << 4 | b >> 4, (b & 15) << 2 | c >> 6, c & 63] {
            let letter = bits + b'0';
            text.push(if letter == b'\\' { '~' } else { char::from(letter) });
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    fn picture() -> RgbaImage {
        RgbaImage::from_fn(20, 10, |x, y| match (x, y) {
            (0..10, _) => Rgba([0, 0, 0, 0]),
            (_, 0) => Rgba([255, 0, 0, 255]),
            _ => Rgba([0, 255, 0, 128]),
        })
    }

    #[test]
    fn png_and_qoi_survive() {
        for (format, tag) in [(ThumbnailFormat::Png, "thumbnail"), (ThumbnailFormat::Qoi, "thumbnail_QOI")] {
            let text = write_thumbnails(&[(format, picture())]).expect("valid");
            let begin = format!("; {tag} begin 20x10 ");
            let (_, rest) = text.split_once(&begin).expect("has a header");
            let (len, rest) = rest.split_once('\n').expect("has rows");
            let (rows, _) = rest.split_once(&format!("; {tag} end")).expect("has an end");
            assert!(rows.lines().all(|l| l.len() <= ROW + 2));
            let data: String = rows.lines().map(|l| &l[2..]).collect();
            assert_eq!(data.len(), len.parse::<usize>().expect("a number"));
            let bytes = BASE64_STANDARD.decode(data).expect("base64");
            assert_eq!(image::load_from_memory(&bytes).expect("a picture").to_rgba8(), picture());
        }
    }

    #[test]
    fn bigtree_gets_rows_of_colors() {
        let text = write_thumbnails(&[(ThumbnailFormat::BttTft, picture())]).expect("valid");
        let mut lines = text.split("\r\n");
        assert_eq!(lines.next(), Some(";0014000a"));
        assert_eq!(lines.next(), Some(&*format!(";{}{}", "0000".repeat(10), "f800".repeat(10))));
        assert_eq!(lines.next(), Some(&*format!(";{}{}", "0000".repeat(10), "0400".repeat(10))));
        assert!(text.ends_with("\r\n; bigtree thumbnail end\r\n\r\n"));
    }

    #[test]
    fn colpic_packs_runs() {
        let text =
            write_thumbnails(&[(ThumbnailFormat::ColPic, picture()), (ThumbnailFormat::ColPic, picture())])
                .expect("valid");
        assert!(text.contains(";gimage:") && text.contains(";simage:"));
        let code = text.trim().strip_prefix(";gimage:").and_then(|t| t.split('\n').next()).expect("has data");
        let sextets: Vec<u8> = code.bytes().map(|b| if b == b'~' { b'\\' } else { b } - b'0').collect();
        let bytes: Vec<u8> = sextets
            .chunks(4)
            .flat_map(|c| [c[0] << 2 | c[1] >> 4, c[1] << 4 | c[2] >> 2, c[2] << 6 | c[3]])
            .collect();
        assert_eq!(&bytes[4..12], &[20, 0, 0, 0, 10, 0, 0, 0]);
        let palette: Vec<u16> =
            (0..3).map(|i| u16::from_le_bytes([bytes[32 + 2 * i], bytes[33 + 2 * i]])).collect();
        assert_eq!(palette, [BACKGROUND, 0x07E0, 0xF800]);
        // Ten pixels of background, then ten red ones
        assert_eq!(&bytes[38..42], &[0, 10, 2, 10]);
        const BACKGROUND: u16 = rgb565(46, 51, 72);
    }
}
