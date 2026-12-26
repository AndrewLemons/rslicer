//! The nozzles in the printer, and what else could be there.

use rslicer_config::{Choice, keys};
use rslicer_presets::Facts;

use super::models::nozzles_in_words;
use super::workspace::{NozzleChange, Workspace, plate_label};

/// One nozzle with what can be chosen for it.
pub struct NozzleCard {
    pub tool: usize,
    /// "Nozzle", with a number if there are several.
    pub title: String,
    /// In mm, and whether it is this one.
    pub sizes: Vec<(f64, bool)>,
    /// Empty if there is only one kind.
    pub flows: Vec<NozzleOption>,
    pub materials: Vec<NozzleOption>,
}

pub struct NozzleOption {
    pub value: String,
    pub label: String,
    pub is_on: bool,
}

fn materials() -> impl Iterator<Item = &'static Choice> {
    keys::NOZZLE_MATERIAL.id.def().choices.iter().filter(|material| material.value != "undefined")
}

/// What people call the flow type of a nozzle.
pub fn flow_label(flow: &str) -> String {
    match flow {
        "standard" => "Standard".into(),
        "high" => "High flow".into(),
        "extra_high" => "Extra high".into(),
        "e3d_high" => "E3D high flow".into(),
        other => {
            let text = other.replace('_', " ");
            let mut chars = text.chars();
            chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
        }
    }
}

/// "0.4 mm, High flow, hardened steel".
fn text(facts: &Facts) -> String {
    let size = facts.nozzle.map(|size| format!("{size} mm"));
    let flow = facts.nozzle_flow.as_deref().filter(|flow| *flow != "standard").map(flow_label);
    let material = facts.nozzle_material.as_deref();
    let material = material.and_then(|word| materials().find(|m| m.value == word));
    let material = material.map(|material| material.label.to_lowercase());
    [size, flow, material].into_iter().flatten().collect::<Vec<_>>().join(", ")
}

impl Workspace {
    /// All that is known about the nozzles that are installed.
    pub fn nozzle_text(&self) -> String {
        self.installed().iter().map(text).collect::<Vec<_>>().join(" and ")
    }

    /// What is on the printer, below its name: "0.4 mm · Textured PEI".
    pub fn printer_facts(&self) -> String {
        let nozzles = nozzles_in_words(&self.installed());
        let (surfaces, surface) = self.build_plates();
        let surface = (surfaces.len() > 1).then(|| plate_label(surface).to_owned());
        let nozzles = (!nozzles.is_empty()).then_some(nozzles);
        nozzles.into_iter().chain(surface).collect::<Vec<_>>().join(" · ")
    }

    pub fn nozzle_cards(&self) -> Vec<NozzleCard> {
        let Some(section) = self.printer_section() else { return Vec::new() };
        let installed = self.installed();
        let card = |(tool, facts): (usize, &Facts)| {
            let is_size = |size: f64| facts.nozzle.is_some_and(|now| (now - size).abs() < 1e-6);
            let flows = section.nozzle_flows.iter().filter(|_| section.nozzle_flows.len() > 1);
            NozzleCard {
                tool,
                title: if installed.len() > 1 { format!("Nozzle {}", tool + 1) } else { "Nozzle".into() },
                sizes: section.nozzles.iter().map(|size| (*size, is_size(*size))).collect(),
                flows: flows
                    .map(|flow| NozzleOption {
                        value: flow.clone(),
                        label: flow_label(flow),
                        is_on: Some(flow) == facts.nozzle_flow.as_ref(),
                    })
                    .collect(),
                materials: materials()
                    .map(|material| NozzleOption {
                        value: material.value.into(),
                        label: material.label.into(),
                        is_on: Some(material.value) == facts.nozzle_material.as_deref(),
                    })
                    .collect(),
            }
        };
        installed.iter().enumerate().map(card).collect()
    }

    /// Notes that there is another nozzle in the printer.
    pub fn change_nozzle(&mut self, tool: usize, change: &NozzleChange) {
        match self.with_nozzle(tool, change) {
            Some(installed) => self.install(installed),
            None => self.fail("The printer cannot have such a nozzle."),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::workspace::tests::workspace;

    #[test]
    fn another_nozzle_is_chosen_from_what_the_printer_can_have() {
        let mut w = workspace();
        let cards = w.nozzle_cards();
        assert_eq!((cards.len(), &*cards[0].title), (1, "Nozzle"));
        let (other, _) = *cards[0].sizes.iter().find(|(_, is_on)| !is_on).unwrap();
        w.change_nozzle(0, &NozzleChange::Size(other));
        assert!(w.nozzle_cards()[0].sizes.contains(&(other, true)));
        assert!(w.nozzle_text().starts_with(&format!("{other} mm")), "{}", w.nozzle_text());
        assert!(w.printer_facts().starts_with(&format!("{other} mm · ")), "{}", w.printer_facts());
        assert_eq!(flow_label("tri_flow"), "Tri flow");
    }
}
