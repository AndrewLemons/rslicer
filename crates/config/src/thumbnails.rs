//! The list of thumbnails to embed in G-code: `48x48/PNG, 300x300/QOI`.

use rslicer_compat::parse_f64_prefix;

use crate::enums::ThumbnailFormat;
use crate::text;
use crate::value::ConfigEnum;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thumbnail {
    pub width: f64,
    pub height: f64,
    pub format: ThumbnailFormat,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ThumbnailError {
    #[error("invalid thumbnail `{0}`; expected WIDTHxHEIGHT/FORMAT")]
    Malformed(String),
    #[error("the size of thumbnail `{0}` is out of range")]
    OutOfRange(String),
    #[error("unknown format of thumbnail `{0}`")]
    UnknownFormat(String),
}

/// Parses a comma-separated list. Entries without a format use `default`.
///
/// Orca: Thumbnails.cpp::make_and_check_thumbnail_list
pub fn parse_thumbnails(list: &str, default: ThumbnailFormat) -> Result<Vec<Thumbnail>, ThumbnailError> {
    list.split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(|item| parse_one(item, default))
        .collect()
}

fn parse_one(item: &str, default: ThumbnailFormat) -> Result<Thumbnail, ThumbnailError> {
    let malformed = || ThumbnailError::Malformed(item.to_owned());
    let (size, format) = item
        .split_once('/')
        .map_or((item, ""), |(size, rest)| (size, rest.split('/').next().unwrap_or_default().trim()));
    let (width, height) = size.split_once('x').ok_or_else(malformed)?;
    let dimension = |text| parse_f64_prefix(text).map(|(v, _)| v).ok_or_else(malformed);
    let (width, height) = (dimension(width)?, dimension(height)?);
    if !(width > 0.0 && width < 1000.0 && height > 0.0 && height < 1000.0) {
        return Err(ThumbnailError::OutOfRange(item.to_owned()));
    }
    let format = if format.is_empty() {
        default
    } else {
        ThumbnailFormat::from_orca_name(&format.to_ascii_uppercase())
            .ok_or_else(|| ThumbnailError::UnknownFormat(item.to_owned()))?
    };
    Ok(Thumbnail { width, height, format })
}

/// Reverses [`parse_thumbnails`].
pub fn format_thumbnails(list: &[Thumbnail]) -> String {
    let items = list
        .iter()
        .map(|t| format!("{}x{}/{}", text::number(t.width), text::number(t.height), t.format.orca_name()));
    items.collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_round_trip() {
        let list = parse_thumbnails("48x48, 300x200/qoi/extra,", ThumbnailFormat::Jpg).unwrap();
        assert_eq!(format_thumbnails(&list), "48x48/JPG, 300x200/QOI");
        assert_eq!(parse_thumbnails("", ThumbnailFormat::Png), Ok(vec![]));
    }

    #[test]
    fn errors_name_the_entry() {
        let parse = |s| parse_thumbnails(s, ThumbnailFormat::Png).unwrap_err();
        assert_eq!(parse("48"), ThumbnailError::Malformed("48".into()));
        assert_eq!(parse("48x48,0x20"), ThumbnailError::OutOfRange("0x20".into()));
        assert_eq!(parse("48x48/GIF"), ThumbnailError::UnknownFormat("48x48/GIF".into()));
    }
}
