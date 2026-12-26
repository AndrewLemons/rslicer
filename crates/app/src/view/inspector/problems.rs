//! What keeps a plate from being printed well, and what helps.

use egui::{Sense, Ui, vec2};
use rslicer_ui::theme::{Type, colors, focus_ring, radius, size, space};
use rslicer_ui::{Button, Icon, hairline, label, notice};

use crate::state::stage::{InspectorPage, Surface};
use crate::state::workspace::counted;
use crate::view::{Shell, severity_look};

impl Shell {
    /// Leads to the problems, only while there are any.
    pub(super) fn problems_entry(&mut self, ui: &mut Ui) {
        const HEIGHT: f32 = 36.0;
        let c = colors(ui);
        let problems = self.workspace.problems(self.workspace.plate());
        let (count, worst) =
            problems.fold((0, None), |(count, worst), p| (count + 1, worst.max(Some(p.severity))));
        let Some(worst) = worst else { return };
        let (icon, ink, _) = severity_look(c, worst);
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::click());
        let name = counted(count, "problem");
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
        if response.hovered() {
            ui.painter().rect_filled(rect, 0.0, c.hover);
        }
        let mut row = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(space::INSET, 0.0))));
        row.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = space::M;
            let (sign, _) = ui.allocate_exact_size(vec2(size::ICON, size::ICON), Sense::hover());
            icon.paint(ui.painter(), sign.center(), size::ICON, ink);
            label(ui, &name, Type::Strong);
        });
        let end = rect.right_center() - vec2(space::INSET + size::ICON_SMALL / 2.0, 0.0);
        Icon::ChevronRight.paint(ui.painter(), end, size::ICON_SMALL, c.ink_3);
        focus_ring(ui, &response, rect.shrink(f32::from(radius::MARK) / 2.0));
        if response.clicked() {
            self.workspace.show(Surface::Page(InspectorPage::Problems));
        }
        hairline(ui);
    }

    pub(super) fn problems(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let problems: Vec<_> = self.workspace.problems(self.workspace.plate()).cloned().collect();
        if problems.is_empty() {
            label(ui, "No problems on this plate.", Type::Body);
        }
        for problem in &problems {
            let (icon, ink, fill) = severity_look(c, problem.severity);
            notice(ui, icon, ink, fill, &problem.text, |ui| {
                ui.add_space(space::XS);
                ui.horizontal(|ui| {
                    if let Some(fix) = problem.fix
                        && ui.add(Button::new(fix.label())).clicked()
                    {
                        self.workspace.apply_fix(problem);
                    }
                    if (problem.object.is_some() || problem.setting.is_some())
                        && ui.add(Button::quiet("Show me")).clicked()
                    {
                        self.workspace.show_problem(problem);
                    }
                });
            });
        }
    }
}
