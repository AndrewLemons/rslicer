//! The cut: its plane, the pins on it and its options.

use std::sync::Arc;

use egui::{Id, Pos2, Rect, Stroke, Ui};
use glam::{DAffine3, DVec2, DVec3, Vec3};
use rslicer_mesh::{Connector, ConnectorKind, Mesh};
use rslicer_render::{Gizmo, GizmoDrag, GizmoMode, Instance, SectionPlane};
use rslicer_ui::theme::{colors, row_height, space};
use rslicer_ui::{Icon, icon_toggle};

use super::matrix;
use super::strip::{Item, Number, Strip};
use super::tools::plain;
use crate::state::hints::Hint;
use crate::state::workspace::{Joint, Keep, Knife, Tool, angles};
use crate::view::Shell;

/// What the cut tool keeps between frames.
#[derive(Default)]
pub(super) struct KnifeView {
    /// Middle and frame of the plane when a drag began.
    from: Option<DAffine3>,
    pin: Option<(Connector, Arc<Mesh>)>,
}

impl Shell {
    /// Hides what is above the cut while pins are placed on it.
    pub(super) fn knife_section(&self) -> Option<SectionPlane> {
        if !self.workspace.places_pins() {
            return None;
        }
        let frame = self.knife_frame()?;
        Some(SectionPlane { point: frame.translation.as_vec3(), normal: frame.matrix3.z_axis.as_vec3() })
    }

    /// The cut plane in the viewport's world.
    fn knife_frame(&self) -> Option<DAffine3> {
        let knife = self.workspace.knife.as_ref().filter(|_| self.workspace.tool == Tool::Cut)?;
        let plate = self.workspace.document().instance(knife.copy)?.1.plate;
        let origin = plate.map_or(Vec3::ZERO, |plate| self.workspace.plate_origin(plate));
        Some(DAffine3::from_translation(origin.as_dvec3()) * knife.frame())
    }

    /// The plane and the pins, as things in the scene.
    pub(super) fn knife_instances(&mut self, ctx: &egui::Context, accent: [u8; 3]) -> Vec<Instance> {
        let (Some(frame), Some(knife)) = (self.knife_frame(), self.workspace.knife.clone()) else {
            return Vec::new();
        };
        let Some((_, copy)) = self.workspace.document().instance(knife.copy) else { return Vec::new() };
        // Larger than the object in every direction, but not by so much that it hides the plate.
        let size = f64::from(self.workspace.world_bounds(copy).size().max_element()) * 1.25;
        let mut out = Vec::new();
        let unit = self.viewport.crate_.clone();
        let device = &self.viewport.render.device;
        if let Some(mesh) = self.viewport.meshes.get(device, ctx, &unit) {
            let middle = -unit.bounds().center().as_dvec3();
            let place = frame
                * DAffine3::from_scale(DVec3::new(size, size, 0.02))
                * DAffine3::from_translation(middle - DVec3::Z);
            out.push(Instance { opacity: 0.18, ..Instance::new(mesh, matrix(&place), accent) });
        }
        if knife.joint == Joint::Pins {
            let known = self.viewport.knife.pin.take().filter(|(pin, _)| *pin == knife.pin);
            let (pin, body) = known.unwrap_or_else(|| (knife.pin, Arc::new(knife.pin.body())));
            if let Some(mesh) = self.viewport.meshes.get(device, ctx, &body) {
                for at in &knife.pins {
                    // Just below the plane, where the section leaves the footprint.
                    let shift = if knife.pin.kind == ConnectorKind::Dowel { 0.0 } else { -knife.pin.depth };
                    let place = frame * DAffine3::from_translation(at.extend(shift - 0.03));
                    out.push(Instance::new(mesh.clone(), matrix(&place), accent));
                }
            }
            self.viewport.knife.pin = Some((pin, body));
        }
        out
    }

    /// The handles of the plane, and where grooves run.
    pub(super) fn knife_overlay(&mut self, ui: &mut Ui, rect: Rect) {
        let Some(frame) = self.knife_frame() else { return };
        let Some(knife) = self.workspace.knife.clone() else { return };
        if knife.joint == Joint::Dovetail {
            let c = colors(ui);
            let (_, copy) = match self.workspace.document().instance(knife.copy) {
                Some(found) => found,
                None => return,
            };
            let radius = f64::from(self.workspace.world_bounds(copy).size().length()) / 2.0;
            let step = knife.dovetail.outer_width(radius) + knife.dovetail.gap;
            for groove in 0..knife.dovetail.count {
                let middle = (groove as f64 - (knife.dovetail.count - 1) as f64 / 2.0) * step;
                for side in [-0.5, 0.5] {
                    let x = middle + side * knife.dovetail.width;
                    let end = |y: f64| self.project(frame.transform_point3(DVec3::new(x, y, 0.0)).as_vec3());
                    if let (Some(a), Some(b)) = (end(-radius), end(radius)) {
                        ui.painter_at(rect).line_segment([a, b], Stroke::new(1.5, c.accent));
                    }
                }
            }
        }
        let style = Self::style(ui);
        let camera = self.viewport.view.camera;
        let gizmo = Gizmo {
            mode: if knife.turning { GizmoMode::Rotate } else { GizmoMode::Move },
            center: frame.translation.as_vec3(),
            half_size: Vec3::splat(20.0),
            camera: &camera,
            style: &style,
            typed: None,
            is_even: false,
        };
        let response = gizmo.show(ui, Id::unique("knife-gizmo"), rect);
        if response.started {
            self.viewport.knife.from = Some(knife.frame());
        }
        if let (Some(drag), Some(from), Some(knife)) =
            (response.drag, self.viewport.knife.from, &mut self.workspace.knife)
        {
            match drag {
                GizmoDrag::Translate(by) => knife.center = from.translation + by.as_dvec3(),
                GizmoDrag::Rotate(axis, angle) => {
                    let turn = DAffine3::from_axis_angle(axis.as_dvec3().normalize(), f64::from(angle));
                    knife.angles = angles(&(turn * DAffine3::from_mat3(from.matrix3)));
                }
                GizmoDrag::Scale(_) => {}
            }
        }
        if response.finished {
            self.viewport.knife.from = None;
        }
    }

    /// Adds a pin where the user clicks on the cut, or takes it away.
    pub(super) fn pin_click(&mut self, at: Pos2) {
        let Some(frame) = self.knife_frame() else { return };
        let ray = self.viewport.view.ray(self.viewport.rect, at);
        if let Some(hit) = ray.plane(frame.translation.as_vec3(), frame.matrix3.z_axis.as_vec3()) {
            let on_plane = frame.inverse().transform_point3(hit.as_dvec3());
            self.workspace.toggle_pin(DVec2::new(on_plane.x, on_plane.y));
        }
    }

    pub(super) fn knife_strip(&self, hint: Hint) -> Strip {
        let Some(knife) = &self.workspace.knife else { return plain("cut", hint) };
        let is_turning = knife.turning;
        let mut options = vec![
            Item::new("handles", move |shell, ui, _| {
                ui.spacing_mut().item_spacing.x = space::HAIR;
                for (icon, name, turns) in
                    [(Icon::Move, "Move the plane", false), (Icon::Rotate3d, "Turn the plane", true)]
                {
                    if icon_toggle(ui, icon, name, is_turning == turns, row_height(ui)).clicked() {
                        shell.with_knife(|knife| knife.turning = turns);
                    }
                }
            }),
            change("height", "Height", knife.center.z, "mm", (-1e4, 1e4), |knife, z| knife.center.z = z),
        ];
        let joint = [Joint::Flat, Joint::Pins, Joint::Dovetail];
        options.push(
            pick("joint", "Joint", &["Plain", "Pins", "Dovetail"], joint, knife.joint, |knife, joint| {
                knife.joint = joint;
            })
            .named("Joint"),
        );
        if knife.joint == Joint::Pins {
            options.push(Item::button(
                "place",
                "Place two",
                Icon::Plus,
                "As far apart as the cut allows",
                |shell| {
                    shell.workspace.place_pins();
                },
            ));
        }
        let keep = [Keep::Both, Keep::Upper, Keep::Lower];
        options.push(
            pick("keep", "What to keep", &["Both", "Top", "Bottom"], keep, knife.keep, |knife, keep| {
                knife.keep = keep;
            })
            .named("Keep"),
        );
        let mut more = vec![
            change("tilt x", "Tilt to the back", knife.angles.x, "°", (-180.0, 180.0), |k, angle| {
                k.angles.x = angle
            }),
            change("tilt y", "Tilt to the side", knife.angles.y, "°", (-180.0, 180.0), |k, angle| {
                k.angles.y = angle
            }),
        ];
        match knife.joint {
            Joint::Flat => {}
            Joint::Pins => more.extend(pin_options(&knife.pin)),
            Joint::Dovetail => more.extend(dovetail_options(knife)),
        }
        if knife.keep == Keep::Both {
            more.push(Item::switch("parts", "Keep as one object", knife.as_parts, |shell, is_on| {
                shell.with_knife(|knife| knife.as_parts = is_on);
            }));
        }
        if !knife.as_parts || knife.keep != Keep::Both {
            more.push(Item::switch("on cut", "Lay cut faces down", knife.on_cut, |shell, is_on| {
                shell.with_knife(|knife| knife.on_cut = is_on);
            }));
        }
        let cut = Item::finish("cut", "Cut", |shell| shell.workspace.cut());
        Strip { id: "cut", hint, options, more, actions: vec![cut] }
    }

    fn with_knife(&mut self, change: impl FnOnce(&mut Knife)) {
        if let Some(knife) = &mut self.workspace.knife {
            change(knife);
        }
    }
}

/// A number of the cut.
fn change(
    key: &'static str,
    name: &'static str,
    value: f64,
    unit: &'static str,
    range: (f64, f64),
    set: impl Fn(&mut Knife, f64) + 'static,
) -> Item {
    let number = Number::new(key, name, value, unit).range(range.0, range.1).step(0.5);
    number.show(move |shell, value, _| shell.with_knife(|knife| set(knife, value)))
}

/// One of a few for the cut.
fn pick<T: Copy + PartialEq + 'static, const N: usize>(
    key: &'static str,
    name: &'static str,
    texts: &'static [&'static str; N],
    values: [T; N],
    now: T,
    set: impl Fn(&mut Knife, T) + 'static,
) -> Item {
    let chosen = values.iter().position(|value| *value == now);
    Item::choice(key, name, texts, chosen, move |shell, index| {
        shell.with_knife(|knife| set(knife, values[index]));
    })
}

fn pin_options(pin: &Connector) -> Vec<Item> {
    const SIDES: [usize; 4] = [60, 6, 4, 3];
    let kinds = [ConnectorKind::Plug, ConnectorKind::Dowel, ConnectorKind::Snap];
    let texts = &["Peg", "Loose", "Snap"];
    let mut items = vec![
        Item::heading("Pins"),
        pick("pin kind", "Kind of pin", texts, kinds, pin.kind, |k, kind| k.pin.kind = kind).named("Kind"),
    ];
    if pin.kind != ConnectorKind::Snap {
        let texts = &["Round", "Hexagon", "Square", "Triangle"];
        items.push(
            pick("pin shape", "Shape of pins", texts, SIDES, pin.sides, |k, sides| k.pin.sides = sides)
                .named("Shape"),
        );
    }
    items.push(change("pin width", "Width", pin.radius * 2.0, "mm", (0.5, 100.0), |k, width| {
        k.pin.radius = width / 2.0;
    }));
    items.push(change("pin depth", "Depth", pin.depth, "mm", (0.5, 100.0), |k, depth| k.pin.depth = depth));
    items.push(change("pin play", "Play", pin.radius_tolerance, "mm", (0.0, 2.0), |k, play| {
        (k.pin.radius_tolerance, k.pin.depth_tolerance) = (play, play);
    }));
    items
}

fn dovetail_options(knife: &Knife) -> Vec<Item> {
    let tail = &knife.dovetail;
    vec![
        Item::heading("Dovetail"),
        change("tail width", "Width", tail.width, "mm", (0.5, 500.0), |k, width| k.dovetail.width = width),
        change("tail depth", "Depth", tail.depth, "mm", (0.2, 100.0), |k, depth| k.dovetail.depth = depth),
        change("tail flanks", "Flanks", tail.flank_angle.to_degrees(), "°", (30.0, 120.0), |k, angle| {
            k.dovetail.flank_angle = angle.to_radians();
        }),
        change("tail count", "Grooves", tail.count as f64, "", (1.0, 20.0), |k, count| {
            k.dovetail.count = count.round() as usize;
        }),
        change("tail play", "Play", tail.width_tolerance, "mm", (0.0, 2.0), |k, play| {
            (k.dovetail.width_tolerance, k.dovetail.depth_tolerance) = (play, play);
        }),
        change("tail turn", "Turn", knife.angles.z, "°", (-180.0, 180.0), |k, angle| k.angles.z = angle),
    ]
}
