//! Keeps an eye on many printers at once.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::error::{Error, Result};
use crate::printer::Printer;
use crate::status::{Link, PrinterStatus, StatusSink};

const FIRST_RETRY: Duration = Duration::from_secs(1);
const LAST_RETRY: Duration = Duration::from_secs(32);
/// How often printers without a live status are asked whether they are there.
const PRESENCE: Duration = Duration::from_secs(60);

/// Follows one printer and reconnects after failures. Dropping it closes the connection.
pub struct Monitor {
    sink: StatusSink,
    task: JoinHandle<()>,
}

impl Monitor {
    /// Must be called inside a tokio runtime.
    pub fn start(printer: Arc<dyn Printer>) -> Self {
        Self::with_sink(printer, StatusSink::default())
    }

    fn with_sink(printer: Arc<dyn Printer>, sink: StatusSink) -> Self {
        let task = tokio::spawn(supervise(printer, sink.clone()));
        Self { sink, task }
    }

    pub fn latest(&self) -> Arc<PrinterStatus> {
        self.sink.latest()
    }

    pub fn subscribe(&self) -> watch::Receiver<Arc<PrinterStatus>> {
        self.sink.subscribe()
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn supervise(printer: Arc<dyn Printer>, sink: StatusSink) {
    let live = printer.capabilities().status;
    let mut delay = FIRST_RETRY;
    loop {
        let outcome =
            if live { printer.stream_status(&sink).await } else { presence(&*printer, &sink).await };
        if sink.latest().link == Link::Online {
            delay = FIRST_RETRY;
        }
        let error =
            outcome.err().unwrap_or_else(|| Error::Disconnected("the printer ended the connection".into()));
        // The message never contains credentials.
        tracing::debug!(%error, kind = printer.kind().label(), "lost the status connection");
        let retry = error.is_transient();
        let error = Arc::new(error);
        sink.update(|status| status.link = if retry { Link::Offline(error) } else { Link::Blocked(error) });
        if !retry {
            return;
        }
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(LAST_RETRY);
    }
}

async fn presence(printer: &dyn Printer, sink: &StatusSink) -> Result<()> {
    loop {
        let info = printer.test().await?;
        // Extra information; not every host has it.
        let nozzles = printer.nozzles().await.unwrap_or_default();
        sink.update(|status| {
            status.link = Link::Online;
            status.nozzle_info = nozzles;
            status.firmware = Some(info.firmware).filter(|firmware| !firmware.is_empty());
        });
        tokio::time::sleep(PRESENCE).await;
    }
}

struct Member {
    printer: Arc<dyn Printer>,
    monitor: Monitor,
}

/// All printers of the user with their latest status.
pub struct Fleet {
    members: Mutex<BTreeMap<String, Member>>,
    changes: Arc<watch::Sender<u64>>,
}

impl Default for Fleet {
    fn default() -> Self {
        Self { members: Mutex::default(), changes: Arc::new(watch::Sender::new(0)) }
    }
}

impl Fleet {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a printer or replaces the connection of one, for example after its settings changed or a certificate
    /// was accepted. Must be called inside a tokio runtime.
    pub fn insert(&self, id: impl Into<String>, printer: Arc<dyn Printer>) {
        let monitor = Monitor::with_sink(printer.clone(), StatusSink::counting(self.changes.clone()));
        crate::lock(&self.members).insert(id.into(), Member { printer, monitor });
        self.bump();
    }

    pub fn remove(&self, id: &str) {
        if crate::lock(&self.members).remove(id).is_some() {
            self.bump();
        }
    }

    pub fn printer(&self, id: &str) -> Option<Arc<dyn Printer>> {
        crate::lock(&self.members).get(id).map(|member| member.printer.clone())
    }

    pub fn status(&self, id: &str) -> Option<Arc<PrinterStatus>> {
        crate::lock(&self.members).get(id).map(|member| member.monitor.latest())
    }

    pub fn subscribe(&self, id: &str) -> Option<watch::Receiver<Arc<PrinterStatus>>> {
        crate::lock(&self.members).get(id).map(|member| member.monitor.subscribe())
    }

    /// Every printer's latest status, ordered by id.
    pub fn statuses(&self) -> Vec<(String, Arc<PrinterStatus>)> {
        crate::lock(&self.members).iter().map(|(id, member)| (id.clone(), member.monitor.latest())).collect()
    }

    /// Wakes when any status or the set of printers changed. A burst of changes wakes once.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    fn bump(&self) {
        self.changes.send_modify(|count| *count += 1);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use tokio::time::Instant;

    use super::*;
    use crate::printer::{Capabilities, DeviceInfo, HostKind, UploadJob, Uploaded};
    use crate::status::Activity;
    use crate::transfer::Transfer;

    enum Step {
        Fail(Error),
        /// Goes online, then fails.
        Drop(Error),
        Stay,
    }

    struct Script {
        steps: Mutex<VecDeque<Step>>,
        attempts: Mutex<Vec<Instant>>,
        live: bool,
    }

    impl Script {
        fn new(live: bool, steps: impl IntoIterator<Item = Step>) -> Arc<Self> {
            Arc::new(Self {
                steps: Mutex::new(steps.into_iter().collect()),
                attempts: Mutex::default(),
                live,
            })
        }

        fn gaps(&self) -> Vec<u64> {
            crate::lock(&self.attempts).windows(2).map(|pair| (pair[1] - pair[0]).as_secs()).collect()
        }
    }

    #[async_trait::async_trait]
    impl Printer for Script {
        fn kind(&self) -> HostKind {
            HostKind::Simulated
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities { status: self.live, ..Capabilities::default() }
        }
        async fn test(&self) -> Result<DeviceInfo> {
            crate::lock(&self.attempts).push(Instant::now());
            Ok(DeviceInfo { firmware: "1.0".into(), ..DeviceInfo::default() })
        }
        async fn upload(&self, _: &UploadJob, _: &Transfer) -> Result<Uploaded> {
            Err(Error::Cancelled)
        }
        async fn stream_status(&self, sink: &StatusSink) -> Result<()> {
            crate::lock(&self.attempts).push(Instant::now());
            let step = crate::lock(&self.steps).pop_front().unwrap_or(Step::Stay);
            let online = || {
                sink.publish(PrinterStatus {
                    link: Link::Online,
                    activity: Activity::Printing,
                    ..Default::default()
                })
            };
            match step {
                Step::Fail(error) => Err(error),
                Step::Drop(error) => {
                    online();
                    tokio::time::sleep(Duration::from_secs(100)).await;
                    Err(error)
                }
                Step::Stay => {
                    online();
                    std::future::pending().await
                }
            }
        }
    }

    fn off() -> Error {
        Error::Timeout(Duration::from_secs(10))
    }

    #[tokio::test(start_paused = true)]
    async fn failures_are_retried_ever_more_slowly() {
        let mut steps: Vec<Step> = (0..8).map(|_| Step::Fail(off())).collect();
        steps.push(Step::Drop(off()));
        let printer = Script::new(true, steps);
        let monitor = Monitor::start(printer.clone());
        let mut status = monitor.subscribe();
        status.wait_for(|status| matches!(status.link, Link::Offline(_))).await.unwrap();
        status.wait_for(|status| status.link == Link::Online).await.unwrap();
        let lost = status.wait_for(|status| matches!(status.link, Link::Offline(_))).await.unwrap().clone();
        assert_eq!(lost.activity, Activity::Printing, "the last known state stays visible");
        status.wait_for(|status| status.link == Link::Online).await.unwrap();
        assert_eq!(printer.gaps(), [1, 2, 4, 8, 16, 32, 32, 32, 101]);
    }

    #[tokio::test(start_paused = true)]
    async fn problems_only_the_user_can_solve_are_not_retried() {
        let printer = Script::new(true, [Step::Fail(Error::Unauthorized("code".into()))]);
        let monitor = Monitor::start(printer.clone());
        let mut status = monitor.subscribe();
        status.wait_for(|status| matches!(status.link, Link::Blocked(_))).await.unwrap();
        tokio::time::sleep(Duration::from_secs(1000)).await;
        assert!(printer.gaps().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_fleet_follows_every_printer() {
        let fleet = Fleet::new();
        let mut changes = fleet.changes();
        for index in 0..100 {
            let blocked = (index == 7).then(|| Step::Fail(Error::Unauthorized("code".into())));
            fleet.insert(format!("{index:03}"), Script::new(index != 8, blocked));
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(changes.has_changed().unwrap());
        changes.mark_unchanged();
        let statuses = fleet.statuses();
        let online = statuses.iter().filter(|(_, status)| status.link == Link::Online).count();
        assert_eq!((statuses.len(), online), (100, 99));
        assert!(matches!(fleet.status("007").unwrap().link, Link::Blocked(_)));
        assert_eq!(
            fleet.status("008").unwrap().firmware.as_deref(),
            Some("1.0"),
            "asked without a live status"
        );
        // Accepting the certificate or fixing the code means a new connection.
        fleet.insert("007", Script::new(true, []));
        fleet.remove("008");
        changes.changed().await.unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(fleet.status("007").unwrap().link, Link::Online);
        assert!(fleet.status("008").is_none() && fleet.printer("008").is_none());
    }
}
