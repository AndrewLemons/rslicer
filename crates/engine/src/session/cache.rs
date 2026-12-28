//! Results that are kept, and which of them still hold after a change.

use std::sync::Arc;

use rslicer_config::{PrintConfig, Settings, Step, Steps};
use rslicer_fill::Guides;
use rslicer_plan::seam::Visibility;
use rslicer_print::{ObjectContext, ObjectLayers, RegionContext, Warning};

use crate::plate::{Plate, PrintObject};
use crate::snapshot::PartChanges;

/// What is finished for an object, and what it was made from.
#[derive(Clone, Debug)]
pub struct Made {
    object: PrintObject,
    print: Arc<PrintConfig>,
    tools: Arc<rslicer_print::Tools>,
    pub done: Steps,
    /// There once the object is sliced.
    pub context: Option<ObjectContext>,
    pub layers: ObjectLayers,
    /// What shells found out for infill.
    pub guides: Option<Arc<Guides>>,
    /// How well the surface can be seen, for seams.
    pub visibility: Option<Arc<Visibility>>,
    pub warnings: Vec<(Step, Warning)>,
}

impl Made {
    pub fn new(plate: &Plate, object: &PrintObject) -> Self {
        Self {
            object: object.clone(),
            print: plate.print.clone(),
            tools: plate.tools.clone(),
            done: Steps::NONE,
            context: None,
            layers: ObjectLayers::default(),
            guides: None,
            visibility: None,
            warnings: Vec::new(),
        }
    }

    /// Moves on to a new version of the object, without the results of `steps`.
    pub fn updated(mut self, steps: Steps, plate: &Plate, object: &PrintObject) -> Self {
        self.layers.invalidate(steps);
        if steps.contains(Step::Shells) {
            self.guides = None;
        }
        // Holds as long as the shape does. Another shape is another object.
        self.visibility = self.visibility.filter(|v| v.is_for(object.config.seam.position));
        self.done = self.done.without(steps);
        self.warnings.retain(|(step, _)| self.done.contains(*step));
        if let Some(context) = &mut self.context {
            context.id = object.id;
            context.print = plate.print.clone();
            context.config = object.config.clone();
            context.tools = plate.tools.clone();
            context.slicing = object.slicing;
            context.regions = object.region_contexts();
        }
        self.object = object.clone();
        self.print = plate.print.clone();
        self.tools = plate.tools.clone();
        self
    }
}

/// The steps for an object whose old results do not hold, whether they are there or not.
pub fn steps_to_run(old: &Made, plate: &Plate, new: &PrintObject) -> Steps {
    let was = &old.object;
    let everything = Step::Slice.affected();
    if was.transform != new.transform
        || was.object.parts.len() != new.object.parts.len()
        || was.plan != new.plan
        || was.slicing != new.slicing
        || old.tools != plate.tools
        || !was.regions.same_structure(&new.regions)
    {
        return everything;
    }
    let mut steps = plate.print.steps_to_run(&old.print) | new.config.steps_to_run(&was.config);
    for (a, b) in was.regions.regions.iter().zip(&new.regions.regions) {
        steps |= b.steps_to_run(a);
    }
    if was.room_for_branches(&old.print) != new.room_for_branches(&plate.print) {
        steps |= Step::Support.affected();
    }
    for (a, b) in was.object.parts.iter().zip(&*new.object.parts) {
        let changes = PartChanges::between(a, b);
        if changes.shape {
            return everything;
        }
        if changes.supports {
            steps |= Step::Support.affected();
        }
        if changes.seams {
            steps |= Step::Gcode.affected();
        }
    }
    steps
}

impl PrintObject {
    pub(crate) fn region_contexts(&self) -> Vec<RegionContext> {
        self.region_configs().iter().map(|config| RegionContext { config: config.clone() }).collect()
    }

    /// Whether slicing both gives the same.
    pub(crate) fn is_twin(&self, other: &Self, print: &PrintConfig) -> bool {
        self.transform == other.transform
            && self.config == other.config
            && self.plan == other.plan
            && self.slicing == other.slicing
            && self.regions.same_structure(&other.regions)
            && self.region_configs() == other.region_configs()
            && self.room_for_branches(print) == other.room_for_branches(print)
            && self.object.parts.len() == other.object.parts.len()
            && self
                .object
                .parts
                .iter()
                .zip(&*other.object.parts)
                .all(|(a, b)| PartChanges::between(a, b) == PartChanges::default())
    }
}
