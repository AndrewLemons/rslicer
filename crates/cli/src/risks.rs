//! What presets of strangers could do, in words.

use rslicer_config::{Harm, OptionId, file_value, text};
use rslicer_presets::trust::{Danger, Place, Risk};
use serde_json::{Value, json};

/// Values are shown up to this length; the files have the rest.
const MAX_VALUE: usize = 60;

pub fn sentence(risk: &Risk) -> String {
    match &risk.place {
        Place::File { kind, name, line, .. } => {
            format!("{kind} \"{name}\", line {line}: {}", danger(&risk.danger))
        }
        _ => danger(&risk.danger),
    }
}

pub fn to_json(risk: &Risk) -> Value {
    let (kind, preset, line) = match &risk.place {
        Place::File { kind, preset, line, .. } => {
            (kind.name().into(), preset.to_string().into(), (*line).into())
        }
        _ => (Value::Null, Value::Null, Value::Null),
    };
    let setting = match &risk.danger {
        Danger::Setting { id, .. } => Some(id.name()),
        _ => None,
    };
    json!({ "kind": kind, "preset": preset, "line": line, "setting": setting, "message": danger(&risk.danger) })
}

pub fn danger(danger: &Danger) -> String {
    match danger {
        Danger::Setting { id, harm: Harm::Gcode, .. } => format!("brings G-code of its own: {}", id.name()),
        Danger::Setting { id, harm, value, usual, .. } => {
            let harm = match harm {
                Harm::Heat => "heat",
                Harm::Collision => "a collision",
                Harm::Limit => "more than the printer can do",
                Harm::Cooling => "too little cooling",
                Harm::Gcode | Harm::Other => "an unusual value",
            };
            format!("{harm}: {} = {}, usual is {}", id.name(), shown(*id, value), shown(*id, usual))
        }
        Danger::Scripts { commands } => {
            format!("runs programs on this computer after slicing: {}", commands.join("; "))
        }
        Danger::Unknown { name } => format!("sets `{name}`, which this version does not know"),
        Danger::StandsInFor { preset } => format!("is shown instead of `{preset}`"),
        Danger::RunsGcodeOf { printers } => {
            let printers: Vec<_> = printers.iter().map(ToString::to_string).collect();
            format!("says that the printer can print the G-code of {}", printers.join(", "))
        }
        Danger::UnknownPrinter => {
            "builds on no printer that is known here, so nobody can check its limits".into()
        }
        Danger::Disguised { base, other } => match other {
            Some(other) => format!("is named like {other}, but builds on {base}"),
            None => format!("is named unlike {base}, which it builds on"),
        },
    }
}

fn shown(id: OptionId, value: &rslicer_config::Value) -> String {
    let text =
        file_value::encode(id, value).map_or_else(|_| text::format_value(value), |value| value.to_string());
    let text = text.trim();
    match text.char_indices().nth(MAX_VALUE) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text.into(),
    }
}
