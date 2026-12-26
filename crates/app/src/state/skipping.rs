//! Giving up objects of a running print while the others go on. That cannot be undone.

use std::collections::BTreeSet;

use rslicer_device::{Command as Order, PrintId};

use super::printer::LOCKED;
use super::workspace::{SentObject, Workspace, counted};
use crate::printers::Printers;

/// Objects being chosen, and of which printer.
pub struct Skipping {
    printer: String,
    /// What it was printing then.
    print: Option<PrintId>,
    chosen: BTreeSet<u32>,
}

pub struct SkipPage {
    /// Left, front, right and back edge of the plate in mm.
    pub plate: [f32; 4],
    pub objects: Vec<SkipLine>,
    /// "Skip 2 objects".
    pub action: String,
    pub is_ready: bool,
    /// Why the choice cannot be.
    pub notice: Option<&'static str>,
}

pub struct SkipLine {
    pub object: SentObject,
    /// It is skipped already.
    pub is_gone: bool,
    pub is_chosen: bool,
}

impl SkipPage {
    pub const ABOUT: &str =
        "Choose what has failed. The printer goes on with the rest. This cannot be undone.";

    /// The object at a point of the plate that can still be skipped.
    pub fn at(&self, point: [f32; 2]) -> Option<u32> {
        let left = self.objects.iter().filter(|line| !line.is_gone);
        let mut there = left.filter(|line| is_inside(&line.object.outline, point));
        there.next_back().map(|line| line.object.number)
    }
}

/// Whether a point is inside a convex outline.
fn is_inside(outline: &[[f32; 2]], [x, y]: [f32; 2]) -> bool {
    let mut sides = (0..outline.len()).map(|i| {
        let ([ax, ay], [bx, by]) = (outline[i], outline[(i + 1) % outline.len()]);
        (bx - ax) * (y - ay) - (by - ay) * (x - ax)
    });
    outline.len() > 2 && (sides.clone().all(|side| side >= 0.0) || sides.all(|side| side <= 0.0))
}

impl Workspace {
    /// Why no object of what is being printed can be given up now.
    pub fn skip_obstacle(&self, printers: &Printers, id: &str) -> Option<&'static str> {
        let status = printers.status(id)?;
        let is_ordered = printers.wished(id, |w| matches!(w, Order::SkipObjects(_)).then_some(())).is_some();
        if status.commands_locked {
            Some(LOCKED)
        } else if is_ordered {
            Some("Waiting for the printer to answer.")
        } else if self.skippable(id, &status).is_some() {
            None
        } else if self.prefs.sent.get(id).is_some_and(|sent| sent.objects.len() > 1) {
            Some("Only one object is left. Stop the print instead.")
        } else {
            Some("Only for prints with several objects that were sent from here.")
        }
    }

    pub fn begin_skipping(&mut self, printers: &Printers, id: &str) {
        let print = printers.status(id).and_then(|status| status.job.as_ref()?.id.clone());
        self.skipping = Some(Skipping { printer: id.into(), print, chosen: BTreeSet::new() });
    }

    /// `None` when nothing is being skipped. It ends with the print, as another one may have begun meanwhile.
    pub fn skip_page(&mut self, printers: &Printers) -> Option<SkipPage> {
        let page = self.current_skip_page(printers);
        if page.is_none() {
            self.skipping = None;
        }
        page
    }

    fn current_skip_page(&self, printers: &Printers) -> Option<SkipPage> {
        let work = self.skipping.as_ref()?;
        let status = printers.status(&work.printer)?;
        let job = status.job.as_ref().filter(|job| job.id == work.print)?;
        let sent = self.skippable(&work.printer, &status)?;
        let objects: Vec<SkipLine> = sent
            .objects
            .iter()
            .map(|object| {
                let is_gone = job.skipped.contains(&object.number);
                let is_chosen = !is_gone && work.chosen.contains(&object.number);
                SkipLine { object: object.clone(), is_gone, is_chosen }
            })
            .collect();
        let count = objects.iter().filter(|line| line.is_chosen).count();
        let is_all = objects.iter().all(|line| line.is_gone || line.is_chosen);
        Some(SkipPage {
            plate: sent.bed,
            objects,
            action: if count == 0 { "Skip".into() } else { format!("Skip {}", counted(count, "object")) },
            is_ready: count > 0 && !is_all,
            notice: is_all.then_some("To give up everything, stop the print instead."),
        })
    }

    pub fn toggle_skipped(&mut self, number: u32) {
        if let Some(work) = &mut self.skipping
            && !work.chosen.remove(&number)
        {
            work.chosen.insert(number);
        }
    }

    pub fn stop_skipping(&mut self) {
        self.skipping = None;
    }

    /// Gives up what was chosen, if it is still the same print.
    pub fn skip_chosen(&mut self, printers: &mut Printers) {
        let Some(page) = self.skip_page(printers).filter(|page| page.is_ready) else { return };
        let Some(work) = self.skipping.take() else { return };
        let chosen = page.objects.iter().filter(|line| line.is_chosen).map(|line| line.object.number);
        printers.command_on(&work.printer, work.print, Order::SkipObjects(chosen.collect()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_point_finds_the_object_that_is_left() {
        let square = |x: f32| vec![[x, 0.0], [x + 10.0, 0.0], [x + 10.0, 10.0], [x, 10.0]];
        let line = |number, x, is_gone| SkipLine {
            object: SentObject { number, name: String::new(), outline: square(x) },
            is_gone,
            is_chosen: false,
        };
        let page = SkipPage {
            plate: [0.0, 0.0, 100.0, 100.0],
            objects: vec![line(1, 0.0, true), line(2, 20.0, false)],
            action: String::new(),
            is_ready: false,
            notice: None,
        };
        assert_eq!(page.at([25.0, 5.0]), Some(2));
        assert_eq!((page.at([5.0, 5.0]), page.at([15.0, 5.0])), (None, None));
        let mut turned = square(0.0);
        turned.reverse();
        assert!(is_inside(&turned, [5.0, 5.0]) && !is_inside(&turned[..2], [5.0, 0.0]));
    }
}
