//! What a printer reports, in the user's words, and what can be ordered of it now.

use std::time::Duration;

use rslicer_device::{
    Activity, Axis, Command as Order, Controls, Error, Fan, FilamentSlot, FilamentUnit, Link, PrinterStatus,
    Severity, SlotId, SpeedControl, SpeedLevel, UnitKind,
};

use super::result::duration;
use super::tone::Tone;
use super::workspace::sentence;
use crate::printers::camera::Sight;
use crate::printers::{Printers, spools};

/// Pictures older than this get their age written on them. Some printers send less than one a second.
const FRESH: Duration = Duration::from_secs(5);

/// What to write over the picture of a camera.
pub fn camera_text(sight: &Sight) -> Option<String> {
    let age = sight.picture.as_ref().map(|picture| picture.taken.elapsed());
    let old = age.map(|age| format!("Picture from {} ago", duration(age.as_secs_f32())));
    if sight.is_video {
        Some("This camera sends video in a format that rslicer cannot show yet.".into())
    } else if let Some(problem) = &sight.problem {
        let old = old.map(|old| old + ". ").unwrap_or_default();
        Some(old + &sentence(problem.to_string()))
    } else if age.is_none() {
        Some("Waiting for the camera".into())
    } else {
        old.filter(|_| age.is_some_and(|age| age > FRESH))
    }
}

/// How a printer is doing.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Mood {
    /// Nobody has asked it yet, or it was never set up.
    NotConnected,
    Connecting,
    Offline,
    /// Only the user can solve it.
    Blocked,
    /// It does not say what it is doing.
    Online,
    Ready,
    Finished,
    /// A print was started that has not put down anything yet.
    GettingReady,
    Printing,
    Paused,
    Stopped,
}

impl Mood {
    pub fn of(status: Option<&PrinterStatus>, is_unusable: bool) -> Self {
        let Some(status) = status.filter(|_| !is_unusable) else {
            return if is_unusable { Self::Blocked } else { Self::Connecting };
        };
        match (&status.link, status.activity) {
            (Link::Connecting, _) => Self::Connecting,
            (Link::Offline(_), _) => Self::Offline,
            (Link::Blocked(_), _) => Self::Blocked,
            (Link::Online, Activity::Unknown) => Self::Online,
            (Link::Online, Activity::Idle) => Self::Ready,
            (Link::Online, Activity::Finished) => Self::Finished,
            (Link::Online, _) if gets_ready(status) => Self::GettingReady,
            (Link::Online, Activity::Printing | Activity::Preparing) => Self::Printing,
            (Link::Online, Activity::Paused) => Self::Paused,
            (Link::Online, Activity::Failed) => Self::Stopped,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::NotConnected => "Not connected",
            Self::Connecting => "Connecting",
            Self::Offline => "Offline",
            Self::Blocked => "Cannot connect",
            Self::Online => "Online",
            Self::Ready => "Ready",
            Self::Finished => "Finished",
            Self::GettingReady => "Getting ready",
            Self::Printing => "Printing",
            Self::Paused => "Paused",
            Self::Stopped => "Stopped",
        }
    }

    pub fn tone(self) -> Tone {
        match self {
            Self::NotConnected | Self::Connecting | Self::Offline | Self::Online => Tone::Plain,
            Self::Ready | Self::Finished => Tone::Good,
            Self::GettingReady | Self::Printing => Tone::Active,
            Self::Paused | Self::Stopped => Tone::Warning,
            Self::Blocked => Tone::Danger,
        }
    }
}

/// Printers say that they are printing while they heat up, flush and level, which takes minutes.
fn gets_ready(status: &PrinterStatus) -> bool {
    match (status.activity, &status.job) {
        (Activity::Preparing, _) => true,
        (Activity::Printing, Some(job)) => match job.layer {
            Some(layer) => layer == 0 && job.percent < 1.0,
            None => job.percent <= 0.0,
        },
        _ => false,
    }
}

/// How much of the print is done, from 0 to 1. `None` while the printer gets ready.
pub fn progress(status: &PrinterStatus) -> Option<f32> {
    let job = status.job.as_ref().filter(|_| !gets_ready(status))?;
    Some(job.percent / 100.0)
}

/// "43% · 1 h 05 min left". `None` if there is no print.
pub fn progress_text(status: &PrinterStatus) -> Option<String> {
    let job = status.job.as_ref().filter(|_| status.activity.is_busy())?;
    let ready = Mood::GettingReady.label();
    if status.activity == Activity::Preparing {
        // Everything else is still about the print before this one.
        return Some(ready.into());
    }
    let done = progress(status).map(|done| format!("{:.0}%", done * 100.0));
    let mut text = done.unwrap_or_else(|| ready.into());
    if let Some(left) = job.remaining.filter(|left| !left.is_zero()) {
        text += &format!(" · {} left", duration(left.as_secs_f32()));
    }
    Some(text)
}

/// The same with the layer.
pub fn progress_facts(status: &PrinterStatus) -> Option<String> {
    let mut text = progress_text(status)?;
    let job = status.job.as_ref()?;
    if !gets_ready(status)
        && let (Some(layer), Some(layers)) = (job.layer, job.layers.filter(|layers| *layers > 0))
    {
        text += &format!(" · layer {layer} of {layers}");
    }
    Some(text)
}

/// The state in words that take less room, down to one or two. None if the long form is that short already.
pub fn brief_texts(mood: Mood, status: Option<&PrinterStatus>) -> Vec<String> {
    let progress = status.filter(|status| status.activity.is_busy()).and_then(|status| {
        let left = status.job.as_ref()?.remaining.filter(|left| !left.is_zero());
        let done = format!("{:.0}%", progress(status)? * 100.0);
        Some((left.map(|left| format!("{done} · {}", duration(left.as_secs_f32()))), done))
    });
    match (mood, progress) {
        (Mood::Printing, Some((with_time, done))) => with_time.into_iter().chain([done]).collect(),
        // The sign beside it says that nothing is wrong, and there is nothing to know but the name.
        (Mood::NotConnected | Mood::Connecting | Mood::Offline | Mood::Online | Mood::Ready, _) => Vec::new(),
        (Mood::GettingReady, _) => vec![mood.label().into(), "Starting".into()],
        (Mood::Blocked, _) => vec!["Blocked".into()],
        _ => vec![mood.label().into()],
    }
}

/// What the printer is working on, or was last, for a large display.
#[derive(Clone, PartialEq, Debug)]
pub struct JobOnShow {
    pub name: String,
    /// "Printing", "Paused", "Finished".
    pub state: &'static str,
    pub tone: Tone,
    /// From 0 to 1, `None` as long as it is not known.
    pub done: Option<f32>,
    /// "Layer 112 of 260".
    pub layer: Option<String>,
    pub left: Option<Duration>,
    pub elapsed: Option<Duration>,
    /// It is over, one way or the other.
    pub is_over: bool,
}

pub fn job(status: &PrinterStatus) -> Option<JobOnShow> {
    let job = status.job.as_ref().filter(|job| !job.name.is_empty())?;
    let mood = Mood::of(Some(status), false);
    let is_over = matches!(mood, Mood::Finished | Mood::Stopped);
    if !is_over && !status.activity.is_busy() {
        return None;
    }
    let done = if mood == Mood::Finished { Some(1.0) } else { progress(status) };
    // While it gets ready, the printer may still tell about the print before this one.
    let is_known = !gets_ready(status) && mood != Mood::Finished;
    let layer = job.layer.zip(job.layers.filter(|layers| *layers > 0)).filter(|_| is_known);
    let is_new = status.activity == Activity::Preparing;
    Some(JobOnShow {
        name: job.name.clone(),
        state: mood.label(),
        tone: mood.tone(),
        done,
        layer: layer.map(|(layer, layers)| format!("Layer {layer} of {layers}")),
        left: job.remaining.filter(|left| !left.is_zero() && !is_over && !is_new),
        elapsed: job.elapsed.filter(|elapsed| !elapsed.is_zero() && !is_new),
        is_over,
    })
}

/// The time on the clock when `left` has gone by: "18:40", or "Tue 09:20" if that is not today.
pub fn done_at<Z: chrono::TimeZone>(now: &chrono::DateTime<Z>, left: Duration) -> Option<String>
where
    Z::Offset: std::fmt::Display,
{
    let end = now.clone().checked_add_signed(chrono::TimeDelta::from_std(left).ok()?)?;
    let is_today = end.date_naive() == now.date_naive();
    Some(end.format(if is_today { "%H:%M" } else { "%a %H:%M" }).to_string())
}

/// "42% · 1 h 03 min left", "Paused: the filament ran out", "Ready".
pub fn state_text(mood: Mood, status: Option<&PrinterStatus>) -> String {
    let Some(status) = status else { return mood.label().into() };
    let fault = || status.faults.iter().find(|fault| fault.severity != Severity::Info)?.message.as_deref();
    match mood {
        Mood::Paused | Mood::Stopped => match fault() {
            Some(why) => format!("{}: {why}", mood.label()),
            None => mood.label().into(),
        },
        _ => progress_text(status).unwrap_or_else(|| mood.label().into()),
    }
}

/// An error of the connection as a sentence.
pub fn error_text(error: &Error) -> String {
    full_stop(&sentence(error.to_string()))
}

fn full_stop(text: &str) -> String {
    if text.ends_with(['.', '!', '?']) { text.to_owned() } else { format!("{text}.") }
}

/// Something that the printer complains about.
#[derive(Clone, PartialEq, Debug)]
pub struct Complaint {
    pub tone: Tone,
    pub text: String,
    pub code: String,
    /// The print goes on, so it may be settled already.
    pub is_past: bool,
}

pub fn complaints(status: &PrinterStatus) -> Vec<Complaint> {
    // Whatever stops a print pauses it. After "Retry" at the printer the old report stays for a while.
    let is_past = status.activity == Activity::Printing;
    let faults = status.faults.iter().filter(|fault| fault.severity != Severity::Info);
    faults
        .map(|fault| Complaint {
            tone: match fault.severity {
                _ if is_past => Tone::Plain,
                Severity::Info | Severity::Warning => Tone::Warning,
                Severity::Serious | Severity::Fatal => Tone::Danger,
            },
            text: fault.message.clone().unwrap_or_else(|| "The printer reports a problem.".into()),
            code: fault.code.clone(),
            is_past,
        })
        .collect()
}

/// A part of the inspector of a printer. One is there if the printer has something to show in it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Section {
    Temperatures,
    Spools,
    Move,
    FansAndSpeed,
    Maintenance,
    Connection,
    /// The settings of the printer.
    Profile,
}

impl Section {
    pub fn label(self) -> &'static str {
        match self {
            Self::Temperatures => "Temperatures",
            Self::Spools => "Spools",
            Self::Move => "Move",
            Self::FansAndSpeed => "Fans and speed",
            Self::Maintenance => "Maintenance",
            Self::Connection => "Connection",
            Self::Profile => "Profile",
        }
    }
}

// ---- Heat ----

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Heater {
    Nozzle(u8),
    Plate,
    Chamber,
}

impl Heater {
    pub fn order(self, celsius: u16) -> Order {
        match self {
            Self::Nozzle(extruder) => Order::Nozzle { extruder, celsius },
            Self::Plate => Order::Bed { celsius },
            Self::Chamber => Order::Chamber { celsius },
        }
    }

    fn wished(self, order: &Order) -> Option<u16> {
        match (self, order) {
            (Self::Nozzle(this), Order::Nozzle { extruder, celsius }) if *extruder == this => Some(*celsius),
            (Self::Plate, Order::Bed { celsius }) | (Self::Chamber, Order::Chamber { celsius }) => {
                Some(*celsius)
            }
            _ => None,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Temperature {
    pub heater: Heater,
    pub name: String,
    pub now: f32,
    /// What it was told, 0 for off.
    pub goal: f32,
    /// The highest goal. `None` if it cannot be set.
    pub most: Option<f32>,
}

pub fn temperatures(
    printers: &Printers,
    id: &str,
    status: &PrinterStatus,
    can: &Controls,
) -> Vec<Temperature> {
    let count = status.nozzles.len();
    let of = |heater: Heater, name: String, heat: rslicer_device::Heater, most: Option<f32>| {
        let wished = printers.wished(id, |order| heater.wished(order));
        Temperature { heater, name, now: heat.current, goal: wished.map_or(heat.target, f32::from), most }
    };
    let nozzles = status.nozzles.iter().enumerate().map(|(index, heat)| {
        let name = match (count, index) {
            (1, _) => "Nozzle".to_owned(),
            // Bambu Lab counts from the right.
            (2, 0) => "Right nozzle".into(),
            (2, 1) => "Left nozzle".into(),
            _ => format!("Nozzle {}", index + 1),
        };
        of(Heater::Nozzle(index as u8), name, *heat, can.nozzle.then_some(350.0))
    });
    let plate = status.bed.map(|heat| of(Heater::Plate, "Plate".into(), heat, can.bed.then_some(120.0)));
    let chamber =
        status.chamber.map(|heat| of(Heater::Chamber, "Chamber".into(), heat, can.chamber.then_some(65.0)));
    nozzles.chain(plate).chain(chamber).collect()
}

/// "PLA, 215 °C": what the nozzle can be heated to for what is loaded, by what the printer says about its spools.
pub fn nozzle_goals(status: &PrinterStatus, can: &Controls) -> Vec<(String, u16)> {
    let mut goals: Vec<(String, u16)> = Vec::new();
    let slots = status.filaments.iter().flat_map(|unit| &unit.slots);
    for slot in slots.filter(|slot| can.nozzle && slot.loaded && !slot.material.is_empty()) {
        let Some((low, high)) = slot.nozzle_range.filter(|(low, _)| *low > 0) else { continue };
        if goals.iter().all(|(material, _)| *material != slot.material) {
            goals.push((slot.material.clone(), (low + high) / 2));
        }
    }
    goals
}

/// What switches off everything that is hot or on its way there. Empty during a print, which would fail.
pub fn cooling(temperatures: &[Temperature], status: &PrinterStatus) -> Vec<Order> {
    let hot = temperatures.iter().filter(|heat| heat.goal > 0.0 && heat.most.is_some());
    let orders = hot.map(|heat| heat.heater.order(0));
    orders.filter(|order| !status.activity.is_busy() && order.check(status.activity).is_ok()).collect()
}

// ---- Maintenance ----

/// Something that the printer does by itself to work well.
#[derive(Clone, PartialEq, Debug)]
pub struct Upkeep {
    pub label: &'static str,
    pub about: &'static str,
    pub order: Order,
    /// Why it does not work now.
    pub obstacle: Option<&'static str>,
    /// What has to be sure before.
    pub asks: Asks,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Asks {
    Nothing,
    /// The nozzle goes down to the plate.
    IsPlateClear,
    /// It ends everything, whatever the printer is doing.
    IsMeant,
}

pub fn upkeep(status: &PrinterStatus, can: &Controls) -> Vec<Upkeep> {
    let why = match status.activity {
        Activity::Unknown => "The printer does not say what it is doing.",
        _ => "Not while it is printing.",
    };
    let of = |is_there: bool, label, about, order: Order, asks| {
        let obstacle = order.check(status.activity).is_err().then_some(why);
        is_there.then_some(Upkeep { label, about, order, obstacle, asks })
    };
    let all = [
        of(
            can.calibrate,
            "Level the plate",
            "Measures the plate again. Takes a few minutes",
            Order::Calibrate { bed: true, vibration: false },
            Asks::IsPlateClear,
        ),
        of(
            can.calibrate,
            "Calibrate vibrations",
            "After moving the printer or tightening its belts. It gets loud",
            Order::Calibrate { bed: false, vibration: true },
            Asks::IsPlateClear,
        ),
        of(
            can.motors_off,
            "Switch the motors off",
            "Lets you move the axes by hand",
            Order::MotorsOff,
            Asks::Nothing,
        ),
        of(
            can.restart_firmware,
            "Restart the firmware",
            "After an emergency stop, or a change of its configuration",
            Order::RestartFirmware,
            Asks::Nothing,
        ),
        of(
            can.emergency_stop,
            "Emergency stop",
            "Cuts off motors and heaters at once",
            Order::EmergencyStop,
            Asks::IsMeant,
        ),
    ];
    all.into_iter().flatten().collect()
}

// ---- Fans, speed and light ----

#[derive(Clone, PartialEq, Debug)]
pub struct FanLine {
    pub fan: Fan,
    pub name: &'static str,
    pub percent: u8,
    pub is_adjustable: bool,
}

pub fn fans(printers: &Printers, id: &str, status: &PrinterStatus, can: &Controls) -> Vec<FanLine> {
    let lines = status.fans.iter().map(|speed| {
        let wished = |order: &Order| match order {
            Order::Fan { fan, percent } if *fan == speed.fan => Some(*percent),
            _ => None,
        };
        FanLine {
            fan: speed.fan,
            name: match speed.fan {
                Fan::Part => "Part cooling",
                Fan::Auxiliary => "Auxiliary",
                Fan::Chamber => "Chamber",
            },
            percent: printers.wished(id, wished).unwrap_or(speed.percent),
            is_adjustable: can.fans.contains(&speed.fan),
        }
    });
    lines.collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Speed {
    Percent(u16),
    Level(SpeedLevel),
}

pub const SPEED_LEVELS: [(SpeedLevel, &str); 4] = [
    (SpeedLevel::Silent, "Silent"),
    (SpeedLevel::Standard, "Standard"),
    (SpeedLevel::Sport, "Sport"),
    (SpeedLevel::Ludicrous, "Ludicrous"),
];

/// How fast it prints, as far as that can be changed now.
pub fn speed(printers: &Printers, id: &str, status: &PrinterStatus, can: &Controls) -> Option<Speed> {
    if !status.activity.is_busy() {
        return None;
    }
    let reported = status.speed_percent.unwrap_or(100);
    match can.speed {
        SpeedControl::None => None,
        SpeedControl::Percent => {
            let wished = |order: &Order| match order {
                Order::SpeedPercent(percent) => Some(*percent),
                _ => None,
            };
            Some(Speed::Percent(printers.wished(id, wished).unwrap_or(reported)))
        }
        SpeedControl::Levels => {
            let wished = |order: &Order| match order {
                Order::SpeedLevel(level) => Some(*level),
                _ => None,
            };
            // Bambu Lab's levels print at 50, 100, 124 and 166 percent.
            Some(Speed::Level(printers.wished(id, wished).unwrap_or(match reported {
                ..=75 => SpeedLevel::Silent,
                76..=112 => SpeedLevel::Standard,
                113..=145 => SpeedLevel::Sport,
                _ => SpeedLevel::Ludicrous,
            })))
        }
    }
}

/// Whether the light is on. `None` if there is none.
pub fn light(printers: &Printers, id: &str, status: &PrinterStatus) -> Option<bool> {
    let wished = |order: &Order| match order {
        Order::ChamberLight(on) => Some(*on),
        _ => None,
    };
    status.chamber_light.map(|reported| printers.wished(id, wished).unwrap_or(reported))
}

// ---- The print ----

/// A button that sends an order.
#[derive(Clone, PartialEq, Debug)]
pub struct OrderButton {
    pub label: &'static str,
    pub order: Order,
    pub is_enabled: bool,
}

/// *Pause* or *Resume*. While the printer has not answered, it says what is going on.
pub fn pause(printers: &Printers, id: &str, status: &PrinterStatus, can: &Controls) -> Option<OrderButton> {
    if !can.pause || !status.activity.is_busy() {
        return None;
    }
    let (label, waiting, order) = match status.activity {
        Activity::Paused => ("Resume", "Resuming", Order::Resume),
        _ => ("Pause", "Pausing", Order::Pause),
    };
    let waits = is_wished(printers, id, &order);
    let is_enabled = !waits && status.activity != Activity::Preparing;
    Some(OrderButton { label: if waits { waiting } else { label }, order, is_enabled })
}

/// Stopping is asked about first.
pub fn stop(printers: &Printers, id: &str, status: &PrinterStatus, can: &Controls) -> Option<OrderButton> {
    if !can.stop || !status.activity.is_busy() {
        return None;
    }
    let waits = is_wished(printers, id, &Order::Stop);
    Some(OrderButton {
        label: if waits { "Stopping" } else { "Stop…" },
        order: Order::Stop,
        is_enabled: !waits,
    })
}

pub fn is_wished(printers: &Printers, id: &str, order: &Order) -> bool {
    printers.wished(id, |wish| (wish == order).then_some(())).is_some()
}

// ---- Spools ----

/// What can be done with a spool.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum SpoolAction {
    Load {
        celsius: u16,
    },
    Unload,
    /// Tell the printer what is on it.
    Describe,
    ReadTag,
}

impl SpoolAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Load { .. } => "Load into the nozzle",
            Self::Unload => "Unload",
            Self::Describe => "Name this spool…",
            Self::ReadTag => "Read the tag again",
        }
    }

    /// `None` for what needs more to be said first.
    pub fn order(self, slot: SlotId) -> Option<Order> {
        match self {
            Self::Load { celsius } => Some(Order::LoadFilament { slot, celsius }),
            Self::Unload => Some(Order::UnloadFilament),
            Self::Describe => None,
            Self::ReadTag => Some(Order::ReadSlot(slot)),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct SpoolTile {
    pub at: SlotId,
    /// As on the printer's screen: "A1".
    pub name: String,
    /// "PLA", "Unknown" or "Empty".
    pub material: String,
    /// The printer said what it is.
    pub is_known: bool,
    pub is_in_use: bool,
    /// Everything about it in a line.
    pub about: String,
    /// Without any, the color is not known or there is no spool.
    pub colors: Vec<[u8; 4]>,
    pub percent_left: Option<u8>,
    /// With whether it works now.
    pub actions: Vec<(SpoolAction, bool)>,
    pub slot: FilamentSlot,
}

/// Spools that belong together, such as those in an AMS.
#[derive(Clone, PartialEq, Debug)]
pub struct SpoolGroup {
    /// With what is known about the air inside. `None` where the name of the only spool says it all.
    pub title: Option<String>,
    pub tiles: Vec<SpoolTile>,
}

pub fn spool_groups(status: &PrinterStatus, can: &Controls) -> Vec<SpoolGroup> {
    let units = status.filaments.iter().filter(|unit| !unit.slots.is_empty());
    let group = |unit: &FilamentUnit| {
        let mut facts = vec![spools::unit_name(unit)];
        // Printers that do not measure it say nothing, which is not the same as 0%.
        facts.extend(unit.humidity_percent.map(|humidity| format!("humidity {humidity}%")));
        facts.extend(unit.celsius.map(|celsius| format!("{celsius:.0} °C")));
        facts.extend(unit.drying_left.map(|left| format!("drying for {}", duration(left.as_secs_f32()))));
        SpoolGroup {
            title: (unit.kind != UnitKind::ExternalSpool).then(|| facts.join(" · ")),
            tiles: unit.slots.iter().map(|slot| tile(status, can, unit, slot)).collect(),
        }
    };
    units.map(group).collect()
}

fn tile(status: &PrinterStatus, can: &Controls, unit: &FilamentUnit, slot: &FilamentSlot) -> SpoolTile {
    let at = SlotId { unit: unit.id, slot: slot.index };
    let is_in_use = spools::slot_in_use(status) == Some(at);
    // Holders do not notice whether there is a spool on them.
    let is_there = slot.loaded || at.is_external();
    let is_known = !slot.material.is_empty();
    let name = spools::spool_name(unit, slot);
    let material = match (is_there, is_known) {
        (_, true) => slot.material.as_str(),
        (true, false) => "Unknown",
        (false, false) => "Empty",
    };
    let mut about = format!("{name}: {material}");
    if !slot.brand.is_empty() {
        about += &format!(", {}", slot.brand);
    }
    if let Some(left) = slot.remaining_percent {
        about += &format!(", {left}% left");
    }
    if is_in_use {
        about += ", in the nozzle";
    }

    let allows = |order: &Order| {
        can.change_filament && !status.commands_locked && order.check(status.activity).is_ok()
    };
    // Also in a pause, to change filament in the middle of a print.
    let can_change = allows(&Order::UnloadFilament);
    let celsius = slot.nozzle_range.map_or(220, |(low, high)| (low + high) / 2);
    // After a failed change nobody knows for sure what has to come out.
    let may_be_in = is_in_use || status.active_slot == Some(at);
    let mut actions = vec![
        (SpoolAction::Load { celsius }, can_change && is_there && !is_in_use),
        (SpoolAction::Unload, can_change && may_be_in),
    ];
    if can.edit_slots {
        actions.push((SpoolAction::Describe, !status.commands_locked));
        if matches!(unit.kind, UnitKind::Ams | UnitKind::AmsLite | UnitKind::Ams2Pro | UnitKind::AmsHt) {
            actions.push((SpoolAction::ReadTag, allows(&Order::ReadSlot(at)) && slot.loaded));
        }
    }
    SpoolTile {
        at,
        name,
        material: material.into(),
        is_known,
        is_in_use,
        about,
        colors: if slot.loaded || is_known { slot.colors.clone() } else { Vec::new() },
        percent_left: slot.remaining_percent,
        actions,
        slot: slot.clone(),
    }
}

// ---- Moving ----

/// The axes with what less and more of them mean at the printer.
pub const AXES: [(Axis, &str, &str, &str); 3] = [
    (Axis::X, "X", "left", "right"),
    (Axis::Y, "Y", "to the front", "to the back"),
    (Axis::Z, "Z", "closer to the nozzle", "away from the nozzle"),
];

/// Degrees below which filament does not move. Firmwares have the same limit.
const WARM: f32 = 170.0;

/// What can be moved by hand now, and why not.
#[derive(Clone, PartialEq, Debug)]
pub struct Movement {
    pub obstacle: Option<&'static str>,
    /// Of pushing and pulling filament.
    pub filament_obstacle: Option<&'static str>,
    /// What was printed last may still be on the plate, so homing is asked about first.
    pub has_print: bool,
}

pub fn movement(status: &PrinterStatus) -> Movement {
    let why = match status.activity {
        Activity::Paused => "The nozzle stays where it is, because the print is on the plate.",
        Activity::Unknown => "The printer does not say what it is doing.",
        _ => "Not while it is printing.",
    };
    let is_hot = status.nozzles.first().is_some_and(|nozzle| nozzle.current >= WARM);
    let can_push = push(1.0).check(status.activity).is_ok();
    Movement {
        obstacle: Order::Home.check(status.activity).is_err().then_some(why),
        filament_obstacle: match (can_push, is_hot) {
            (false, _) => Some(why),
            (_, false) => Some("Heat the nozzle to at least 170 °C first"),
            _ => None,
        },
        has_print: matches!(status.activity, Activity::Finished | Activity::Failed),
    }
}

pub fn jog(axis: Axis, mm: f32) -> Order {
    Order::Jog { axis, mm, mm_per_min: if axis == Axis::Z { 900 } else { 3000 } }
}

/// Moves filament into the nozzle, or out of it with less than 0.
pub fn push(mm: f32) -> Order {
    Order::Extrude { extruder: 0, mm, mm_per_min: 300 }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use rslicer_device::{Fault, Job};

    use super::*;

    fn online(activity: Activity) -> PrinterStatus {
        PrinterStatus { link: Link::Online, activity, ..PrinterStatus::default() }
    }

    #[test]
    fn progress_is_that_of_this_print() {
        let of = |activity, percent, layer| PrinterStatus {
            job: Some(Job {
                percent,
                layer: Some(layer),
                layers: Some(51),
                remaining: Some(Duration::from_secs(1200)),
                ..Default::default()
            }),
            ..online(activity)
        };
        // What a P1S says after the start: the numbers of its last print, then zeros while it heats and levels.
        let status = of(Activity::Preparing, 100.0, 51);
        assert_eq!((progress_text(&status).as_deref(), progress(&status)), (Some("Getting ready"), None));
        let status = of(Activity::Printing, 0.0, 0);
        assert_eq!(progress_text(&status).as_deref(), Some("Getting ready · 20 min left"));
        let status = of(Activity::Printing, 0.0, 1);
        assert_eq!(
            (progress_text(&status).as_deref(), progress(&status)),
            (Some("0% · 20 min left"), Some(0.0))
        );
        assert_eq!(progress_facts(&status).as_deref(), Some("0% · 20 min left · layer 1 of 51"));
    }

    #[test]
    fn moods_say_what_the_printer_said() {
        let is = |status: &PrinterStatus| Mood::of(Some(status), false);
        assert_eq!(Mood::of(None, false), Mood::Connecting);
        assert_eq!(Mood::of(Some(&online(Activity::Idle)), true).label(), "Cannot connect");
        assert_eq!(is(&online(Activity::Idle)).tone(), Tone::Good);
        assert_eq!(is(&online(Activity::Unknown)), Mood::Online, "it is not known to be ready");
        let error = Arc::new(Error::Timeout(Duration::from_secs(10)));
        let away = PrinterStatus { link: Link::Offline(error), ..online(Activity::Printing) };
        assert_eq!((is(&away), is(&away).tone()), (Mood::Offline, Tone::Plain));

        let fault = Fault {
            code: "1".into(),
            message: Some("the filament ran out".into()),
            severity: Severity::Serious,
        };
        let mut paused = PrinterStatus { faults: vec![fault], ..online(Activity::Paused) };
        assert_eq!(state_text(is(&paused), Some(&paused)), "Paused: the filament ran out");
        assert_eq!(complaints(&paused)[0].tone, Tone::Danger);
        paused.activity = Activity::Printing;
        assert_eq!((complaints(&paused)[0].tone, complaints(&paused)[0].is_past), (Tone::Plain, true));
        paused.faults.clear();
        paused.activity = Activity::Paused;
        assert_eq!(state_text(is(&paused), Some(&paused)), "Paused");
    }

    #[test]
    fn states_get_shorter_where_there_is_little_room() {
        let job = Job {
            name: "Lamp".into(),
            percent: 42.0,
            remaining: Some(Duration::from_secs(3780)),
            layer: Some(3),
            layers: Some(9),
            ..Job::default()
        };
        let mut status = PrinterStatus { job: Some(job), ..online(Activity::Printing) };
        let brief = |status: &PrinterStatus| brief_texts(Mood::of(Some(status), false), Some(status));
        assert_eq!(brief(&status), ["42% · 1 h 03 min", "42%"]);
        let shown = super::job(&status).unwrap();
        assert_eq!(
            (shown.state, shown.done, shown.layer.as_deref()),
            ("Printing", Some(0.42), Some("Layer 3 of 9"))
        );
        status.activity = Activity::Paused;
        assert_eq!(brief(&status), ["Paused"]);
        status.activity = Activity::Finished;
        let shown = super::job(&status).unwrap();
        assert_eq!((shown.done, shown.layer, shown.left, shown.is_over), (Some(1.0), None, None, true));
        status.activity = Activity::Preparing;
        assert_eq!(super::job(&status).unwrap().left, None, "that is about the print before");
        status.activity = Activity::Idle;
        assert_eq!((super::job(&status), brief(&status)), (None, Vec::new()));
    }

    #[test]
    fn maintenance_waits_for_the_print() {
        let can = Controls { calibrate: true, emergency_stop: true, nozzle: true, ..Controls::default() };
        let works = |activity| -> Vec<(&'static str, bool)> {
            upkeep(&online(activity), &can).iter().map(|one| (one.label, one.obstacle.is_none())).collect()
        };
        let all = |on| [("Level the plate", on), ("Calibrate vibrations", on), ("Emergency stop", true)];
        assert_eq!(works(Activity::Idle), all(true));
        assert_eq!(works(Activity::Paused), all(false));
        assert!(upkeep(&online(Activity::Idle), &Controls::default()).is_empty());

        let heat = Temperature {
            heater: Heater::Plate,
            name: "Plate".into(),
            now: 20.0,
            goal: 60.0,
            most: Some(120.0),
        };
        assert_eq!(
            cooling(std::slice::from_ref(&heat), &online(Activity::Idle)),
            [Order::Bed { celsius: 0 }]
        );
        assert_eq!(cooling(std::slice::from_ref(&heat), &online(Activity::Printing)), []);
        assert_eq!(cooling(&[Temperature { goal: 0.0, ..heat }], &online(Activity::Idle)), []);
    }

    #[test]
    fn the_end_of_a_print_names_the_day_if_it_is_another() {
        use chrono::TimeZone;
        let now = chrono::Utc.with_ymd_and_hms(2024, 5, 6, 22, 30, 0).unwrap();
        let at = |minutes: u64| done_at(&now, Duration::from_secs(minutes * 60)).unwrap();
        assert_eq!((at(63).as_str(), at(120).as_str()), ("23:33", "Tue 00:30"));
    }

    #[test]
    fn nothing_is_run_into_by_hand() {
        let mut status = online(Activity::Idle);
        assert_eq!(movement(&status).obstacle, None);
        assert!(movement(&status).filament_obstacle.is_some_and(|why| why.starts_with("Heat")));
        status.nozzles = vec![rslicer_device::Heater { current: 200.0, target: 200.0 }];
        assert_eq!(movement(&status).filament_obstacle, None);
        status.activity = Activity::Paused;
        assert!(movement(&status).obstacle.is_some_and(|why| why.contains("the print is on the plate")));
        status.activity = Activity::Finished;
        assert!(movement(&status).has_print && movement(&status).obstacle.is_none());
    }

    #[test]
    fn only_what_works_is_offered_for_a_spool() {
        let can = Controls { change_filament: true, edit_slots: true, ..Controls::default() };
        let slot = |index, loaded| FilamentSlot { index, loaded, ..FilamentSlot::default() };
        let unit = FilamentUnit {
            id: 0,
            kind: UnitKind::Ams,
            extruder: None,
            humidity_percent: None,
            celsius: Some(24.0),
            drying_left: None,
            slots: vec![slot(0, true), slot(1, false)],
        };
        let mut status = PrinterStatus {
            filaments: vec![unit],
            active_slot: Some(SlotId { unit: 0, slot: 0 }),
            ..online(Activity::Idle)
        };
        let works = |status: &PrinterStatus, tile: usize| -> Vec<&'static str> {
            let groups = spool_groups(status, &can);
            groups[0].tiles[tile].actions.iter().filter(|(_, on)| *on).map(|(a, _)| a.label()).collect()
        };
        assert_eq!(spool_groups(&status, &can)[0].title.as_deref(), Some("AMS A · 24 °C"));
        assert_eq!(works(&status, 0), ["Unload", "Name this spool…", "Read the tag again"]);
        assert_eq!(works(&status, 1), ["Name this spool…"], "there is nothing in it");
        let tiles = &spool_groups(&status, &can)[0].tiles;
        assert_eq!((&*tiles[0].about, &*tiles[1].material), ("A1: Unknown, in the nozzle", "Empty"));
        status.activity = Activity::Printing;
        assert_eq!(works(&status, 0), ["Name this spool…"]);
    }
}
