//! Giving up objects of a running print while the others go on.

use std::collections::BTreeSet;

use egui::{
    Align, Color32, Id, Layout, Pos2, Rect, ScrollArea, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2,
};
use rslicer_device::{Command as Order, PrintId, PrinterStatus};
use rslicer_ui::theme::{RADIUS, Type, colors};
use rslicer_ui::{Button, ButtonKind, Icon, TreeRow, dialog, label, label_color};

use super::Shell;
use crate::state::workspace::{SentObject, counted};

const WIDTH: f32 = 420.0;
const MAP: f32 = 260.0;

/// Objects being chosen, and of which printer.
pub(super) struct Skipping {
    pub printer: String,
    /// What it was printing then.
    print: Option<PrintId>,
    chosen: BTreeSet<u32>,
    pointed: Option<u32>,
}

impl Skipping {
    pub fn new(printer: &str, print: Option<PrintId>) -> Self {
        Self { printer: printer.into(), print, chosen: BTreeSet::new(), pointed: None }
    }
}

/// Whether a point is inside a convex outline.
fn is_inside(outline: &[Pos2], at: Pos2) -> bool {
    let mut sides = (0..outline.len()).map(|i| {
        let (a, b) = (outline[i], outline[(i + 1) % outline.len()]);
        (b.x - a.x) * (at.y - a.y) - (b.y - a.y) * (at.x - a.x)
    });
    outline.len() > 2 && (sides.clone().all(|side| side >= 0.0) || sides.all(|side| side <= 0.0))
}

impl Shell {
    /// What of a print can be skipped: known for what this computer sent, and only while it is printing.
    pub(super) fn skippable(
        &self,
        id: &str,
        status: &PrinterStatus,
    ) -> Option<&crate::state::workspace::Sent> {
        let job = status.job.as_ref().filter(|_| status.activity.is_busy())?;
        let sent = self.workspace.prefs.sent.get(id)?;
        let left = sent.objects.iter().filter(|object| !job.skipped.contains(&object.number)).count();
        (job.id.as_ref().is_some_and(|id| id.text == sent.print) && left > 1).then_some(sent)
    }

    pub(super) fn skipping_dialog(&mut self, ui: &Ui, id: &str, status: &PrinterStatus) {
        let Some(mut work) = self.sheets.printers.skipping.take().filter(|work| work.printer == id) else {
            return;
        };
        // It may have ended meanwhile, and another may have begun.
        if status.job.as_ref().is_none_or(|job| job.id != work.print) {
            return;
        }
        let Some(sent) = self.skippable(id, status).cloned() else { return };
        let skipped = status.job.as_ref().map(|job| job.skipped.clone()).unwrap_or_default();
        let mut done = None;
        let modal = dialog(ui.ctx(), Id::unique("skip objects")).show(ui.ctx(), |ui| {
            let c = colors(ui);
            ui.set_width(WIDTH);
            label(ui, "Skip objects", Type::Heading);
            let text = "Choose what has failed. The printer goes on with the rest. This cannot be undone.";
            label_color(ui, text, Type::Body, c.ink_2);
            ui.add_space(8.0);
            let mut pointed = plate(ui, &sent.objects, sent.bed, &skipped, &mut work);
            ui.add_space(8.0);
            ScrollArea::vertical().id_salt("objects to skip").max_height(180.0).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for object in &sent.objects {
                    let is_gone = skipped.contains(&object.number);
                    let is_on = work.chosen.contains(&object.number);
                    let icon = if is_gone || is_on { Icon::SquareCheck } else { Icon::Square };
                    let row = TreeRow::new(Id::unique(("skip", object.number)), &object.name)
                        .flat()
                        .icon(icon, if is_on { c.danger } else { c.ink_3 })
                        .muted(is_gone)
                        .detail(if is_gone { "Skipped" } else { "" })
                        .show(ui)
                        .row;
                    if row.hovered() {
                        pointed = Some(object.number);
                    }
                    if row.clicked() && !is_gone {
                        toggle(&mut work.chosen, object.number);
                    }
                }
            });
            work.pointed = pointed;
            ui.add_space(12.0);
            let left = sent.objects.len() - skipped.len().min(sent.objects.len());
            let count = work.chosen.len();
            let is_all = count >= left;
            if is_all {
                label_color(ui, "To give up everything, stop the print instead.", Type::Small, c.changed);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let text =
                    if count == 0 { "Skip".into() } else { format!("Skip {}", counted(count, "object")) };
                let button = Button::new(&text).kind(ButtonKind::Danger);
                if ui.add_enabled(count > 0 && !is_all, button).clicked() {
                    done = Some(true);
                }
                if ui.add(Button::new("Cancel")).clicked() {
                    done = Some(false);
                }
            });
        });
        match done {
            Some(true) => {
                let order = Order::SkipObjects(work.chosen.into_iter().collect());
                self.printers.command_on(id, work.print, order);
            }
            Some(false) => {}
            None if modal.should_close() => {}
            None => self.sheets.printers.skipping = Some(work),
        }
    }
}

fn toggle(chosen: &mut BTreeSet<u32>, number: u32) {
    if !chosen.remove(&number) {
        chosen.insert(number);
    }
}

/// The plate from above. Returns the object below the pointer.
fn plate(
    ui: &mut Ui,
    objects: &[SentObject],
    bed: [f32; 4],
    skipped: &[u32],
    work: &mut Skipping,
) -> Option<u32> {
    let c = colors(ui);
    let [left, front, right, back] = bed;
    let size = vec2((right - left).max(1.0), (back - front).max(1.0));
    let scale = (ui.available_width() / size.x).min(MAP / size.y);
    let (area, response) = ui.allocate_exact_size(vec2(ui.available_width(), size.y * scale), Sense::click());
    let rect = Rect::from_center_size(area.center(), size * scale);
    ui.painter().rect(rect, RADIUS, c.sunken, Stroke::new(1.0, c.outline), StrokeKind::Inside);
    let place =
        |[x, y]: [f32; 2]| pos2(rect.left() + (x - left) * scale, rect.bottom() - (y - front) * scale);
    let pointer = response.hover_pos();
    let mut below = None;
    for object in objects {
        let outline: Vec<Pos2> = object.outline.iter().map(|at| place(*at)).collect();
        if outline.len() < 3 {
            continue;
        }
        let is_gone = skipped.contains(&object.number);
        if !is_gone && pointer.is_some_and(|at| is_inside(&outline, at)) {
            below = Some(object.number);
        }
        let (fill, line) = match (is_gone, work.chosen.contains(&object.number)) {
            (true, _) => (Color32::TRANSPARENT, c.ink_3),
            (_, true) => (c.danger_soft, c.danger),
            _ => (c.raised, c.ink_2),
        };
        let width = if work.pointed == Some(object.number) { 2.5 } else { 1.25 };
        ui.painter().add(Shape::convex_polygon(outline, fill, Stroke::new(width, line)));
    }
    if let Some(number) = below {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        if response.clicked() {
            toggle(&mut work.chosen, number);
        }
    }
    below
}
