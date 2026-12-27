//! What a printer reports, in the user's words, and what can be ordered of it now.

use std::time::Duration;

use rslicer_device::{
    Activity, Axis, Command as Order, Controls, Error, Fan, FilamentSlot, FilamentUnit, Link, PrinterStatus,
    Severity, SlotId, SpeedControl, SpeedLevel, UnitKind,
};

use super::tone::Tone;
use super::units::{Clock, duration};
use super::workspace::sentence;
use crate::printers::{Picture, Printers, Sight, spools};

/// Why a printer without Developer Mode gets no orders.
pub const LOCKED: &str = "This printer can be watched but not controlled yet.";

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

/// How long until [`camera_text`] says something else although no new picture came.
pub fn camera_wait(picture: &Picture) -> Duration {
    let left = FRESH.saturating_sub(picture.taken.elapsed());
    left.max(Duration::from_secs(1))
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

/// The state in words that take less room, the shortest last. There is always a word, as a sign alone says little.
pub fn brief_texts(mood: Mood, status: Option<&PrinterStatus>) -> Vec<String> {
    let progress = status.filter(|status| status.activity.is_busy()).and_then(|status| {
        let left = status.job.as_ref()?.remaining.filter(|left| !left.is_zero());
        let done = format!("{:.0}%", progress(status)? * 100.0);
        Some((left.map(|left| format!("{done} · {}", duration(left.as_secs_f32()))), done))
    });
    match (mood, progress) {
        (Mood::Printing, Some((with_time, done))) => with_time.into_iter().chain([done]).collect(),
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
    /// "112 of 260".
    pub layer: Option<String>,
    /// How many layers the printer has begun, as far as it says so.
    pub begun: Option<Begun>,
    pub left: Option<Duration>,
    pub elapsed: Option<Duration>,
    /// It is over, one way or the other.
    pub is_over: bool,
}

/// How much of a print is there to see.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Begun {
    None,
    Layers { layer: u32, layers: u32 },
    All,
}

impl Begun {
    /// How many layers of a print with `count` of them are there. `None` if the printer counts others, as then nobody knows
    /// which ones it means.
    pub fn of(self, count: usize) -> Option<usize> {
        match self {
            Self::None => Some(0),
            Self::All => Some(count),
            Self::Layers { layer, layers } => {
                (layers as usize == count).then_some((layer as usize).min(count))
            }
        }
    }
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
        name: print_name(&job.name),
        state: mood.label(),
        tone: mood.tone(),
        done,
        layer: layer.map(|(layer, layers)| format!("{layer} of {layers}")),
        begun: match mood {
            Mood::Finished => Some(Begun::All),
            Mood::GettingReady => Some(Begun::None),
            _ => layer.map(|(layer, layers)| Begun::Layers { layer, layers }),
        },
        left: job.remaining.filter(|left| !left.is_zero() && !is_over && !is_new),
        elapsed: job.elapsed.filter(|elapsed| !elapsed.is_zero() && !is_new),
        is_over,
    })
}

/// A file on a printer in parts: its name, the number that tells prints of that name apart, and its ending. See `numbered`.
pub fn print_number(file: &str) -> (&str, Option<u32>, &str) {
    let lower = file.to_ascii_lowercase();
    let ending = [".gcode.3mf", ".gcode", ".3mf"].into_iter().find(|ending| lower.ends_with(ending));
    let (stem, ending) = file.split_at(file.len() - ending.map_or(0, str::len));
    let number = stem.strip_suffix(')').and_then(|stem| stem.rsplit_once(" ("));
    match number.map(|(name, number)| (name, number.parse::<u32>())) {
        Some((name, Ok(number))) if number < 100 => (name, Some(number), ending),
        _ => (stem, None, ending),
    }
}

/// What people call a print whose file has this name: "Lamp shade, plate 2" for "Lamp shade - Plate 2 (7).gcode.3mf".
pub fn print_name(file: &str) -> String {
    let (name, ..) = print_number(file);
    match name.rsplit_once(" - Plate ") {
        Some((project, plate)) if !project.is_empty() && !plate.is_empty() => {
            format!("{project}, plate {plate}")
        }
        _ => name.to_owned(),
    }
}

/// The time on the clock when `left` has gone by: "18:40", or "Tue 09:20" if that is not today.
pub fn done_at<Z: chrono::TimeZone>(clock: Clock, now: &chrono::DateTime<Z>, left: Duration) -> Option<String>
where
    Z::Offset: std::fmt::Display,
{
    let end = now.clone().checked_add_signed(chrono::TimeDelta::from_std(left).ok()?)?;
    let is_today = end.date_naive() == now.date_naive();
    let time = clock.time(&end);
    Some(if is_today { time } else { format!("{} {time}", end.format("%a")) })
}

/// "42% · 1 h 03 min left", "Paused", "Ready". What stopped a print is in [`complaints`].
pub fn state_text(mood: Mood, status: Option<&PrinterStatus>) -> String {
    let text = match mood {
        Mood::Paused | Mood::Stopped => None,
        Mood::GettingReady if status.is_some_and(|status| status.job.is_none()) => {
            Some("Busy with itself".into())
        }
        _ => status.and_then(progress_text),
    };
    text.unwrap_or_else(|| mood.label().into())
}

/// An error in words that say what happened and what helps. What it was called where it came up is in [`Error`] itself.
pub fn error_text(error: &Error) -> String {
    const AWAY: &str = "The printer does not answer. It may be switched off, or on another network.";
    match error {
        Error::File(why) if why.kind() == std::io::ErrorKind::NotFound => {
            "The sliced file is no longer there. Slice the plate again.".into()
        }
        Error::File(_) => "The file could not be read from this computer.".into(),
        Error::Unresolved(address) => {
            format!("There is nothing at the address {address}. Check it, and that the printer is on.")
        }
        Error::Connection { .. } | Error::Timeout(_) => AWAY.into(),
        Error::Disconnected(_) => "The printer closed the connection.".into(),
        Error::Tls(_) => "The printer and rslicer could not agree on a secure connection.".into(),
        Error::UntrustedCertificate(_) => "Nobody has said yet that this is your printer.".into(),
        Error::CertificateChanged(_) => {
            "The printer identifies itself differently than before. That is normal after a repair or a reset."
                .into()
        }
        Error::Unauthorized(_) => "The printer does not accept the code or password.".into(),
        Error::Http { status, .. } if *status >= 500 => "Something went wrong in the printer.".into(),
        Error::Http { .. } => "The printer refused that.".into(),
        Error::Malformed(_) | Error::TooLarge { .. } => {
            "The printer gave an answer that rslicer does not understand.".into()
        }
        Error::SignedCommandsRequired => {
            format!(
                "{LOCKED} Switch on LAN Only Mode and then Developer Mode in the network settings on its screen."
            )
        }
        Error::NotStarted(why) => {
            format!("The file is on the printer, but the print did not start. {}", error_text(why))
        }
        Error::SecretStore(_) => "The code could not be stored safely on this computer.".into(),
        Error::Cancelled => "This was canceled.".into(),
        // These say it well themselves, some with the words of the printer.
        error => full_stop(&sentence(error.to_string())),
    }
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

impl Complaint {
    /// With what to do about it. `waits` for a print that is paused, `spool` for one that can go on with a new spool there.
    pub fn told(&self, waits: bool, spool: Option<&str>) -> (String, String) {
        let title = spool.map_or_else(|| self.text.clone(), |spool| format!("{spool} has run out"));
        let about = match spool {
            _ if self.is_past => "The print goes on, so this may be settled already.",
            Some(_) => "Put in a new spool, load it, then resume.",
            None if waits => "Settle it at the printer, then resume.",
            None => "",
        };
        (title, about.into())
    }
}

/// What stopped a print, in a few words.
pub fn reason(status: &PrinterStatus, can: &Controls) -> Option<String> {
    let first = complaints(status).into_iter().next()?;
    let spool = spool_to_load(status, can).map(|(place, _)| place);
    Some(first.told(true, spool.as_deref()).0)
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
    Bed,
    Chamber,
}

impl Heater {
    pub fn order(self, celsius: u16) -> Order {
        match self {
            Self::Nozzle(extruder) => Order::Nozzle { extruder, celsius },
            Self::Bed => Order::Bed { celsius },
            Self::Chamber => Order::Chamber { celsius },
        }
    }

    fn wished(self, order: &Order) -> Option<u16> {
        match (self, order) {
            (Self::Nozzle(this), Order::Nozzle { extruder, celsius }) if *extruder == this => Some(*celsius),
            (Self::Bed, Order::Bed { celsius }) | (Self::Chamber, Order::Chamber { celsius }) => {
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
    let bed = status.bed.map(|heat| of(Heater::Bed, "Bed".into(), heat, can.bed.then_some(120.0)));
    let chamber =
        status.chamber.map(|heat| of(Heater::Chamber, "Chamber".into(), heat, can.chamber.then_some(65.0)));
    nozzles.chain(bed).chain(chamber).collect()
}

/// What the nozzle and the bed can be heated to for something that is loaded.
#[derive(Clone, PartialEq, Debug)]
pub struct Preheat {
    /// "PLA 220 / 55 °C".
    pub label: String,
    pub nozzle: u16,
    /// 0 for a bed that stays cold.
    pub bed: u16,
}

/// The materials on the spools of a printer.
pub fn loaded_materials(status: &PrinterStatus) -> Vec<String> {
    let mut materials: Vec<String> = Vec::new();
    for slot in status.filaments.iter().flat_map(|unit| &unit.slots) {
        if !slot.material.is_empty() && !materials.contains(&slot.material) {
            materials.push(slot.material.clone());
        }
    }
    materials
}

/// Puts materials together that need the same.
pub fn preheats(materials: &[String], celsius: impl Fn(&str) -> Option<(u16, u16)>) -> Vec<Preheat> {
    let mut all: Vec<(String, u16, u16)> = Vec::new();
    for material in materials {
        let Some((nozzle, bed)) = celsius(material) else { continue };
        match all.iter_mut().find(|(_, n, b)| (*n, *b) == (nozzle, bed)) {
            Some((names, ..)) => *names += &format!(", {material}"),
            None => all.push((material.clone(), nozzle, bed)),
        }
    }
    let of = |(names, nozzle, bed): (String, u16, u16)| Preheat {
        label: if bed > 0 {
            format!("{names} {nozzle} / {bed} °C")
        } else {
            format!("{names} {nozzle} °C")
        },
        nozzle,
        bed,
    };
    all.into_iter().map(of).collect()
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
    /// What it is good for and how long it takes, in a line.
    pub about: &'static str,
    /// On its button.
    pub verb: &'static str,
    pub order: Order,
    /// The nozzle goes down to the bed, which has to be clear.
    pub needs_clear_bed: bool,
    /// It was ordered a moment ago.
    pub waits: bool,
}

/// What a printer can do for itself.
pub fn upkeep(printers: &Printers, id: &str, can: &Controls) -> Vec<Upkeep> {
    let of = |is_there: bool, label, about, verb, order: Order, needs_clear_bed| {
        let waits = is_wished(printers, id, &order);
        is_there.then_some(Upkeep { label, about, verb, order, needs_clear_bed, waits })
    };
    let calibrate = |bed| Order::Calibrate { bed, vibration: !bed };
    let all = [
        of(
            can.calibrate,
            "Level the bed",
            "For a better first layer · a few minutes",
            "Start",
            calibrate(true),
            true,
        ),
        of(
            can.calibrate,
            "Calibrate vibrations",
            "After moving the printer, loud · a few minutes",
            "Start",
            calibrate(false),
            true,
        ),
        of(
            can.motors_off,
            "Switch the motors off",
            "To move the axes by hand",
            "Switch off",
            Order::MotorsOff,
            false,
        ),
        of(
            can.restart_firmware,
            "Restart the firmware",
            "After an emergency stop · about a minute",
            "Restart",
            Order::RestartFirmware,
            false,
        ),
    ];
    all.into_iter().flatten().collect()
}

/// Why nothing of [`upkeep`] works now.
pub fn upkeep_obstacle(status: &PrinterStatus) -> Option<&'static str> {
    let order = Order::Calibrate { bed: true, vibration: false };
    order.check(status.activity).is_err().then_some(match status.activity {
        Activity::Unknown => "The printer does not say what it is doing.",
        Activity::Paused => "Not before the paused print is over.",
        _ => "Not while the printer is busy.",
    })
}

/// How well a printer is reached, from the strength in dBm.
pub fn signal(dbm: i32) -> &'static str {
    match dbm {
        -60.. => "Good",
        -72.. => "Fair",
        _ => "Weak",
    }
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

const WAITING: &str = "Waiting for the printer to answer.";

/// A button that sends an order.
#[derive(Clone, PartialEq, Debug)]
pub struct OrderButton {
    pub label: &'static str,
    pub order: Order,
    /// Why it cannot be pressed.
    pub obstacle: Option<&'static str>,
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
    let obstacle = match status.activity {
        _ if status.commands_locked => Some(LOCKED),
        _ if waits => Some(WAITING),
        Activity::Preparing => Some("It can be paused once it prints."),
        _ => None,
    };
    Some(OrderButton { label: if waits { waiting } else { label }, order, obstacle })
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
        obstacle: if status.commands_locked { Some(LOCKED) } else { waits.then_some(WAITING) },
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
            Self::Load { .. } => "Load",
            Self::Unload => "Unload",
            Self::Describe => "Choose filament…",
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
    /// "PLA Basic", if the printer knows more than the material.
    pub product: Option<String>,
    /// The printer said what it is.
    pub is_known: bool,
    pub is_in_use: bool,
    /// The print waits because this one ran out.
    pub is_out: bool,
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

/// The spool that a print waits for, if it can be loaded from here: with the name of its place and the order.
pub fn spool_to_load(status: &PrinterStatus, can: &Controls) -> Option<(String, Order)> {
    if status.activity != Activity::Paused || status.commands_locked {
        return None;
    }
    let tiles = spool_groups(status, can).into_iter().flat_map(|group| group.tiles);
    let tile = tiles.into_iter().find(|tile| tile.is_out)?;
    let load = |(action, works): &(SpoolAction, bool)| {
        action.order(tile.at).filter(|order| *works && matches!(order, Order::LoadFilament { .. }))
    };
    Some((tile.name.clone(), tile.actions.iter().find_map(load)?))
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
        (true, false) => "Not set",
        (false, false) => "Empty",
    };
    let mut about = format!("{name}: {material}");
    if !slot.brand.is_empty() {
        about += &format!(", {}", slot.brand);
    }
    if let Some(left) = slot.remaining_percent {
        about += &format!(", {left}% left");
    }
    let is_out = spools::empty_slots(status).contains(&at);
    if is_out {
        about += ", ran out";
    } else if is_in_use {
        about += ", in use";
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
        // Some printers have the maker there, which says less than the material.
        product: Some(&slot.brand).filter(|name| is_known && name.starts_with(material)).cloned(),
        is_known,
        is_in_use,
        is_out,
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
        Activity::Paused => "The nozzle stays where it is, because the print is on the bed.",
        Activity::Unknown => "The printer does not say what it is doing.",
        _ => "Not while the printer is busy.",
    };
    let is_hot = status.nozzles.first().is_some_and(|nozzle| nozzle.current >= WARM);
    let can_push = push(1.0).check(status.activity).is_ok();
    Movement {
        obstacle: Order::Home.check(status.activity).is_err().then_some(why),
        filament_obstacle: match (can_push, is_hot) {
            (false, _) => Some(why),
            (_, false) => Some("Heat the nozzle to at least 170 °C first."),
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
    fn a_print_is_only_shown_where_its_layers_are_known() {
        let at = |layer, layers| Begun::Layers { layer, layers }.of(100);
        assert_eq!((at(62, 100), at(0, 100), at(101, 100)), (Some(62), Some(0), Some(100)));
        assert_eq!(at(62, 101), None, "it counts something else");
        assert_eq!((Begun::None.of(100), Begun::All.of(100)), (Some(0), Some(100)));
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
        assert_eq!(state_text(is(&paused), Some(&paused)), "Paused", "the reason has a place of its own");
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
            ("Printing", Some(0.42), Some("3 of 9"))
        );
        status.activity = Activity::Paused;
        assert_eq!(brief(&status), ["Paused"]);
        status.activity = Activity::Finished;
        let shown = super::job(&status).unwrap();
        assert_eq!((shown.done, shown.layer, shown.left, shown.is_over), (Some(1.0), None, None, true));
        status.activity = Activity::Preparing;
        assert_eq!(super::job(&status).unwrap().left, None, "that is about the print before");
        status.activity = Activity::Idle;
        assert_eq!((super::job(&status), brief(&status)), (None, vec!["Ready".into()]));
    }

    #[test]
    fn maintenance_waits_for_the_print() {
        let can = Controls { calibrate: true, emergency_stop: true, nozzle: true, ..Controls::default() };
        let printers = Printers::new(
            Arc::new(crate::printers::pretend::Pretend),
            Arc::new(rslicer_device::MemorySecretStore::default()),
            || {},
        );
        let all = upkeep(&printers, "p", &can);
        let names: Vec<_> = all.iter().map(|one| (one.label, one.needs_clear_bed)).collect();
        assert_eq!(names, [("Level the bed", true), ("Calibrate vibrations", true)]);
        assert_eq!(upkeep_obstacle(&online(Activity::Idle)), None);
        assert_eq!(upkeep_obstacle(&online(Activity::Paused)), Some("Not before the paused print is over."));
        assert!(upkeep(&printers, "p", &Controls::default()).is_empty());

        let heat =
            Temperature { heater: Heater::Bed, name: "Bed".into(), now: 20.0, goal: 60.0, most: Some(120.0) };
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
        let at = |minutes: u64| done_at(Clock::Hours24, &now, Duration::from_secs(minutes * 60)).unwrap();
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
        assert!(movement(&status).obstacle.is_some_and(|why| why.contains("the print is on the bed")));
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
        assert_eq!(works(&status, 0), ["Unload", "Choose filament…", "Read the tag again"]);
        assert_eq!(works(&status, 1), ["Choose filament…"], "there is nothing in it");
        let tiles = &spool_groups(&status, &can)[0].tiles;
        assert_eq!((&*tiles[0].about, &*tiles[1].material), ("A1: Not set, in use", "Empty"));
        status.activity = Activity::Printing;
        assert_eq!(works(&status, 0), ["Choose filament…"]);
    }

    #[test]
    fn materials_that_need_the_same_heat_share_a_button() {
        let heat = |material: &str| match material {
            "PLA" | "PLA Silk" => Some((220, 55)),
            "TPU" => Some((225, 0)),
            _ => None,
        };
        let materials = ["PLA", "TPU", "PLA Silk", "Moon dust"].map(String::from);
        let labels: Vec<String> = preheats(&materials, heat).into_iter().map(|one| one.label).collect();
        assert_eq!(labels, ["PLA, PLA Silk 220 / 55 °C", "TPU 225 °C"]);
    }

    #[test]
    fn prints_are_called_what_people_call_them() {
        let names = ["Lamp shade - Plate 2 (7).gcode.3mf", "Cube.gcode", " - Plate 1.3mf", "Gear (2024)"];
        let names = names.map(print_name);
        assert_eq!(names, ["Lamp shade, plate 2", "Cube", " - Plate 1", "Gear (2024)"]);
    }
}
