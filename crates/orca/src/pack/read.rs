use std::ops::Range;

use rslicer_config::{DynamicConfig, OptionId, Value, legacy, text};

use super::wire::Reader;
use super::{Detail, MAGIC, ModelRecord, PackError, Record, Str, VendorRecord};
use crate::kind::Kind;

/// All strings in one allocation.
#[derive(Debug, Default)]
struct Strings {
    text: String,
    ends: Vec<u32>,
}

impl Strings {
    fn get(&self, index: usize) -> &str {
        let start = if index == 0 { 0 } else { self.ends[index - 1] as usize };
        &self.text[start..self.ends[index] as usize]
    }

    fn finish(&mut self) {
        self.ends.push(self.text.len() as u32);
    }
}

/// The decoded index. All ids in it are valid.
#[derive(Debug)]
pub(crate) struct Index {
    strings: Strings,
    /// The ids of the presets of each kind.
    pub kinds: [Range<u32>; 3],
    pub vendors: Vec<VendorRecord>,
    pub models: Vec<ModelRecord>,
    pub records: Vec<Record>,
    /// Lists of preset ids, each ascending.
    pub lists: Vec<Box<[u32]>>,
    /// Former names of presets.
    pub renamed: Vec<(Str, u32)>,
}

impl Index {
    pub fn str(&self, id: Str) -> &str {
        self.strings.get(id.0 as usize)
    }

    pub fn read(pack: &[u8]) -> Result<Self, PackError> {
        let (magic, rest) = pack.split_at_checked(MAGIC.len()).ok_or(PackError::Foreign)?;
        if magic != MAGIC {
            return Err(PackError::Foreign);
        }
        let mut header = Reader(rest);
        let (len, size) = (header.int()?, header.int()?);
        let raw = decompress(header.bytes(len)?, size)?;
        let blocks_start = pack.len() - header.0.len();
        Self::decode(&mut Reader(&raw), blocks_start, pack.len())
    }

    fn decode(r: &mut Reader, blocks_start: usize, blocks_end: usize) -> Result<Self, PackError> {
        let mut strings = Strings::default();
        strings.text.reserve(r.0.len());
        let mut kinds = [const { 0..0 }; 3];
        for kind in &mut kinds {
            let start = strings.ends.len();
            let mut last = strings.text.len()..strings.text.len();
            for _ in 0..r.count()? {
                let shared = r.int()?;
                let previous = last.end;
                let prefix = last.start..last.start + shared;
                if prefix.end > previous || !strings.text.is_char_boundary(prefix.end) {
                    return Err(PackError::Corrupt);
                }
                strings.text.extend_from_within(prefix);
                strings.text.push_str(r.str()?);
                strings.finish();
                last = previous..strings.text.len();
            }
            *kind = start as u32..strings.ends.len() as u32;
        }
        let preset_count = strings.ends.len();
        for _ in 0..r.count()? {
            strings.text.push_str(r.str()?);
            strings.finish();
        }
        let string_count = strings.ends.len();
        let str = |r: &mut Reader| match r.int()? {
            i if i < string_count => Ok(Str(i as u32)),
            _ => Err(PackError::Corrupt),
        };
        let optional = |r: &mut Reader, limit: usize| match r.int()? {
            0 => Ok(None),
            i if i <= limit => Ok(Some(i as u32 - 1)),
            _ => Err(PackError::Corrupt),
        };
        let many = |r: &mut Reader| (0..r.count()?).map(|_| str(r)).collect::<Result<Box<[_]>, _>>();

        let mut vendors = Vec::new();
        let mut models = Vec::new();
        let mut block_start = blocks_start;
        for _ in 0..r.count()? {
            let (id, name, version, url, description) = (str(r)?, str(r)?, str(r)?, str(r)?, str(r)?);
            let block = block_start..block_start + r.int()?;
            block_start = block.end;
            let block_size = r.int()?;
            let first_model = models.len() as u32;
            for _ in 0..r.count()? {
                models.push(ModelRecord {
                    name: str(r)?,
                    model_id: str(r)?,
                    family: str(r)?,
                    variants: many(r)?,
                    materials: r.ascending(preset_count)?.into(),
                    assets: [
                        optional(r, usize::MAX)?,
                        optional(r, usize::MAX)?,
                        optional(r, usize::MAX)?,
                        optional(r, usize::MAX)?,
                    ],
                    fields: many(r)?.as_chunks::<2>().0.iter().map(|pair| (pair[0], pair[1])).collect(),
                });
            }
            let models = first_model..models.len() as u32;
            vendors.push(VendorRecord { id, name, version, url, description, models, block, block_size });
        }
        if block_start != blocks_end {
            return Err(PackError::Corrupt);
        }
        let lists = (0..r.count()?)
            .map(|_| r.ascending(preset_count).map(Vec::into_boxed_slice))
            .collect::<Result<Vec<_>, _>>()?;

        let mut slots = vec![0; vendors.len()];
        let mut records = Vec::with_capacity(preset_count);
        for (kind, range) in Kind::ALL.into_iter().zip(&kinds) {
            for id in range.clone() {
                let vendor = r.int()?;
                let slot = slots.get_mut(vendor).ok_or(PackError::Corrupt)?;
                let record = Record {
                    vendor: vendor as u16,
                    slot: *slot,
                    is_visible: r.u8()? != 0,
                    parent: optional(r, preset_count)?,
                    printers: optional(r, lists.len())?,
                    processes: optional(r, lists.len())?,
                    printers_condition: str(r)?,
                    processes_condition: str(r)?,
                    detail: match kind {
                        Kind::Printer => {
                            Detail::Printer { model: optional(r, models.len())?, variant: str(r)? }
                        }
                        Kind::Filament => Detail::Filament { material: str(r)?, brand: str(r)?, id: str(r)? },
                        Kind::Process => Detail::Process { layer_height: r.int()? as f64 / 1e4 },
                    },
                };
                if record.parent.is_some_and(|p| p == id || !range.contains(&p)) {
                    return Err(PackError::Corrupt);
                }
                *slot += 1;
                records.push(record);
            }
        }
        let renamed = (0..r.count()?)
            .map(|_| match (str(r)?, r.int()?) {
                (name, id) if id < preset_count => Ok((name, id as u32)),
                _ => Err(PackError::Corrupt),
            })
            .collect::<Result<_, _>>()?;
        strings.text.shrink_to_fit();
        strings.ends.shrink_to_fit();
        Ok(Self { strings, kinds, vendors, models, records, lists, renamed })
    }

    pub fn kind_of(&self, preset: u32) -> Kind {
        let position = self.kinds.iter().position(|range| range.contains(&preset));
        Kind::ALL[position.expect("ids come from the index")]
    }
}

/// A vendor's settings, decompressed. Values are parsed when they are needed: most never are.
#[derive(Debug)]
pub(crate) struct Block {
    raw: Vec<u8>,
    /// `None` for options that no longer exist.
    keys: Vec<Option<OptionId>>,
    settings: Vec<u32>,
    presets: Vec<u32>,
}

/// What the file of a preset states.
#[derive(Clone, Debug, Default)]
pub(crate) struct Stated {
    pub setting_id: String,
    pub description: String,
    pub includes: Vec<u32>,
    pub config: DynamicConfig,
}

impl Block {
    pub fn read(compressed: &[u8], size: usize) -> Result<Self, PackError> {
        fn skip(r: &mut Reader, size: usize) -> Result<Vec<u32>, PackError> {
            let count = r.count()?;
            let mut offsets = Vec::with_capacity(count);
            for _ in 0..count {
                let len = r.int()?;
                offsets.push((size - r.0.len()) as u32);
                r.bytes(len)?;
            }
            Ok(offsets)
        }
        let raw = decompress(compressed, size)?;
        let mut r = Reader(&raw);
        let keys = (0..r.count()?)
            .map(|_| {
                let key = r.str()?;
                let id = OptionId::from_key(key)
                    .or_else(|| legacy::migrate_key(key).and_then(|key| OptionId::from_key(&key)));
                if id.is_none() {
                    tracing::debug!(
                        key,
                        "the preset library uses an unknown option; pack the profiles again"
                    );
                }
                Ok(id)
            })
            .collect::<Result<_, _>>()?;
        let settings = skip(&mut r, raw.len())?;
        let presets = skip(&mut r, raw.len())?;
        Ok(Self { keys, settings, presets, raw })
    }

    fn setting(&self, index: u32) -> Result<Option<(OptionId, Value)>, PackError> {
        let start = *self.settings.get(index as usize).ok_or(PackError::Corrupt)? as usize;
        let mut r = Reader(&self.raw[start..]);
        let Some(id) = *self.keys.get(r.int()?).ok_or(PackError::Corrupt)? else { return Ok(None) };
        let value = match r.int()? {
            0 => text::parse_value(id.def(), r.str()?),
            1 => Some(id.default_value().select([])),
            n => Some(Value::Strs(
                (1..n).map(|_| r.str().map(Into::into)).collect::<Result<Vec<_>, _>>()?.into(),
            )),
        };
        Ok(value.map(|value| (id, value)))
    }

    /// The preset at a position among those of the vendor.
    pub fn stated(&self, slot: u32) -> Result<Stated, PackError> {
        let start = *self.presets.get(slot as usize).ok_or(PackError::Corrupt)? as usize;
        let mut r = Reader(&self.raw[start..]);
        Ok(Stated {
            setting_id: r.str()?.to_owned(),
            description: r.str()?.to_owned(),
            includes: (0..r.count()?).map(|_| r.int().map(|i| i as u32)).collect::<Result<_, _>>()?,
            config: r
                .ascending(self.settings.len())?
                .into_iter()
                .filter_map(|index| self.setting(index).transpose())
                .collect::<Result<_, _>>()?,
        })
    }

    #[cfg(test)]
    pub fn check(&self) {
        assert!(self.keys.iter().all(Option::is_some), "unknown options");
        for i in 0..self.settings.len() as u32 {
            let (id, value) = self.setting(i).unwrap().unwrap_or_else(|| panic!("setting {i} is unusable"));
            DynamicConfig::new().set_value(id, value).unwrap();
        }
    }
}

pub(crate) fn decompress(data: &[u8], size: usize) -> Result<Vec<u8>, PackError> {
    /// Far above anything we write.
    const LIMIT: usize = 1 << 28;
    if size > LIMIT {
        return Err(PackError::Corrupt);
    }
    let mut raw = vec![0; size];
    let result = brotli_decompressor::brotli_decode(data, &mut raw);
    if result.decoded_size != size
        || !matches!(result.result, brotli_decompressor::BrotliResult::ResultSuccess)
    {
        return Err(PackError::Corrupt);
    }
    Ok(raw)
}
