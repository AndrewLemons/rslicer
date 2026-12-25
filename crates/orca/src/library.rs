//! The presets that vendors provide.

use std::borrow::Cow;
use std::sync::OnceLock;

use rslicer_config::{DynamicConfig, OptionId};

use crate::assets::AssetId;
use crate::inherit;
use crate::kind::Kind;
use crate::names;
use crate::pack::{Block, Detail, Index, ModelRecord, PackError, Record, Stated, VendorRecord};

/// Marks a preset of a [`Library`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SystemId(pub(crate) u32);

/// Marks a vendor of a [`Library`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct VendorId(pub(crate) u16);

/// The presets of all vendors.
///
/// Opening it reads an index that answers what there is and what fits together. The settings of a vendor's presets are
/// read when the first of them is used, and nothing else is kept: resolving a preset is fast enough to do on demand.
#[derive(Debug)]
pub struct Library {
    pack: Cow<'static, [u8]>,
    index: Index,
    blocks: Box<[OnceLock<Result<Block, PackError>>]>,
}

impl Library {
    /// The library that comes with the program.
    pub fn embedded() -> &'static Self {
        static LIBRARY: OnceLock<Library> = OnceLock::new();
        LIBRARY.get_or_init(|| {
            let pack = include_bytes!("../data/profiles.pack");
            Self::open(&pack[..]).expect("the embedded library matches the program")
        })
    }

    pub fn open(pack: impl Into<Cow<'static, [u8]>>) -> Result<Self, PackError> {
        let pack = pack.into();
        let index = Index::read(&pack)?;
        let blocks = index.vendors.iter().map(|_| OnceLock::new()).collect();
        Ok(Self { pack, index, blocks })
    }

    pub fn vendors(&self) -> impl ExactSizeIterator<Item = Vendor<'_>> {
        (0..self.index.vendors.len() as u16).map(|id| self.vendor(VendorId(id)))
    }

    /// # Panics
    /// If the id belongs to another library.
    pub fn vendor(&self, id: VendorId) -> Vendor<'_> {
        Vendor { library: self, key: id, record: &self.index.vendors[id.0 as usize] }
    }

    /// Looks a vendor up by the name of its profile, such as `BBL`.
    pub fn find_vendor(&self, id: &str) -> Option<Vendor<'_>> {
        self.vendors().find(|vendor| vendor.id() == id)
    }

    /// The presets of one kind that users can choose, sorted by name.
    pub fn presets(&self, kind: Kind) -> impl Iterator<Item = SystemPreset<'_>> {
        self.all(kind).filter(|preset| preset.record.is_visible)
    }

    /// As [`presets`](Self::presets), with those that only serve as parents.
    pub fn all(&self, kind: Kind) -> impl ExactSizeIterator<Item = SystemPreset<'_>> {
        self.index.kinds[kind as usize].clone().map(|id| self.preset(SystemId(id)))
    }

    /// # Panics
    /// If the id belongs to another library.
    pub fn preset(&self, id: SystemId) -> SystemPreset<'_> {
        SystemPreset { library: self, id, record: &self.index.records[id.0 as usize] }
    }

    /// The preset with exactly this name that users can choose.
    pub fn get(&self, kind: Kind, name: &str) -> Option<SystemPreset<'_>> {
        self.named(kind, name).filter(|preset| preset.record.is_visible)
    }

    /// The preset of this name, preferably one that users can choose.
    fn named(&self, kind: Kind, name: &str) -> Option<SystemPreset<'_>> {
        let range = self.index.kinds[kind as usize].clone();
        let (mut low, mut high) = (range.start, range.end);
        while low < high {
            let middle = low + (high - low) / 2;
            if self.preset(SystemId(middle)).name() < name {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        (low < range.end).then(|| self.preset(SystemId(low))).filter(|preset| preset.name() == name)
    }

    /// Looks a preset up by its current name or one it had before.
    ///
    /// Orca: Preset.cpp::PresetCollection::find_preset with real_name
    pub fn find(&self, kind: Kind, name: &str) -> Option<SystemPreset<'_>> {
        self.get(kind, name).or_else(|| {
            let range = &self.index.kinds[kind as usize];
            let renamed = self.index.renamed.iter();
            let stated = renamed.filter(|(old, id)| range.contains(id) && self.index.str(*old) == name);
            stated.map(|(_, id)| self.preset(SystemId(*id))).next().or_else(|| {
                self.presets(kind).find(|p| names::was_named(p.name(), name) && !p.states_old_names())
            })
        })
    }

    /// As [`find`](Self::find), but a generic filament that is not known is replaced by the one of the filament
    /// library for its material.
    ///
    /// Orca: Preset.cpp::PresetCollection::find_preset2
    pub fn find_or_generic(&self, kind: Kind, name: &str) -> Option<SystemPreset<'_>> {
        self.find(kind, name).or_else(|| {
            let guess = names::material_guess(name).filter(|_| kind == Kind::Filament)?;
            self.get(kind, &guess)
        })
    }

    fn block(&self, vendor: u16) -> Result<&Block, PackError> {
        let block = self.blocks[vendor as usize].get_or_init(|| {
            let record = &self.index.vendors[vendor as usize];
            Block::read(&self.pack[record.block.clone()], record.block_size)
        });
        block.as_ref().map_err(|error| *error)
    }
}

/// A vendor and its printers.
#[derive(Clone, Copy, Debug)]
pub struct Vendor<'a> {
    library: &'a Library,
    pub key: VendorId,
    record: &'a VendorRecord,
}

/// A printer model, which comes with different nozzles.
#[derive(Clone, Copy, Debug)]
pub struct Model<'a> {
    library: &'a Library,
    index: u32,
    record: &'a ModelRecord,
}

/// A preset of a vendor.
#[derive(Clone, Copy, Debug)]
pub struct SystemPreset<'a> {
    library: &'a Library,
    pub id: SystemId,
    record: &'a Record,
}

impl<'a> Vendor<'a> {
    /// The name of the profile, such as `BBL`.
    pub fn id(self) -> &'a str {
        self.library.index.str(self.record.id)
    }

    /// The name to show.
    pub fn name(self) -> &'a str {
        self.library.index.str(self.record.name)
    }

    pub fn version(self) -> &'a str {
        self.library.index.str(self.record.version)
    }

    pub fn url(self) -> &'a str {
        self.library.index.str(self.record.url)
    }

    pub fn description(self) -> &'a str {
        self.library.index.str(self.record.description)
    }

    pub fn models(self) -> impl ExactSizeIterator<Item = Model<'a>> {
        self.record.models.clone().map(move |index| Model {
            library: self.library,
            index,
            record: &self.library.index.models[index as usize],
        })
    }
}

impl<'a> Model<'a> {
    pub fn name(self) -> &'a str {
        self.library.index.str(self.record.name)
    }

    /// The name that printers report over the network.
    pub fn model_id(self) -> &'a str {
        self.library.index.str(self.record.model_id)
    }

    pub fn family(self) -> &'a str {
        self.library.index.str(self.record.family)
    }

    /// The nozzles it comes with: diameters, some with a suffix such as `0.4HF`.
    pub fn variants(self) -> impl ExactSizeIterator<Item = &'a str> {
        self.record.variants.iter().map(|s| self.library.index.str(*s))
    }

    /// The printer presets for this model.
    pub fn printers(self) -> impl Iterator<Item = SystemPreset<'a>> {
        self.library.presets(Kind::Printer).filter(move |p| p.model().is_some_and(|m| m.index == self.index))
    }

    /// The filaments to offer when the printer is set up.
    pub fn default_materials(self) -> impl ExactSizeIterator<Item = SystemPreset<'a>> {
        self.record.materials.iter().map(|id| self.library.preset(SystemId(*id)))
    }

    /// A picture of the printer.
    pub fn cover(self) -> Option<AssetId> {
        self.record.assets[0].map(AssetId)
    }

    pub fn bed_model(self) -> Option<AssetId> {
        self.record.assets[1].map(AssetId)
    }

    pub fn bed_texture(self) -> Option<AssetId> {
        self.record.assets[2].map(AssetId)
    }

    pub fn hotend_model(self) -> Option<AssetId> {
        self.record.assets[3].map(AssetId)
    }

    /// Anything else the profile says, for instance `default_bed_type`, `not_support_bed_type`, or where the texture
    /// goes on the bed.
    pub fn field(self, key: &str) -> Option<&'a str> {
        let index = &self.library.index;
        let mut fields = self.record.fields.iter();
        fields.find(|(k, _)| index.str(*k) == key).map(|(_, value)| index.str(*value))
    }

    pub fn fields(self) -> impl Iterator<Item = (&'a str, &'a str)> {
        let index = &self.library.index;
        self.record.fields.iter().map(|(key, value)| (index.str(*key), index.str(*value)))
    }
}

impl<'a> SystemPreset<'a> {
    pub fn name(self) -> &'a str {
        self.library.index.str(crate::pack::Str(self.id.0))
    }

    pub fn kind(self) -> Kind {
        self.library.index.kind_of(self.id.0)
    }

    pub fn vendor(self) -> Vendor<'a> {
        self.library.vendor(VendorId(self.record.vendor))
    }

    /// The name without what it is for.
    pub fn alias(self) -> &'a str {
        names::alias(self.name())
    }

    /// Whether users can choose the preset. Others only serve as parents.
    pub fn is_visible(self) -> bool {
        self.record.is_visible
    }

    pub fn parent(self) -> Option<SystemPreset<'a>> {
        self.record.parent.map(|id| self.library.preset(SystemId(id)))
    }

    fn renames(self) -> impl Iterator<Item = &'a str> {
        let index = &self.library.index;
        index.renamed.iter().filter(move |(_, id)| *id == self.id.0).map(|(old, _)| index.str(*old))
    }

    fn states_old_names(self) -> bool {
        self.renames().next().is_some()
    }

    pub(crate) fn stated_old_names(self) -> Vec<String> {
        self.renames().map(str::to_owned).collect()
    }

    /// The names the preset had before.
    pub fn old_names(self) -> Vec<String> {
        let mut names = self.stated_old_names();
        if names.is_empty() {
            names.extend(names::implicit_old_name(self.name()));
        }
        names
    }

    /// For printers: the model it is for.
    pub fn model(self) -> Option<Model<'a>> {
        let Detail::Printer { model: Some(index), .. } = self.record.detail else { return None };
        Some(Model { library: self.library, index, record: &self.library.index.models[index as usize] })
    }

    /// For printers: the nozzle, one of [`Model::variants`].
    pub fn variant(self) -> &'a str {
        match self.record.detail {
            Detail::Printer { variant, .. } => self.library.index.str(variant),
            _ => "",
        }
    }

    /// For filaments: what they are made of, such as `PLA`.
    pub fn material(self) -> &'a str {
        match self.record.detail {
            Detail::Filament { material, .. } => self.library.index.str(material),
            _ => "",
        }
    }

    /// For filaments: who makes them.
    pub fn brand(self) -> &'a str {
        match self.record.detail {
            Detail::Filament { brand, .. } => self.library.index.str(brand),
            _ => "",
        }
    }

    /// For filaments: the id by which printers know them. All presets for one material share it.
    pub fn filament_id(self) -> &'a str {
        match self.record.detail {
            Detail::Filament { id, .. } => self.library.index.str(id),
            _ => "",
        }
    }

    /// For processes, in millimetres.
    pub fn layer_height(self) -> Option<f64> {
        match self.record.detail {
            Detail::Process { layer_height } => Some(layer_height),
            _ => None,
        }
    }

    /// The printers this preset is made for. `None` if it does not name any.
    pub(crate) fn printers(self) -> Option<&'a [u32]> {
        self.record.printers.map(|list| &*self.library.index.lists[list as usize])
    }

    /// The processes this filament is made for. `None` if it does not name any.
    pub(crate) fn processes(self) -> Option<&'a [u32]> {
        self.record.processes.map(|list| &*self.library.index.lists[list as usize])
    }

    pub(crate) fn printers_condition(self) -> &'a str {
        self.library.index.str(self.record.printers_condition)
    }

    pub(crate) fn processes_condition(self) -> &'a str {
        self.library.index.str(self.record.processes_condition)
    }

    fn stated(self) -> Result<Stated, PackError> {
        self.library.block(self.record.vendor)?.stated(self.record.slot)
    }

    /// Identifies the preset to printers and online services.
    pub fn setting_id(self) -> Result<String, PackError> {
        let id = self.stated()?.setting_id;
        Ok(if id.is_empty() && self.record.is_visible {
            names::generate_setting_id(self.vendor().id(), self.kind(), self.name())
        } else {
            id
        })
    }

    pub fn description(self) -> Result<String, PackError> {
        self.stated().map(|stated| stated.description)
    }

    /// The presets whose settings this one takes over on top of its parent's.
    pub fn includes(self) -> Result<impl Iterator<Item = SystemPreset<'a>>, PackError> {
        let limit = self.library.index.records.len() as u32;
        let ids = self.stated()?.includes;
        if ids.iter().any(|id| *id >= limit) {
            return Err(PackError::Corrupt);
        }
        Ok(ids.into_iter().map(|id| self.library.preset(SystemId(id))))
    }

    /// The settings that the preset itself states.
    pub fn own(self) -> Result<DynamicConfig, PackError> {
        self.stated().map(|stated| stated.config)
    }

    /// All settings, with those of the parents.
    pub fn resolve(self) -> Result<DynamicConfig, PackError> {
        let mut config = self.derive(0)?;
        inherit::complete(self.kind(), &mut config, self.record.is_visible);
        Ok(config)
    }

    /// `depth` guards against loops in damaged files.
    fn derive(self, depth: usize) -> Result<DynamicConfig, PackError> {
        if depth > 64 {
            return Err(PackError::Corrupt);
        }
        let kind = self.kind();
        let stated = self.stated()?;
        let includes = stated.includes.iter().map(|id| {
            let id = SystemId(*id);
            if id.0 as usize >= self.library.index.records.len() {
                return Err(PackError::Corrupt);
            }
            Ok(inherit::stated(kind, &self.library.preset(id).derive(depth + 1)?))
        });
        let includes = includes.collect::<Result<Vec<_>, _>>()?;
        let parent;
        let parent = match self.parent() {
            Some(preset) => {
                let mut config = preset.derive(depth + 1)?;
                inherit::complete(kind, &mut config, preset.is_visible());
                parent = config;
                &parent
            }
            None => kind.defaults(),
        };
        Ok(inherit::derive(kind, parent, &includes, &stated.config))
    }

    /// The preset that a value comes from: this one, one of its parents, or one that they include. `None` for
    /// defaults.
    pub fn origin(self, id: OptionId) -> Result<Option<SystemPreset<'a>>, PackError> {
        let mut next = Some(self);
        while let Some(preset) = next {
            use rslicer_config::Lookup;
            let states = |config: &DynamicConfig| {
                config.value(id).is_some_and(|value| !value.is_nil() || !inherit::inherits_nil(id))
            };
            if states(&preset.own()?) {
                return Ok(Some(preset));
            }
            // The last include wins.
            for include in preset.includes()?.collect::<Vec<_>>().into_iter().rev() {
                if let Some(origin) = include.origin(id)? {
                    return Ok(Some(origin));
                }
            }
            next = preset.parent();
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fails after an option was renamed: then `cargo xtask pack-profiles` is due.
    #[test]
    fn embedded_settings_are_current() {
        let library = Library::embedded();
        for vendor in library.vendors() {
            library.block(vendor.key.0).unwrap().check();
        }
    }
}
