//! Sending a sliced plate, or a G-code file on show, to a printer.

use std::sync::Arc;

use egui::{Align, Id, Layout, Ui, vec2};
use rslicer_device::{
    AfterUpload, Capabilities, HostKind, Link, Nozzle, PrintOptions, PrintSwitches, PrinterConfig,
    PrinterStatus, SlotId, UploadJob,
};
use rslicer_ui::theme::{Colors, Type, colors};
use rslicer_ui::{
    Button, ButtonKind, Icon, Select, SelectItem, badge, empty_state, hairline, label, label_color, notice,
    text_field,
};

use super::sheets::{choice, toggle_line};
use super::{Shell, duration, printers, rgb};
use crate::printers::spools::{
    Fit, Need, Spool, assign, choice as spool_choice, fit, is_blocked_by_holder, is_other_color, spools,
};
use crate::state::command::Command;
use crate::state::workspace::{Look, Order, Request, Sheet, plate_label};

/// Why a harmful file cannot be sent yet.
const NOT_ACCEPTED: &str = "This file can harm the printer. Say above that you want to send it anyway.";

pub struct PrintSheet {
    /// The spool for each filament, as far as the user chose one. For this printer and these filaments only.
    chosen: Vec<Option<SlotId>>,
    chosen_for: (String, Vec<Need>),
    /// The name on the printer, if the user changed it.
    name: Option<String>,
    storage: String,
    options: PrintOptions,
    /// The harm that the user accepts, of the printer with this id.
    accepted: (String, Vec<String>),
}

impl Default for PrintSheet {
    fn default() -> Self {
        let options = PrintOptions { level_bed: true, ..PrintOptions::default() };
        let chosen_for = (String::new(), Vec::new());
        Self {
            chosen: Vec::new(),
            chosen_for,
            name: None,
            storage: String::new(),
            options,
            accepted: Default::default(),
        }
    }
}

impl PrintSheet {
    /// Keeps the options, which people tend to want again.
    pub fn close(&mut self) {
        *self = Self { options: std::mem::take(&mut self.options), ..Self::default() };
    }
}

/// What is known about the printer that a print could go to.
struct Target {
    config: PrinterConfig,
    status: Option<Arc<PrinterStatus>>,
    able: Capabilities,
}

impl Target {
    fn is_online(&self) -> bool {
        self.status.as_ref().is_some_and(|status| status.link == Link::Online)
    }

    /// Why no print can start, in words for the user.
    fn obstacle(&self) -> Option<&'static str> {
        let status = self.status.as_ref().filter(|_| self.is_online());
        let Some(status) = status else { return Some("There is no connection to the printer.") };
        if status.commands_locked {
            Some("The printer takes no orders until Developer Mode is on, see its page.")
        } else if status.activity.is_busy() {
            Some("The printer is busy. You can send the file now and start it later.")
        } else if status.storage_ready == Some(false) {
            Some("The printer has no memory card or USB stick to put the file on.")
        } else {
            None
        }
    }
}

impl Shell {
    pub(super) fn print_sheet(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let plate = self.workspace.plate();
        let is_viewing = self.workspace.is_viewing();
        let result = self.workspace.result(plate).map(|result| result.sliced.clone());
        let Some(sliced) = result.filter(|_| is_viewing || self.workspace.is_sliced(plate)) else {
            empty_state(ui, Icon::Layers, "Slice first", "The plate changed or was never sliced.", |ui| {
                if ui.add(Button::primary("Slice plate").icon(Icon::Layers)).clicked() {
                    self.workspace.run(Command::Slice);
                }
            });
            return;
        };
        let title = if is_viewing {
            self.workspace.name().to_owned()
        } else {
            self.workspace.document().plate_name(plate)
        };
        label(ui, &title, Type::Heading);
        let grams: f32 = sliced.filaments.iter().map(|f| f.grams).sum();
        let layers = sliced.toolpath.layers().len();
        let facts = format!("{} · {grams:.0} g · {layers} layers", duration(sliced.seconds));
        label_color(ui, &facts, Type::Body, c.ink_2);
        if let (plates, plate) = self.workspace.build_plates()
            && !is_viewing
            && plates.len() > 1
        {
            // The printer does not notice when another one is on it.
            label_color(ui, &format!("On the {}", plate_label(plate)), Type::Body, c.ink_2);
        }
        if let Some(origin) = self.workspace.printer_origin().filter(|_| !is_viewing) {
            let name = self.workspace.printer_name();
            label_color(ui, &format!("For “{name}”. {origin}"), Type::Body, c.ink_2);
        }
        if !is_viewing {
            self.exceptions(ui);
        }
        ui.add_space(8.0);
        if self.workspace.prefs.connections.is_empty() {
            label(ui, "Send to a printer", Type::Strong);
            let text = "Connect your printer once, and prints go there with one click.";
            label_color(ui, text, Type::Body, c.ink_2);
            if ui.add(Button::primary("Add a printer").icon(Icon::Plus)).clicked() {
                self.open_sheet(Some(Sheet::Printers));
                self.add_connection();
                self.sheets.printers.is_for_print = true;
            }
        } else {
            self.send(ui, is_viewing);
        }
        if !is_viewing {
            ui.add_space(8.0);
            hairline(ui);
            ui.add_space(8.0);
            label(ui, "Or save the file", Type::Strong);
            if ui.add(Button::new("Export G-code…").icon(Icon::Download)).clicked() {
                self.workspace.run(Command::ExportGcode);
            }
        }
    }

    /// What is printed otherwise than the settings of the print say: the last chance to see it.
    fn exceptions(&mut self, ui: &mut Ui) {
        const FEW: usize = 5;
        const MOST: usize = 12;
        let own = self.workspace.own_settings();
        let mut lines = own.lines();
        if lines.is_empty() {
            return;
        }
        let c = colors(ui);
        let risky = own.risky();
        let shown = lines.len().min(risky.clamp(FEW, MOST));
        let rest = lines.len() - shown;
        lines.truncate(shown);
        let text = format!("Not as in the settings of the print:\n{}", lines.join("\n"));
        let (icon, ink, fill) = match risky {
            0 => (Icon::Info, c.ink_2, c.sunken),
            _ => (Icon::TriangleAlert, c.changed, c.changed_soft),
        };
        ui.add_space(4.0);
        notice(ui, icon, ink, fill, &text, |ui| {
            if rest > 0 && ui.add(Button::new(&format!("Show {rest} more")).compact()).clicked() {
                self.workspace.requests.push(Request::Explain(own.details()));
            }
        });
    }

    fn send(&mut self, ui: &mut Ui, is_viewing: bool) {
        let Some(target) = self.choose_target(ui) else { return };
        let c = colors(ui);
        let id = target.config.id.clone();
        let is_package = self.workspace.viewed_file().is_some_and(|path| {
            path.file_name().is_some_and(|name| name.to_string_lossy().to_lowercase().ends_with(".3mf"))
        });
        let is_bambu = target.config.kind == HostKind::BambuLan;
        let is_bundle = if is_viewing { is_package } else { target.able.accepts_3mf };
        if is_viewing && is_bundle != target.able.accepts_3mf && (is_bambu || is_package) {
            let text = if is_package {
                "This printer cannot read .gcode.3mf files."
            } else {
                "This printer only prints .gcode.3mf files. Open the project and slice it to print it here."
            };
            notice(ui, Icon::TriangleAlert, c.changed, c.changed_soft, text, |_| {});
            return;
        }

        let needs = self.workspace.needs();
        let has_spools =
            target.able.assign_spools && target.status.as_ref().is_some_and(|s| !s.filaments.is_empty());
        let mut is_complete = true;
        if let Some(status) = target.status.as_ref().filter(|_| has_spools) {
            ui.add_space(8.0);
            label(ui, "Filaments", Type::Strong);
            is_complete = self.sheets.print.map(ui, &id, &needs, spools(status), status.nozzles.len());
        }

        let storages = self.printers.storages(&id);
        let print = &mut self.sheets.print;
        ui.add_space(8.0);
        switches(ui, &mut print.options, target.able.print_options);
        if storages.len() > 1 {
            let free = |storage: &rslicer_device::Storage| {
                storage.free_bytes.map(|b| format!("{:.1} GB free", b as f64 / 1e9)).unwrap_or_default()
            };
            let details: Vec<String> = storages.iter().map(free).collect();
            let items: Vec<SelectItem> = storages
                .iter()
                .zip(&details)
                .map(|(storage, detail)| SelectItem { detail, ..SelectItem::new(&storage.name) })
                .collect();
            let at = storages.iter().position(|storage| storage.path == print.storage).or(Some(0));
            label_color(ui, "Store it on", Type::Small, c.ink_2);
            let select = Select::new("Store it on", Id::unique("print-storage")).width(ui.available_width());
            if let (_, Some(index)) = select.show(ui, &items, at) {
                print.storage.clone_from(&storages[index].path);
            }
        }
        label_color(ui, "Name on the printer", Type::Small, c.ink_2);
        let usual = self.workspace.remote_name(is_bundle);
        let mut name = print.name.clone().unwrap_or_else(|| usual.clone());
        let width = ui.available_width();
        if text_field(ui, Id::unique("remote-name"), "Name on the printer", &mut name, &usual, width)
            .changed()
        {
            print.name = Some(name.clone()).filter(|name| !name.trim().is_empty() && *name != usual);
        }

        ui.add_space(4.0);
        if let Some(status) = target.status.as_ref().filter(|_| target.is_online()) {
            super::printers::faults(ui, status);
        }
        if let Some(status) = target.status.as_ref().filter(|_| target.is_online() && has_spools)
            && is_blocked_by_holder(status, self.sheets.print.chosen.iter().flatten().copied())
        {
            let unload = rslicer_device::Command::UnloadFilament;
            let can = target.able.controls.change_filament && unload.check(status.activity).is_ok();
            let waits = self.printers.wished(&id, |wish| (*wish == unload).then_some(())).is_some();
            let text = "The printer says that filament from the spool holder is still in the extruder. It has to come out \
                        before the printer can load one of these spools.";
            notice(ui, Icon::TriangleAlert, c.changed, c.changed_soft, text, |ui| {
                let button = Button::new(if waits { "Unloading" } else { "Unload" }).compact();
                if can && ui.add_enabled(!waits, button).clicked() {
                    self.printers.command(&id, unload.clone());
                }
            });
        }
        let obstacle = target.obstacle();
        if let Some(text) = obstacle.filter(|_| target.is_online()) {
            notice(ui, Icon::Info, c.ink_2, c.sunken, text, |_| {});
        }
        let nozzles = target.status.as_ref().map_or(&[][..], |status| &status.nozzle_info);
        let is_told = nozzles.iter().any(|nozzle| nozzle.diameter.is_some());
        let mut other_nozzle = other_nozzle(&self.workspace.nozzles_needed(), nozzles);
        let checked = is_viewing.then(|| {
            let sizes = if is_told { Vec::new() } else { self.workspace.usual_nozzles(&target.config) };
            let other = other_nozzle.take().or_else(|| other_size(&self.workspace.nozzles_needed(), &sizes));
            self.look(ui, &target.config, other)
        });
        if let Some((needed, there)) = other_nozzle {
            let text = format!(
                "This was sliced for a {needed} mm nozzle, but there is a {there} mm nozzle in the printer. Slice it for \
                 that one, or correct the size at the printer if it is wrong."
            );
            notice(ui, Icon::TriangleAlert, c.danger, c.danger_soft, &text, |_| {});
        }
        let can_print = target.able.print_after_upload || target.able.start_stored;
        let (accepted, unchecked) = match checked {
            Some(Ok(accepted)) => (accepted, None),
            Some(Err(why)) => (Vec::new(), Some(why)),
            None => (Vec::new(), None),
        };
        let is_harmful = !accepted.is_empty() || unchecked == Some(NOT_ACCEPTED);
        let mut after = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if can_print {
                let ready = obstacle.is_none() && is_complete && unchecked.is_none();
                let button = match other_nozzle.is_some() || is_harmful {
                    false => Button::primary("Start print"),
                    true => Button::new("Print anyway").kind(ButtonKind::Danger),
                };
                let button = ui.add_enabled(ready, button.icon(Icon::Play).height(34.0));
                let why = obstacle.or(unchecked).unwrap_or("Choose a spool for every filament first.");
                if button.on_disabled_hover_text(why).clicked() {
                    after = Some(AfterUpload::Print);
                }
            }
            let ready = target.is_online() && unchecked.is_none();
            let send = ui.add_enabled(ready, Button::new("Only send the file").height(34.0));
            let why = unchecked.unwrap_or("There is no connection to the printer.");
            if send.on_disabled_hover_text(why).clicked() {
                after = Some(AfterUpload::Nothing);
            }
        });
        let Some(after) = after else { return };
        let mut options = self.sheets.print.options.clone();
        let mut chosen_spools = Vec::new();
        if let Some(status) = target.status.as_ref().filter(|_| has_spools) {
            let spools = spools(status);
            let pairs = needs.iter().zip(&self.sheets.print.chosen);
            options.spools = pairs
                .filter_map(|(need, chosen)| {
                    let spool = spools.iter().find(|spool| Some(spool.id) == *chosen)?;
                    chosen_spools.push(spool.clone());
                    Some(spool_choice(need, spool))
                })
                .collect();
        }
        let ending = if is_bundle { ".gcode.3mf" } else { ".gcode" };
        // Printers go by the ending.
        let remote_name = if is_viewing || name.to_lowercase().ends_with(ending) {
            name
        } else {
            format!("{}{ending}", name.trim_end_matches(".3mf").trim_end_matches(".gcode"))
        };
        // Those that do not number their prints tell them apart by name only, and "Stop" must not mean the next one.
        let is_numbered = target.config.kind != HostKind::BambuLan || after != AfterUpload::Print;
        let remote_name =
            if is_numbered { remote_name } else { numbered(&remote_name, self.workspace.prefs.next_print()) };
        let storage = self.sheets.print.storage.clone();
        let job = UploadJob { remote_name, after, storage, options, ..UploadJob::default() };
        self.workspace.dispatch(Order {
            printer: id.clone(),
            is_bundle,
            job,
            spools: chosen_spools,
            accepted,
        });
        self.sheets.print.close();
        self.sheets.printers.show(&id);
        self.sheet = Some(Sheet::Printers);
    }

    /// Says what is known about a file that was not made here. Returns the harm that the user accepts, or why it cannot be sent.
    fn look(
        &mut self,
        ui: &mut Ui,
        printer: &PrinterConfig,
        other_nozzle: Option<(f64, f64)>,
    ) -> Result<Vec<String>, &'static str> {
        let c = colors(ui);
        let look = self.workspace.inspect(printer);
        let mut text = "This file was not sliced here, so it cannot be checked completely.".to_owned();
        match &look {
            Look::Running => text += " Looking through it…",
            Look::Done(inspected) if !inspected.is_known => {
                text += " It is not known what printer this is, so only temperatures were checked.";
            }
            _ => {}
        }
        if let Look::Done(inspected) = &look
            && let Some(note) = &inspected.note
        {
            text += "\n";
            text += note;
        }
        notice(ui, Icon::Info, c.ink_2, c.sunken, &text, |_| {});
        let inspected = match look {
            Look::Running => return Err("The file is still being checked."),
            Look::Failed(error) => {
                notice(ui, Icon::TriangleAlert, c.danger, c.danger_soft, &error, |_| {});
                return Err("The file could not be checked.");
            }
            Look::Done(inspected) => inspected,
        };
        let mut harms = inspected.harms.clone();
        harms.extend(other_nozzle.map(|(needed, there)| {
            format!("It was made for a {needed} mm nozzle, but there is a {there} mm nozzle in the printer.")
        }));
        if harms.is_empty() {
            return Ok(harms);
        }
        let text = format!("This file can harm the printer:\n{}", harms.join("\n"));
        notice(ui, Icon::TriangleAlert, c.danger, c.danger_soft, &text, |_| {});
        // An answer counts for exactly this.
        let of = (printer.id.clone(), harms);
        let accepted = &mut self.sheets.print.accepted;
        let mut is_on = *accepted == of;
        toggle_line(ui, &mut is_on, "Send it anyway", "Only if you know what the file does, and why");
        *accepted = if is_on { of.clone() } else { Default::default() };
        if is_on { Ok(of.1) } else { Err(NOT_ACCEPTED) }
    }

    /// The list of printers, and what is known about the chosen one.
    fn choose_target(&mut self, ui: &mut Ui) -> Option<Target> {
        let c = colors(ui);
        let model = self.workspace.sliced_for();
        let mut offers = Vec::new();
        for config in self.workspace.prefs.connections.clone() {
            let status = self.printers.status(&config.id);
            let is_other = !model.is_empty() && {
                let known = self.workspace.shelf.models().find(&config.model);
                known.is_some_and(|known| known.called != model)
            };
            let is_unusable = self.printers.unusable(&config.id).is_some();
            offers.push((config, status, is_other, is_unusable));
        }
        let models = self.workspace.shelf.models().clone();
        let chosen = &mut self.workspace.prefs.send_to;
        if !offers.iter().any(|(config, ..)| config.id == *chosen) {
            // The likely one is of the right kind and idle.
            let rank = |status: &Option<Arc<PrinterStatus>>, is_other: bool| {
                let is_idle =
                    status.as_ref().is_some_and(|s| s.link == Link::Online && !s.activity.is_busy());
                (is_other, !is_idle)
            };
            let best = offers.iter().min_by_key(|(_, status, is_other, _)| rank(status, *is_other));
            // Not stored while printers are still connecting, or the first one would always win.
            let is_settled = offers.iter().all(|(_, status, _, is_unusable)| {
                *is_unusable || status.as_ref().is_some_and(|s| s.link != Link::Connecting)
            });
            if let Some((config, ..)) = best.filter(|_| is_settled) {
                chosen.clone_from(&config.id);
            }
        }
        if let [(config, status, _, is_unusable)] = offers.as_slice() {
            ui.horizontal(|ui| {
                label(ui, &config.name, Type::Strong);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (text, ink, fill) = printers::state(c, status.as_deref(), *is_unusable);
                    badge(ui, text, ink, fill);
                });
            });
        } else {
            label(ui, "Send to", Type::Strong);
            for (config, status, is_other, is_unusable) in &offers {
                let state = printers::state(c, status.as_deref(), *is_unusable).0;
                let progress = status.as_deref().and_then(printers::progress_text);
                let detail = match progress {
                    Some(progress) => progress,
                    None if *is_other => models.name(&config.model),
                    None => state.to_owned(),
                };
                let is_on = *chosen == config.id;
                if choice(ui, Id::unique(("send-to", &config.id)), is_on, &config.name, &detail, true) {
                    chosen.clone_from(&config.id);
                }
            }
        }
        let (config, status, is_other, _) = offers.into_iter().find(|(config, ..)| config.id == *chosen)?;
        // Files on show are looked through, which finds this too.
        if is_other && !self.workspace.is_viewing() {
            let text = format!(
                "This was sliced for the {model}. On the {}, it may fail or cause damage.",
                config.name
            );
            notice(ui, Icon::TriangleAlert, c.changed, c.changed_soft, &text, |_| {});
        }
        if let Some(status) = &status
            && let Link::Offline(error) | Link::Blocked(error) = &status.link
        {
            notice(ui, Icon::WifiOff, c.ink_2, c.sunken, &printers::error_text(error), |_| {});
        }
        let able = self.printers.printer(&config.id)?.capabilities();
        Some(Target { config, status, able })
    }
}

impl PrintSheet {
    /// Lets the user choose a spool for each filament. Returns whether there is one for all of them.
    // Orca: SelectMachine.cpp::SelectMachineDialog::sync_ams_mapping_result
    fn map(
        &mut self,
        ui: &mut Ui,
        printer: &str,
        needs: &[Need],
        mut spools: Vec<Spool>,
        extruders: usize,
    ) -> bool {
        let c = colors(ui);
        // Nothing can be printed from an empty slot.
        spools.retain(usable);
        let spools = &spools[..];
        if self.chosen_for.0 != printer || self.chosen_for.1 != needs {
            self.chosen_for = (printer.into(), needs.into());
            self.chosen = Vec::new();
        }
        // Spools come and go while this is open.
        self.chosen.resize(needs.len(), None);
        for (chosen, suggested) in self.chosen.iter_mut().zip(assign(needs, spools, extruders)) {
            let is_there = spools.iter().any(|spool| Some(spool.id) == *chosen);
            if !is_there {
                *chosen = suggested;
            }
        }
        let texts: Vec<(String, String)> = spools
            .iter()
            .map(|spool| {
                let filament = &spool.filament;
                let material = if !filament.material.is_empty() {
                    filament.material.clone()
                } else {
                    "Unknown filament".into()
                };
                (format!("{}  {material}", spool.name), filament.brand.clone())
            })
            .collect();
        for (index, need) in needs.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.set_min_height(32.0);
                dot(ui, c, rgb(need.color));
                let about = format!("{} {}", index_name(need), need.material);
                ui.scope(|ui| {
                    ui.set_width(92.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        label(ui, about.trim(), Type::Body);
                        label_color(ui, &format!("{:.0} g", need.grams), Type::Small, c.ink_3);
                    });
                });
                small_icon(ui, Icon::ChevronRight, c.ink_3);
                let chosen = spools.iter().position(|spool| Some(spool.id) == self.chosen[index]);
                let color = chosen.and_then(|at| spools[at].filament.colors.first());
                match color {
                    Some([r, g, b, _]) => dot(ui, c, rgb([*r, *g, *b])),
                    None => dot(ui, c, c.sunken),
                }
                let items: Vec<SelectItem> = texts
                    .iter()
                    .map(|(text, brand)| SelectItem { detail: brand, ..SelectItem::new(text) })
                    .collect();
                let name = format!("Spool for {}", about.trim());
                let select = Select::new(&name, Id::unique(("spool", index))).width(ui.available_width());
                if let (_, Some(at)) = select.placeholder("Choose a spool").show(ui, &items, chosen) {
                    self.chosen[index] = Some(spools[at].id);
                }
            });
            let chosen = spools.iter().find(|spool| Some(spool.id) == self.chosen[index]);
            let warning = chosen.and_then(|spool| match fit(need, spool, extruders) {
                Fit::Good => None,
                Fit::Unknown => Some("The printer does not know what is on this spool.".to_owned()),
                Fit::OtherMaterial => Some(format!(
                    "This is {}, but the print is made for {}.",
                    spool.filament.material, need.material
                )),
                Fit::OtherNozzle => Some("This spool feeds the other nozzle.".into()),
                Fit::Empty => Some("There is no spool in this place.".into()),
            });
            if let Some(text) = warning {
                ui.horizontal(|ui| {
                    small_icon(ui, Icon::TriangleAlert, c.changed);
                    label_color(ui, &text, Type::Small, c.changed);
                });
            }
            // Often meant: the colour in the project is only a choice for the screen.
            if chosen.is_some_and(|spool| is_other_color(need, spool)) {
                ui.horizontal(|ui| {
                    small_icon(ui, Icon::Info, c.ink_2);
                    label_color(
                        ui,
                        "It will look different: this spool has another colour.",
                        Type::Small,
                        c.ink_2,
                    );
                });
            }
        }
        needs.iter().zip(&self.chosen).all(|(need, chosen)| {
            let spool = spools.iter().find(|spool| Some(spool.id) == *chosen);
            spool.is_some_and(|spool| !matches!(fit(need, spool, extruders), Fit::Empty | Fit::OtherNozzle))
        })
    }
}

/// The first nozzle that is not of the size the G-code needs, as (needed, installed). Unknown ones are given the benefit of
/// the doubt.
fn other_nozzle(needed: &[(usize, f64)], installed: &[Nozzle]) -> Option<(f64, f64)> {
    needed.iter().find_map(|(extruder, size)| {
        let there = f64::from(installed.get(*extruder)?.diameter?);
        ((there - size).abs() > 0.02).then_some((*size, (there * 100.0).round() / 100.0))
    })
}

/// The same for a printer that does not tell, but whose preset does.
fn other_size(needed: &[(usize, f64)], usual: &[f64]) -> Option<(f64, f64)> {
    needed.iter().find_map(|(extruder, size)| {
        let there = *usual.get(*extruder)?;
        ((there - size).abs() > 0.02).then_some((*size, there))
    })
}

/// "Lamp.gcode.3mf" as "Lamp (7).gcode.3mf".
fn numbered(name: &str, number: u32) -> String {
    let lower = name.to_ascii_lowercase();
    let ending = [".gcode.3mf", ".gcode", ".3mf"].into_iter().find(|ending| lower.ends_with(ending));
    let (stem, ending) = name.split_at(name.len() - ending.map_or(0, str::len));
    format!("{stem} ({number}){ending}")
}

fn usable(spool: &Spool) -> bool {
    spool.filament.loaded || spool.id.is_external()
}

fn index_name(need: &Need) -> String {
    (need.slot + 1).to_string()
}

fn dot(ui: &mut Ui, c: &Colors, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), egui::Sense::hover());
    let edge = egui::Stroke::new(1.0, c.outline);
    ui.painter().rect(rect, 4.0, color, edge, egui::StrokeKind::Inside);
}

fn small_icon(ui: &mut Ui, icon: Icon, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::hover());
    icon.paint(ui.painter(), rect.center(), 14.0, color);
}

fn switches(ui: &mut Ui, on: &mut PrintOptions, able: PrintSwitches) {
    for (is_able, on, name, about) in [
        (
            able.level_bed,
            &mut on.level_bed,
            "Level the plate first",
            "Takes a few minutes and avoids first layer trouble",
        ),
        (
            able.calibrate_flow,
            &mut on.calibrate_flow,
            "Calibrate the flow",
            "For filaments the printer does not know",
        ),
        (
            able.calibrate_vibration,
            &mut on.calibrate_vibration,
            "Calibrate vibrations",
            "After moving the printer",
        ),
        (
            able.inspect_first_layer,
            &mut on.inspect_first_layer,
            "Check the first layer",
            "Stops if it went wrong",
        ),
        (able.self_test, &mut on.self_test, "Test the printer first", ""),
        (able.timelapse, &mut on.timelapse, "Record a timelapse", ""),
    ] {
        if is_able {
            toggle_line(ui, on, name, about);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prints_of_the_same_project_have_names_of_their_own() {
        assert_eq!(numbered("Lamp.gcode.3mf", 7), "Lamp (7).gcode.3mf");
        assert_eq!(numbered("Lamp 2.GCODE", 8), "Lamp 2 (8).GCODE");
        assert_eq!(numbered("Lamp", 9), "Lamp (9)");
        let mut prefs = crate::state::prefs::Prefs::default();
        let numbers: Vec<u32> = (0..100).map(|_| prefs.next_print()).collect();
        assert_eq!((numbers[0], numbers[98], numbers[99]), (1, 99, 1));
    }
}
