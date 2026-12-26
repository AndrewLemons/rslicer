//! Cutting an object in two, with pins or a dovetail to put it together again.

use rslicer_mesh::{Connector, ConnectorKind, Dovetail};
use rslicer_model::edit::{Cut, PlacedConnector, SideOptions};
use rslicer_render::Ray;

use super::shaping::Made;
use super::*;
use crate::state::picking;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Joint {
    #[default]
    Flat,
    Pins,
    Dovetail,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Keep {
    #[default]
    Both,
    Upper,
    Lower,
}

/// A cut being prepared.
#[derive(Clone, Debug)]
pub struct Knife {
    pub object: ObjectId,
    pub copy: InstanceId,
    /// Where the plane is, on the plate of the copy. Its Z axis points to the upper side.
    pub center: DVec3,
    /// About X, Y and Z, in degrees.
    pub angles: DVec3,
    pub joint: Joint,
    pub pin: Connector,
    /// On the plane.
    pub pins: Vec<DVec2>,
    pub dovetail: Dovetail,
    pub keep: Keep,
    /// Both sides stay parts of one object.
    pub as_parts: bool,
    pub on_cut: bool,
    /// The gizmo turns the plane instead of moving it.
    pub turning: bool,
}

impl Knife {
    pub fn frame(&self) -> DAffine3 {
        DAffine3::from_rotation_translation(objects::rotation(self.angles), self.center)
    }
}

impl Workspace {
    /// Starts in the middle of the first selected copy. Returns false if nothing is selected.
    pub(super) fn draw_knife(&mut self) -> bool {
        let Some((object, copy)) = self.selected().next().and_then(|id| self.document().instance(id)) else {
            return false;
        };
        let bounds = object.bounds(&copy.transform);
        // Settings stay as they were for the last cut.
        let size = bounds.size().truncate().min_element();
        let pin = Connector {
            sides: 60,
            radius_tolerance: 0.1,
            radius: (size / 12.0).clamp(1.0, 2.5),
            ..Default::default()
        };
        let mut knife = self.knife.clone().or(self.last_knife.clone()).unwrap_or(Knife {
            object: object.id,
            copy: copy.id,
            center: DVec3::ZERO,
            angles: DVec3::ZERO,
            joint: Joint::Flat,
            pin,
            pins: Vec::new(),
            dovetail: Dovetail::default(),
            keep: Keep::Both,
            as_parts: false,
            on_cut: true,
            turning: false,
        });
        (knife.object, knife.copy, knife.center, knife.angles) =
            (object.id, copy.id, bounds.center(), DVec3::ZERO);
        knife.pins.clear();
        self.knife = Some(knife);
        true
    }

    /// Follows the selection while the tool is in use.
    pub(super) fn sync_knife(&mut self) {
        if self.tool != Tool::Cut {
            return;
        }
        let current = self.knife.as_ref().map(|k| k.copy);
        let is_there = current.is_some_and(|id| self.document().instance(id).is_some());
        let is_selected = current.is_some_and(|id| self.selection.copies.contains(&id));
        if (!is_there || !is_selected && !self.selection.is_empty()) && !self.draw_knife() {
            self.put_knife_down();
        }
    }

    /// Waits for an object to cut. The settings are kept for that.
    pub(super) fn put_knife_down(&mut self) {
        self.last_knife = self.knife.take().or(self.last_knife.take());
    }

    /// Whether a point of the cut plane is inside the object.
    pub fn is_in_cut(&self, at: DVec2) -> bool {
        let Some(knife) = &self.knife else { return false };
        let Some((object, copy)) = self.document().instance(knife.copy) else { return false };
        let frame = knife.frame();
        let point = frame.transform_point3(at.extend(0.0));
        object.solids().any(|part| {
            let home = (copy.transform * part.transform).inverse();
            // The first surface on the way out is seen from the inside.
            let ray = Ray {
                origin: home.transform_point3(point).as_vec3(),
                direction: home.transform_vector3(frame.matrix3.z_axis).as_vec3(),
            };
            picking::cast(&part.mesh, &ray)
                .is_some_and(|hit| part.mesh.normal(hit.triangle as usize).dot(ray.direction) > 0.0)
        })
    }

    /// Adds a pin, or removes the one that is there already.
    pub fn toggle_pin(&mut self, at: DVec2) {
        let is_inside = self.is_in_cut(at);
        let Some(knife) = &mut self.knife else { return };
        let reach = knife.pin.radius * 1.2;
        let count = knife.pins.len();
        knife.pins.retain(|pin| pin.distance(at) > reach);
        if knife.pins.len() == count && is_inside {
            knife.pins.push(at);
        }
    }

    /// Puts two pins as far apart as the cut allows, so that the halves cannot turn. One if there is no room for two.
    pub fn place_pins(&mut self) {
        const STEPS: i32 = 14;
        let Some(knife) = &self.knife else { return };
        let Some((object, copy)) = self.document().instance(knife.copy) else { return };
        let bounds = object.bounds(&(knife.frame().inverse() * copy.transform));
        let margin = knife.pin.radius * 1.6;
        let mut free = Vec::new();
        for y in 0..=STEPS {
            for x in 0..=STEPS {
                let part = DVec2::new(f64::from(x), f64::from(y)) / f64::from(STEPS);
                let at = bounds.min.truncate() + bounds.size().truncate() * part;
                let around = [DVec2::X, DVec2::Y, DVec2::NEG_X, DVec2::NEG_Y].map(|d| at + d * margin);
                if self.is_in_cut(at) && around.iter().all(|p| self.is_in_cut(*p)) {
                    free.push(at);
                }
            }
        }
        let middle = free.iter().sum::<DVec2>() / free.len().max(1) as f64;
        let farthest = |from: DVec2| {
            free.iter().copied().max_by(|a, b| a.distance_squared(from).total_cmp(&b.distance_squared(from)))
        };
        let first = farthest(middle);
        let second = first.and_then(farthest);
        let pins = match (first, second) {
            (Some(a), Some(b)) if a.distance(b) > margin * 2.5 => vec![a, b],
            (Some(a), _) => vec![a],
            _ => Vec::new(),
        };
        if pins.is_empty() {
            self.fail("There is no room for a pin of this size.");
        }
        if let Some(knife) = &mut self.knife {
            knife.pins = pins;
        }
    }

    pub fn cut(&mut self) {
        let Some(knife) = self.knife.clone() else { return };
        let side = |keep: bool, flipped: bool| {
            keep.then_some(SideOptions {
                on_cut: knife.on_cut && !knife.as_parts && !flipped,
                flipped: false,
            })
        };
        // A peg stands on the lower side, which could not lie on it.
        let has_pegs =
            knife.joint == Joint::Pins && !knife.pins.is_empty() && knife.pin.kind != ConnectorKind::Dowel;
        let cut = Cut {
            frame: knife.frame(),
            upper: side(knife.keep != Keep::Lower, false),
            lower: side(
                knife.keep != Keep::Upper,
                has_pegs || knife.joint == Joint::Dovetail || knife.angles == DVec3::ZERO,
            ),
            as_parts: knife.as_parts && knife.keep == Keep::Both,
            connectors: if knife.joint == Joint::Pins {
                let pin =
                    |position: &DVec2| PlacedConnector { shape: knife.pin, position: *position, angle: 0.0 };
                knife.pins.iter().map(pin).collect()
            } else {
                Vec::new()
            },
            dovetail: (knife.joint == Joint::Dovetail).then_some(knife.dovetail),
        };
        self.tool = Tool::Select;
        self.shape("Cut", "Cutting", None, &[knife.object], move |objects, monitor| {
            let seen_in = objects[0].instances.get(knife.copy).ok_or(edit::EditError::Missed)?;
            Ok(Made {
                objects: vec![edit::cut(&objects[0], seen_in, &cut, monitor)?],
                joined: None,
                note: None,
            })
        });
    }
}
