//! Pictures of printers and their beds, for the interface.

use std::borrow::Cow;

use crate::pack::PackError;

const MAGIC: [u8; 8] = *b"RSLAST\0\x01";
const HEADER: usize = 12;
const ENTRY: usize = 12;

/// Marks a file among the [`Assets`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AssetId(pub(crate) u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    Png,
    Svg,
    Stl,
}

impl Format {
    const ALL: [Self; 3] = [Self::Png, Self::Svg, Self::Stl];

    #[cfg(feature = "pack")]
    pub(crate) fn of(path: &std::path::Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "png" => Some(Self::Png),
            "svg" => Some(Self::Svg),
            "stl" => Some(Self::Stl),
            _ => None,
        }
    }
}

/// The files that belong to the preset library.
#[derive(Clone, Copy, Debug)]
pub struct Assets {
    /// Magic and count, for each file its format, stored size and size, then the files.
    pack: &'static [u8],
}

impl Assets {
    /// The files that come with the program. Programs that never call this do not contain them.
    pub fn embedded() -> Self {
        Self { pack: include_bytes!("../data/assets.pack") }
    }

    pub fn open(pack: &'static [u8]) -> Result<Self, PackError> {
        if pack.get(..MAGIC.len()) != Some(&MAGIC) {
            return Err(PackError::Foreign);
        }
        Ok(Self { pack })
    }

    fn number(self, at: usize) -> Result<usize, PackError> {
        let bytes = self.pack.get(at..at + 4).ok_or(PackError::Corrupt)?;
        Ok(u32::from_le_bytes(bytes.try_into().expect("four bytes")) as usize)
    }

    pub fn len(self) -> usize {
        self.number(MAGIC.len()).unwrap_or(0)
    }

    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    pub fn get(self, id: AssetId) -> Result<(Format, Cow<'static, [u8]>), PackError> {
        let index = id.0 as usize;
        if index >= self.len() {
            return Err(PackError::Corrupt);
        }
        let entry = |i: usize, field: usize| self.number(HEADER + i * ENTRY + field * 4);
        let mut start = HEADER + self.len() * ENTRY;
        for i in 0..index {
            start += entry(i, 1)?;
        }
        let format = *Format::ALL.get(entry(index, 0)?).ok_or(PackError::Corrupt)?;
        let data = self.pack.get(start..start + entry(index, 1)?).ok_or(PackError::Corrupt)?;
        Ok(match format {
            Format::Png => (format, data.into()),
            _ => (format, crate::pack::decompress(data, entry(index, 2)?)?.into()),
        })
    }
}

#[cfg(feature = "pack")]
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Source {
    pub format: Format,
    pub data: Vec<u8>,
}

#[cfg(feature = "pack")]
pub(crate) fn pack(files: Vec<Source>) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    let number = |n: usize| (n as u32).to_le_bytes();
    out.extend(number(files.len()));
    let mut body = Vec::new();
    for file in files {
        let stored = match file.format {
            Format::Png => file.data.clone(),
            _ => crate::pack::write::compress(&file.data),
        };
        out.extend(number(file.format as usize));
        out.extend(number(stored.len()));
        out.extend(number(file.data.len()));
        body.extend(stored);
    }
    out.extend(body);
    out
}
