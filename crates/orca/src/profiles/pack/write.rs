//! Turns a tree of vendor profiles into the preset library and its assets.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use rslicer_config::{DynamicConfig, Lookup, OptionId, Value, keys, text};

use super::MAGIC;
use super::source::{self, SourceError, Vendor};
use super::wire::Writer;
use crate::inherit;
use crate::kind::Kind;
use crate::names::material_guess;
use crate::profiles::assets;
use crate::profiles::names::{generate_setting_id, implicit_old_name};

/// The vendor whose filaments all others can build on.
///
/// Orca: PresetBundle.hpp::ORCA_FILAMENT_LIBRARY
const FILAMENT_LIBRARY: &str = "OrcaFilamentLibrary";

#[derive(Debug)]
pub struct Packed {
    pub presets: Vec<u8>,
    pub assets: Vec<u8>,
    /// Mistakes in the profiles.
    pub warnings: Vec<String>,
}

/// Packs a directory of vendor profiles.
pub fn pack(root: &Path) -> Result<Packed, SourceError> {
    let mut warnings = Vec::new();
    let vendors = source::read(root, &mut warnings)?;
    let (assets, asset_ids) = pack_assets(root, &vendors, &mut warnings)?;
    let presets = pack_presets(&vendors, &asset_ids, &mut warnings);
    Ok(Packed { presets, assets, warnings })
}

struct Entry<'a> {
    kind: Kind,
    vendor: usize,
    file: &'a source::Preset,
    is_visible: bool,
}

impl<'a> Entry<'a> {
    fn name(&self) -> &'a str {
        &self.file.file.meta.name
    }

    fn inherits(&self) -> Option<String> {
        self.file
            .file
            .config
            .get(keys::BOOKKEEPING_INHERITS)
            .map(|name| name.to_string())
            .filter(|name| !name.is_empty())
    }
}

/// Finds presets by name, as the finished library does.
struct Directory<'a> {
    local: HashMap<(Kind, usize, &'a str), usize>,
    visible: HashMap<(Kind, &'a str), usize>,
    renamed: HashMap<(Kind, String), usize>,
    library: Option<usize>,
}

impl<'a> Directory<'a> {
    fn new(vendors: &[Vendor], entries: &[Entry<'a>]) -> Self {
        let mut this = Self {
            local: HashMap::new(),
            visible: HashMap::new(),
            renamed: HashMap::new(),
            library: vendors.iter().position(|v| v.id == FILAMENT_LIBRARY),
        };
        for (i, entry) in entries.iter().enumerate() {
            this.local.entry((entry.kind, entry.vendor, entry.name())).or_insert(i);
            if entry.is_visible {
                this.visible.entry((entry.kind, entry.name())).or_insert(i);
                let old = &entry.file.file.meta.renamed_from;
                let implicit = implicit_old_name(entry.name()).filter(|_| old.is_empty());
                for old in old.iter().cloned().chain(implicit) {
                    this.renamed.entry((entry.kind, old)).or_insert(i);
                }
            }
        }
        this
    }

    fn parent(&self, kind: Kind, vendor: usize, name: &str) -> Option<usize> {
        let library = || self.library.and_then(|library| self.local.get(&(kind, library, name)));
        self.local.get(&(kind, vendor, name)).or_else(library).copied()
    }

    fn find(&self, kind: Kind, name: &str) -> Option<usize> {
        let exact = |name: &str| self.visible.get(&(kind, name)).copied();
        exact(name)
            .or_else(|| self.renamed.get(&(kind, name.to_owned())).copied())
            .or_else(|| material_guess(name).filter(|_| kind == Kind::Filament).and_then(|n| exact(&n)))
    }
}

/// Assigns numbers in order of first use.
struct Interner<T> {
    ids: HashMap<T, usize>,
    items: Vec<T>,
}

impl<T: Clone + Eq + std::hash::Hash> Interner<T> {
    fn new() -> Self {
        Self { ids: HashMap::new(), items: Vec::new() }
    }

    fn get(&mut self, item: T) -> usize {
        *self.ids.entry(item).or_insert_with_key(|item| {
            self.items.push(item.clone());
            self.items.len() - 1
        })
    }
}

fn pack_presets(
    vendors: &[Vendor],
    assets: &HashMap<(usize, usize), [Option<usize>; 4]>,
    warnings: &mut Vec<String>,
) -> Vec<u8> {
    let mut entries: Vec<Entry> = Vec::new();
    for (vendor, source) in vendors.iter().enumerate() {
        entries.extend(source.presets.iter().map(|file| Entry {
            kind: file.kind,
            vendor,
            file,
            is_visible: file.file.meta.instantiation == Some(true),
        }));
    }
    // Visible presets come first among those of the same name, so that a search finds them.
    entries.sort_by_key(|e| (e.kind, e.name(), !e.is_visible, e.vendor));
    loop {
        let directory = Directory::new(vendors, &entries);
        let is_orphan = |e: &Entry| {
            e.inherits().is_some_and(|parent| directory.parent(e.kind, e.vendor, &parent).is_none())
        };
        let orphans: Vec<bool> = entries.iter().map(is_orphan).collect();
        drop(directory);
        if !orphans.contains(&true) {
            break;
        }
        let mut orphans = orphans.into_iter();
        entries.retain(|e| {
            let is_orphan = orphans.next() == Some(true);
            if is_orphan {
                let parent = e.inherits().unwrap_or_default();
                warnings.push(format!("{}: {}: no parent {parent}", vendors[e.vendor].id, e.name()));
            }
            !is_orphan
        });
    }
    let directory = Directory::new(vendors, &entries);
    let parents: Vec<Option<usize>> = entries
        .iter()
        .map(|e| e.inherits().and_then(|parent| directory.parent(e.kind, e.vendor, &parent)))
        .collect();
    let resolved = resolve_all(vendors, &entries, &parents, &directory, warnings);

    // Strings start with the names of the presets; id 0 of the rest is the empty string.
    let mut strings = Interner::new();
    strings.get(String::new());
    let mut lists = Interner::<Vec<usize>>::new();
    let base = entries.len();

    let mut head = Writer::default();
    let mut previous = "";
    for kind in Kind::ALL {
        let names: Vec<_> = entries.iter().filter(|e| e.kind == kind).map(Entry::name).collect();
        head.int(names.len());
        for (i, name) in names.into_iter().enumerate() {
            let shared = if i == 0 { 0 } else { common_prefix(previous, name) };
            head.int(shared);
            head.str(&name[shared..]);
            previous = name;
        }
    }

    // Everything that refers to strings is written first, to know them all.
    let mut body = Writer::default();
    let mut blocks = Vec::new();
    body.int(vendors.len());
    let mut model_ids = HashMap::new();
    for (v, vendor) in vendors.iter().enumerate() {
        for text in [&vendor.id, &vendor.name, &vendor.version, &vendor.url, &vendor.description] {
            body.int(base + strings.get(text.clone()));
        }
        let block = vendor_block(v, &vendor.id, &entries, &directory);
        let compressed = compress(&block);
        body.int(compressed.len());
        body.int(block.len());
        blocks.push(compressed);

        body.int(vendor.models.len());
        for (m, model) in vendor.models.iter().enumerate() {
            model_ids.insert((v, model.name.as_str()), model_ids.len());
            let mut fields = model.fields.clone();
            let mut take = |key: &str| fields.remove(key).unwrap_or_default();
            // The type is always the same, and Orca goes by the name in the manifest.
            let (_, _, _) = (take("type"), take("name"), take("machine_tech"));
            let (model_id, family) = (take("model_id"), take("family"));
            for text in [model.name.clone(), model_id, family] {
                body.int(base + strings.get(text));
            }
            let variants = text::split_strings(&take("nozzle_diameter")).unwrap_or_default();
            body.int(variants.len());
            for variant in variants {
                body.int(base + strings.get(variant));
            }
            let mut materials = Vec::new();
            for name in text::split_strings(&take("default_materials")).unwrap_or_default() {
                match directory.find(Kind::Filament, &name) {
                    Some(id) => materials.push(id),
                    None if name.is_empty() => {}
                    None => {
                        warnings.push(format!("{}: {}: no default material {name}", vendor.id, model.name))
                    }
                }
            }
            materials.sort_unstable();
            materials.dedup();
            body.ascending(materials.into_iter());
            for asset in assets[&(v, m)] {
                body.int(asset.map_or(0, |id| id + 1));
            }
            for key in ["bed_model", "bed_texture", "hotend_model"] {
                take(key);
            }
            fields.retain(|_, value| !value.is_empty());
            body.int(fields.len() * 2);
            for (key, value) in fields {
                body.int(base + strings.get(key));
                body.int(base + strings.get(value));
            }
        }
    }

    let mut records = Writer::default();
    for (i, entry) in entries.iter().enumerate() {
        let config = &resolved[i];
        let text = |id: OptionId| match config.value(id) {
            Some(Value::Strs(items)) => items.first().map(|s| s.to_string()).unwrap_or_default(),
            _ => config.orca_text(id).unwrap_or_default(),
        };
        records.int(entry.vendor);
        records.int(entry.is_visible.into());
        records.int(parents[i].map_or(0, |id| id + 1));
        for (key, kind) in [
            (keys::BOOKKEEPING_COMPATIBLE_PRINTERS, Kind::Printer),
            (keys::BOOKKEEPING_COMPATIBLE_PROCESSES, Kind::Process),
        ] {
            let names = config.get(key).unwrap_or_default();
            // What bases say about compatibility only counts where it is inherited.
            if names.is_empty() || !entry.is_visible {
                records.int(0);
                continue;
            }
            let mut ids = Vec::new();
            for name in &names {
                match directory.find(kind, name) {
                    Some(id) => ids.push(id),
                    None => {
                        let vendor = &vendors[entry.vendor].id;
                        warnings.push(format!("{vendor}: {}: compatible with unknown {name}", entry.name()));
                    }
                }
            }
            ids.sort_unstable();
            ids.dedup();
            records.int(lists.get(ids) + 1);
        }
        for key in [
            keys::BOOKKEEPING_COMPATIBLE_PRINTERS_CONDITION,
            keys::BOOKKEEPING_COMPATIBLE_PROCESSES_CONDITION,
        ] {
            records.int(base + strings.get(config.get(key).unwrap_or_default().to_string()));
        }
        match entry.kind {
            Kind::Printer => {
                let model = text(keys::BOOKKEEPING_PRINTER_MODEL.id);
                let id = model_ids.get(&(entry.vendor, model.as_str()));
                if id.is_none() && entry.is_visible {
                    let vendor = &vendors[entry.vendor].id;
                    warnings.push(format!("{vendor}: {}: unknown printer model {model}", entry.name()));
                }
                records.int(id.map_or(0, |id| id + 1));
                records.int(base + strings.get(text(keys::BOOKKEEPING_PRINTER_NOZZLE.id)));
            }
            Kind::Filament => {
                let mut ancestor = Some(i);
                let mut filament_id = None;
                while let (Some(a), None) = (ancestor, &filament_id) {
                    filament_id = entries[a].file.file.meta.filament_id.clone().filter(|id| !id.is_empty());
                    ancestor = parents[a];
                }
                records.int(base + strings.get(text(keys::MATERIAL_TYPE.id)));
                records.int(base + strings.get(text(keys::MATERIAL_VENDOR.id)));
                records.int(base + strings.get(filament_id.unwrap_or_default()));
            }
            Kind::Process => {
                let height = config.get_or_default(keys::LAYER_HEIGHT);
                records.int((height * 1e4).round() as usize);
            }
        }
    }

    let mut renamed = Vec::new();
    for (i, entry) in entries.iter().enumerate().filter(|(_, e)| e.is_visible) {
        renamed.extend(entry.file.file.meta.renamed_from.iter().map(|old| (strings.get(old.clone()), i)));
    }

    head.int(strings.items.len());
    strings.items.iter().for_each(|text| head.str(text));
    head.0.extend(body.0);
    head.int(lists.items.len());
    for list in &lists.items {
        head.ascending(list.iter().copied());
    }
    head.0.extend(records.0);
    head.int(renamed.len());
    for (name, id) in renamed {
        head.int(base + name);
        head.int(id);
    }

    let index = compress(&head.0);
    let mut pack = Writer(MAGIC.to_vec());
    pack.int(index.len());
    pack.int(head.0.len());
    pack.0.extend(index);
    blocks.iter().for_each(|block| pack.0.extend(block));
    pack.0
}

fn common_prefix(a: &str, b: &str) -> usize {
    let pairs = a.char_indices().zip(b.chars());
    pairs.take_while(|((_, x), y)| x == y).last().map_or(0, |((i, c), _)| i + c.len_utf8())
}

/// The full config of every preset.
fn resolve_all(
    vendors: &[Vendor],
    entries: &[Entry],
    parents: &[Option<usize>],
    directory: &Directory,
    warnings: &mut Vec<String>,
) -> Vec<DynamicConfig> {
    fn resolve(
        i: usize,
        entries: &[Entry],
        parents: &[Option<usize>],
        includes: &impl Fn(usize) -> Vec<usize>,
        done: &mut Vec<Option<(DynamicConfig, DynamicConfig)>>,
    ) {
        if done[i].is_some() {
            return;
        }
        let kind = entries[i].kind;
        let includes_of = includes(i);
        for other in parents[i].iter().chain(&includes_of) {
            resolve(*other, entries, parents, includes, done);
        }
        let get = |i: usize| done[i].as_ref().expect("resolved above");
        let parent = parents[i].map_or(kind.defaults(), |p| &get(p).0);
        let layers: Vec<_> = includes_of.iter().map(|i| get(*i).1.clone()).collect();
        let mut config = inherit::derive(kind, parent, &layers, &entries[i].file.file.config);
        let stated =
            if entries[i].is_visible { DynamicConfig::new() } else { inherit::stated(kind, &config) };
        inherit::complete(kind, &mut config, entries[i].is_visible);
        done[i] = Some((config, stated));
    }

    for (i, entry) in entries.iter().enumerate() {
        let mut seen = i;
        for depth in 0.. {
            let Some(parent) = parents[seen] else { break };
            assert!(depth < 64, "{}: {} inherits from itself", vendors[entry.vendor].id, entry.name());
            seen = parent;
        }
        for name in &entry.file.file.meta.include {
            if directory.parent(entry.kind, entry.vendor, name).is_none() {
                warnings.push(format!("{}: {}: no include {name}", vendors[entry.vendor].id, entry.name()));
            }
        }
    }
    let includes = |i: usize| included(&entries[i], directory);
    let mut done = Vec::new();
    done.resize_with(entries.len(), || None);
    for i in 0..entries.len() {
        resolve(i, entries, parents, &includes, &mut done);
    }
    done.into_iter().map(|config| config.expect("resolved above").0).collect()
}

fn included(entry: &Entry, directory: &Directory) -> Vec<usize> {
    let names = entry.file.file.meta.include.iter();
    names.filter_map(|name| directory.parent(entry.kind, entry.vendor, name)).collect()
}

/// The settings of a vendor's presets.
fn vendor_block(vendor: usize, vendor_id: &str, entries: &[Entry], directory: &Directory) -> Vec<u8> {
    let own: Vec<_> = entries.iter().filter(|e| e.vendor == vendor).collect();
    let stated = |entry: &Entry| {
        let kind = entry.kind;
        let config = &entry.file.file.config;
        let stated =
            config.iter().filter(move |(id, _)| kind.has(*id) && *id != keys::BOOKKEEPING_INHERITS.id);
        stated.map(|(id, value)| (id, encode_value(id, value))).collect::<Vec<_>>()
    };
    // Sorted, so that similar values lie together.
    let mut settings = BTreeMap::new();
    for entry in &own {
        settings.extend(stated(entry).into_iter().map(|setting| (setting, 0)));
    }
    settings.values_mut().enumerate().for_each(|(i, index)| *index = i);
    let mut key_ids = BTreeMap::new();
    for (id, _) in settings.keys() {
        key_ids.insert(*id, 0);
    }
    key_ids.values_mut().enumerate().for_each(|(i, index)| *index = i);

    let mut out = Writer::default();
    out.int(key_ids.len());
    key_ids
        .keys()
        .for_each(|id| out.str(id.orca_name().expect("the presets of vendors only have settings of Orca")));
    out.int(settings.len());
    for (id, value) in settings.keys() {
        let mut record = Writer::default();
        record.int(key_ids[id]);
        record.0.extend(value);
        out.sized(record);
    }
    out.int(own.len());
    for entry in own {
        let meta = &entry.file.file.meta;
        let mut record = Writer::default();
        // Most ids follow from the name, and random digits do not compress.
        let generated = generate_setting_id(vendor_id, entry.kind, entry.name());
        record.str(meta.setting_id.as_deref().filter(|id| *id != generated).unwrap_or_default());
        record.str(meta.description.as_deref().unwrap_or_default());
        let includes = included(entry, directory);
        record.int(includes.len());
        includes.into_iter().for_each(|id| record.int(id));
        let mut indices: Vec<_> = stated(entry).iter().map(|setting| settings[setting]).collect();
        indices.sort_unstable();
        record.ascending(indices.into_iter());
        out.sized(record);
    }
    out.0
}

/// See `Block::setting`.
fn encode_value(id: OptionId, value: &Value) -> Vec<u8> {
    let mut out = Writer::default();
    match value {
        Value::Strs(_) => {
            let items = text::orca_items(id.def(), value).unwrap_or_default();
            out.int(items.len() + 1);
            items.iter().for_each(|item| out.str(item));
        }
        value if value.list_len() == Some(0) => out.int(1),
        value => {
            out.int(0);
            out.str(&text::format_orca(id.def(), value));
        }
    }
    out.0
}

pub(crate) fn compress(data: &[u8]) -> Vec<u8> {
    let params = brotli::enc::BrotliEncoderParams {
        quality: 11,
        lgwin: 24,
        size_hint: data.len(),
        ..Default::default()
    };
    let mut out = Vec::new();
    brotli::BrotliCompress(&mut &*data, &mut out, &params).expect("writing to memory");
    out
}

/// Collects the pictures and meshes that models refer to. Returns, for each vendor's models, their ids.
fn pack_assets(
    root: &Path,
    vendors: &[Vendor],
    warnings: &mut Vec<String>,
) -> Result<(Vec<u8>, HashMap<(usize, usize), [Option<usize>; 4]>), SourceError> {
    let mut files = Interner::<assets::Source>::new();
    let mut ids = HashMap::new();
    for (v, vendor) in vendors.iter().enumerate() {
        for (m, model) in vendor.models.iter().enumerate() {
            let field = |key: &str| {
                let name = model.fields.get(key).filter(|name| !name.is_empty())?;
                Some(root.join(&vendor.id).join(name))
            };
            let paths =
                [model.cover.clone(), field("bed_model"), field("bed_texture"), field("hotend_model")];
            let mut own = [None; 4];
            for (path, id) in paths.into_iter().zip(&mut own) {
                let Some(path) = path else { continue };
                let Some(format) = assets::Format::of(&path).filter(|_| path.is_file()) else {
                    warnings.push(format!("{}: {}: no file {}", vendor.id, model.name, path.display()));
                    continue;
                };
                let mut data =
                    std::fs::read(&path).map_err(|source| SourceError::Io { path: path.clone(), source })?;
                if format == assets::Format::Png {
                    data = shrink_png(&data).unwrap_or(data);
                }
                *id = Some(files.get(assets::Source { format, data }));
            }
            ids.insert((v, m), own);
        }
    }
    Ok((assets::pack(files.items), ids))
}

/// Reduces a picture to 256 colours, which halves it without a visible difference. `None` if that is of no use.
fn shrink_png(data: &[u8]) -> Option<Vec<u8>> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(data));
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut pixels).ok()?;
    pixels.truncate(info.buffer_size());
    if reader.info().color_type == png::ColorType::Indexed {
        return None;
    }
    if info.color_type == png::ColorType::GrayscaleAlpha {
        pixels = pixels.as_chunks::<2>().0.iter().flat_map(|p| [p[0], p[0], p[0], p[1]]).collect();
    }
    // The colour of invisible pixels only costs space.
    pixels.as_chunks_mut::<4>().0.iter_mut().filter(|p| p[3] == 0).for_each(|p| p.fill(0));

    /// From 1, the best, to 30.
    const SAMPLING: i32 = 1;
    let colors = color_quant::NeuQuant::new(SAMPLING, 256, &pixels);
    let mut palette = colors.color_map_rgba();
    let mut indices: Vec<u8> = pixels.as_chunks::<4>().0.iter().map(|p| colors.index_of(p) as u8).collect();
    // Clear must stay clear.
    if let Some(clear) = pixels.as_chunks::<4>().0.iter().position(|p| p[3] == 0) {
        let clear = indices[clear];
        palette[clear as usize * 4..][..4].fill(0);
        for (index, _) in indices.iter_mut().zip(pixels.as_chunks::<4>().0.iter()).filter(|(_, p)| p[3] == 0)
        {
            *index = clear;
        }
    }

    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, info.width, info.height);
    encoder.set_color(png::ColorType::Indexed);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .set_palette(palette.as_chunks::<4>().0.iter().flat_map(|c| [c[0], c[1], c[2]]).collect::<Vec<_>>());
    encoder.set_trns(palette.as_chunks::<4>().0.iter().map(|c| c[3]).collect::<Vec<_>>());
    encoder.set_compression(png::Compression::High);
    encoder.set_filter(png::Filter::NoFilter);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&indices).ok()?;
    writer.finish().ok()?;
    (out.len() * 5 < data.len() * 4).then_some(out)
}
