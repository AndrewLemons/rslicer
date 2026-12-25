use std::sync::Arc;

use rslicer_config::{CustomGcode, DynamicConfig, PrintConfig, TemplateCache};
use rslicer_gcode::ObjectLabel;
use rslicer_gcode::variables::PrintVariables;
use rslicer_geometry::Vector;
use rslicer_print::{FilamentId, ObjectContext, ObjectLayers, Tools};

use crate::seam::Seams;
use crate::tools::ToolPlan;
use crate::tower::Tower;

/// Everything that a print consists of.
pub struct Input {
    /// All settings, which templates can refer to.
    pub settings: Arc<DynamicConfig>,
    pub config: Arc<PrintConfig>,
    pub tools: Arc<Tools>,
    /// What each filament prints on each layer.
    pub plan: Arc<ToolPlan>,
    /// The prime tower that was made for `plan`.
    pub tower: Option<Arc<Tower>>,
    /// In the order of the object list.
    pub objects: Vec<Object>,
    pub skirts: Vec<Skirt>,
    pub brims: Vec<Brim>,
    /// Pauses, color changes and other insertions at heights.
    pub custom_gcode: Arc<CustomGcode>,
    /// Names, presets and the date for templates. [`sequence`](super::sequence) sets all that follows from the
    /// settings and the toolpaths.
    pub variables: PrintVariables,
    pub templates: TemplateCache,
}

/// An object with its toolpaths. It needs walls, fills, support, islands, outlines, exposed surfaces and hazards;
/// whatever is missing counts as empty.
pub struct Object {
    pub context: Arc<ObjectContext>,
    pub layers: ObjectLayers,
    pub copies: Vec<Copy>,
    /// Where its loops start. Without, that is where the nozzle happens to be.
    pub seams: Option<Arc<Seams>>,
}

/// An object at a place on the plate.
#[derive(Clone, Debug)]
pub struct Copy {
    /// From the object's toolpaths to the plate.
    pub shift: Vector,
    /// How G-code refers to the copy. Empty without object labels.
    pub label: ObjectLabel,
}

/// Loops around the print, from the outermost, in plate coordinates.
pub struct Skirt {
    /// Objects and copies that the skirt surrounds, or none if that is all of them.
    pub copies: Vec<(usize, usize)>,
    /// Lines of the first layer. Their flow is adapted to the heights of other layers.
    pub loops: rslicer_print::Toolpaths,
}

/// A brim, in plate coordinates.
pub struct Brim {
    /// Objects and copies that share it. It is printed together with the first of them.
    pub copies: Vec<(usize, usize)>,
    /// Prints the brim, or whichever is loaded if there is none.
    pub filament: Option<FilamentId>,
    pub loops: rslicer_print::Toolpaths,
}

impl Input {
    /// Whether the printer can leave out some of the objects.
    pub fn can_skip_objects(&self) -> bool {
        let count = self.objects.iter().map(|o| o.copies.len()).sum();
        rslicer_gcode::emit::can_skip_objects(&self.config, count)
    }

    /// The labels that [`Cmd::Object`](rslicer_gcode::Cmd::Object) refers to: those of all copies, object by object.
    pub fn labels(&self) -> Vec<ObjectLabel> {
        self.objects.iter().flat_map(|o| &o.copies).map(|c| c.label.clone()).collect()
    }
}
