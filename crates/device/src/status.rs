//! What a printer is doing, in one shape for every protocol.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use crate::error::Error;

/// Longest text taken over from a device into a status.
const MAX_TEXT: usize = 256;

/// The latest known state of a printer. Fields a printer does not report stay empty.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PrinterStatus {
    pub link: Link,
    pub activity: Activity,
    pub job: Option<Job>,
    /// One per extruder.
    pub nozzles: Vec<Heater>,
    pub bed: Option<Heater>,
    pub chamber: Option<Heater>,
    pub fans: Vec<FanSpeed>,
    pub chamber_light: Option<bool>,
    /// Requested speed in percent of the G-code's.
    pub speed_percent: Option<u16>,
    pub position: Option<[f32; 3]>,
    pub filaments: Vec<FilamentUnit>,
    pub active_slot: Option<SlotId>,
    pub faults: Vec<Fault>,
    /// Whether there is room to receive a print. `None` when unknown.
    pub storage_ready: Option<bool>,
    pub firmware: Option<String>,
    pub wifi_dbm: Option<i32>,
    /// The firmware only accepts signed commands; see [`Error::SignedCommandsRequired`].
    pub commands_locked: bool,
}

#[derive(Debug, Clone, Default)]
pub enum Link {
    #[default]
    Connecting,
    Online,
    /// Lost or not reachable. The monitor keeps trying.
    Offline(Arc<Error>),
    /// Trying again is pointless until the user acts: wrong credentials, or a certificate to accept.
    Blocked(Arc<Error>),
}

impl PartialEq for Link {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Connecting, Self::Connecting) | (Self::Online, Self::Online) => true,
            (Self::Offline(a), Self::Offline(b)) | (Self::Blocked(a), Self::Blocked(b)) => {
                Arc::ptr_eq(a, b) || a.to_string() == b.to_string()
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Activity {
    #[default]
    Unknown,
    Idle,
    /// Heating, levelling, downloading: a job was accepted but nothing is printed yet.
    Preparing,
    Printing,
    Paused,
    Finished,
    Failed,
}

impl Activity {
    pub fn is_busy(self) -> bool {
        matches!(self, Self::Preparing | Self::Printing | Self::Paused)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Job {
    pub name: String,
    /// 0 to 100.
    pub percent: f32,
    pub remaining: Option<Duration>,
    pub elapsed: Option<Duration>,
    pub layer: Option<u32>,
    pub layers: Option<u32>,
    /// Numbers of the objects that were skipped, as in the G-code.
    pub skipped: Vec<u32>,
}

/// Temperatures in °C.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Heater {
    pub current: f32,
    pub target: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fan {
    /// Cools the printed part.
    Part,
    Auxiliary,
    Chamber,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FanSpeed {
    pub fan: Fan,
    pub percent: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    /// As printed by the manufacturer, to look it up.
    pub code: String,
    pub message: Option<String>,
    pub severity: Severity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Info,
    Warning,
    Serious,
    Fatal,
}

/// Addresses one spool: the changer and the position in it, in the printer's own numbering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SlotId {
    pub unit: u8,
    pub slot: u8,
}

impl SlotId {
    /// The spool holder outside of any changer.
    pub const EXTERNAL: Self = Self { unit: 255, slot: 0 };

    /// Printers with two extruders have a second spool holder with unit 254.
    pub fn is_external(self) -> bool {
        self.unit >= 254
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FilamentUnit {
    pub id: u8,
    pub kind: UnitKind,
    /// The extruder this unit feeds, when the printer says so.
    pub extruder: Option<u8>,
    pub humidity_percent: Option<u8>,
    pub celsius: Option<f32>,
    pub drying_left: Option<Duration>,
    pub slots: Vec<FilamentSlot>,
}

impl FilamentUnit {
    pub(crate) fn new(id: u8, kind: UnitKind) -> Self {
        Self {
            id,
            kind,
            extruder: None,
            humidity_percent: None,
            celsius: None,
            drying_left: None,
            slots: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitKind {
    /// A spool holder without a changer.
    ExternalSpool,
    /// Bambu AMS, AMS lite, AMS 2 Pro and AMS HT.
    Ams,
    AmsLite,
    Ams2Pro,
    AmsHt,
    /// Creality CFS.
    Cfs,
    /// Qidi Box.
    QidiBox,
    /// Flashforge material station.
    MaterialStation,
    /// Any changer driven by Klipper (Happy Hare, AFC, …).
    Mmu,
    /// One spool per tool head.
    ToolHeads,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FilamentSlot {
    pub index: u8,
    pub loaded: bool,
    /// `PLA`, `PETG-CF`, …
    pub material: String,
    /// Product name or manufacturer when known.
    pub brand: String,
    /// RGBA. Several colours for multicolour filament.
    pub colors: Vec<[u8; 4]>,
    /// The printer's or manufacturer's own identifier of the filament, for matching presets.
    pub preset_id: String,
    pub nozzle_range: Option<(u16, u16)>,
    pub bed_celsius: Option<u16>,
    pub remaining_percent: Option<u8>,
    pub pressure_advance: Option<f32>,
}

/// Reads `RRGGBB`, `RRGGBBAA` and the decorated variants printers use (`#…`, `0x…`).
/// Orca: MoonrakerPrinterAgent.cpp::normalize_color_value
pub(crate) fn parse_color(text: &str) -> Option<[u8; 4]> {
    let text = text.trim();
    let text = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")).unwrap_or(text);
    let digits: Vec<u8> =
        text.chars().filter_map(|c| c.to_digit(16)).map(|digit| digit as u8).take(9).collect();
    let byte = |index: usize| digits[index * 2] << 4 | digits[index * 2 + 1];
    match digits.len() {
        6 => Some([byte(0), byte(1), byte(2), 255]),
        8 => Some([byte(0), byte(1), byte(2), byte(3)]),
        _ => None,
    }
}

/// Text from a device, bounded so that a faulty one cannot grow the status.
pub(crate) fn device_text(text: &str) -> String {
    text.trim().chars().filter(|c| !c.is_control()).take(MAX_TEXT).collect()
}

pub(crate) fn number(value: f64) -> f32 {
    if value.is_finite() { value.clamp(-1e6, 1e6) as f32 } else { 0.0 }
}

pub(crate) fn percent(value: f64) -> f32 {
    if value.is_finite() { value.clamp(0.0, 100.0) as f32 } else { 0.0 }
}

pub(crate) fn seconds(value: f64) -> Option<Duration> {
    (0.0..1e9).contains(&value).then(|| Duration::from_secs(value as u64))
}

/// Receives the status of one printer. Holds the latest value only, so slow readers never build up a backlog.
#[derive(Debug, Clone)]
pub struct StatusSink {
    latest: Arc<watch::Sender<Arc<PrinterStatus>>>,
    /// Counts the changes of a whole fleet.
    changes: Option<Arc<watch::Sender<u64>>>,
}

impl Default for StatusSink {
    fn default() -> Self {
        Self { latest: Arc::new(watch::Sender::new(Arc::default())), changes: None }
    }
}

impl StatusSink {
    pub(crate) fn counting(changes: Arc<watch::Sender<u64>>) -> Self {
        Self { changes: Some(changes), ..Self::default() }
    }

    pub fn subscribe(&self) -> watch::Receiver<Arc<PrinterStatus>> {
        self.latest.subscribe()
    }

    pub fn latest(&self) -> Arc<PrinterStatus> {
        self.latest.borrow().clone()
    }

    /// Publishes a status; readers are only woken when it differs from the previous one.
    pub fn publish(&self, status: PrinterStatus) {
        let changed = self.latest.send_if_modified(|current| {
            let changed = **current != status;
            if changed {
                *current = Arc::new(status);
            }
            changed
        });
        if let Some(changes) = self.changes.as_ref().filter(|_| changed) {
            changes.send_modify(|count| *count += 1);
        }
    }

    pub(crate) fn update(&self, change: impl FnOnce(&mut PrinterStatus)) {
        let mut status = (*self.latest()).clone();
        change(&mut status);
        self.publish(status);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_are_read_in_every_spelling() {
        for text in ["FF8000", "#ff8000", "0xFF8000", "FF8000FF", "#FF8000ff"] {
            assert_eq!(parse_color(text), Some([255, 128, 0, 255]), "{text}");
        }
        for text in ["", "FF80", "red", "FF8000FF00", "FF80000"] {
            assert_eq!(parse_color(text), None, "{text}");
        }
    }

    #[test]
    fn unchanged_status_does_not_wake_readers() {
        let sink = StatusSink::default();
        let mut reader = sink.subscribe();
        reader.mark_unchanged();
        sink.publish(PrinterStatus::default());
        assert!(!reader.has_changed().unwrap());
        sink.update(|status| status.link = Link::Online);
        assert!(reader.has_changed().unwrap());
    }
}
