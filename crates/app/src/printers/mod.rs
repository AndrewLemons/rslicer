//! The user's printers on the network. [`Printers`] is used from the interface's thread and never blocks it: everything
//! that waits for a printer runs on a runtime of its own, which does not exist before the first printer is needed.

pub(crate) mod camera;
pub mod pretend;
pub mod spools;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use rslicer_device::discovery::{self, Found};
use rslicer_device::{
    Activity, Command, Credentials, Device, DeviceInfo, Error, FilamentSlot, Fleet, HostKind, Job, JobId,
    JobState, Link, PrintId, Printer, PrinterConfig, PrinterStatus, QueuedJob, Secret, SecretKind,
    SecretStore, Storage, UploadQueue, login,
};
use tokio::runtime::Runtime;
use tokio::task::AbortHandle;

pub use camera::{Picture, Sight};

use crate::state::prefs::{Sent, is_same_file};
use crate::state::watching::PrintLines;
use crate::state::workspace::Parcel;

/// The slowest makers announce their printers every five seconds.
const SEARCH: Duration = Duration::from_secs(12);
/// For this long an order counts as done although the printer has not confirmed it. Bambu printers take up to four seconds.
const FAITH: Duration = Duration::from_secs(7);
/// How often the interface follows what printers report, while they are on show and while they are not.
const PACE: [Duration; 2] = [Duration::from_millis(250), Duration::from_secs(2)];

/// The way to the printers. Tests and screenshots use [`pretend::Pretend`], which has no network.
#[async_trait]
pub trait Network: Send + Sync {
    fn connect(&self, config: &PrinterConfig, credentials: Credentials) -> Result<Arc<dyn Printer>, Error>;
    /// Reports printers that announce themselves until the search is over.
    async fn search(&self, report: &(dyn Fn(Found) + Send + Sync));
}

/// The real one.
pub struct Lan;

#[async_trait]
impl Network for Lan {
    fn connect(&self, config: &PrinterConfig, credentials: Credentials) -> Result<Arc<dyn Printer>, Error> {
        rslicer_device::connect(config, credentials)
    }

    async fn search(&self, report: &(dyn Fn(Found) + Send + Sync)) {
        let mut scan = discovery::scan(SEARCH);
        while let Some(found) = scan.next().await {
            report(found);
        }
    }
}

/// Something that happened, for the shell to act on.
pub enum Event {
    /// A new or changed connection works and is to be stored.
    Connected(Box<PrinterConfig>, DeviceInfo),
    /// The login in this printer's address is in the system's store now, and gone from the address.
    LoginMoved(Box<PrinterConfig>),
    /// The credentials are not in the system's store, so they are asked for again next time.
    NotKept(Arc<Error>),
    /// An order was refused.
    Refused(String, Arc<Error>),
    Uploaded(QueuedJob),
    /// A print that was sent is being printed. This is what can be skipped of it.
    Began(String, Sent),
    /// Nothing is being printed.
    Rests(String),
}

enum Inner {
    Found(u64, Found),
    Searched(u64),
    Tried(u64, Result<Tried, Error>),
    LoggedIn(u64, Result<(String, Secret), Error>),
    OpenPage(String),
    Unusable(String, Error),
    Storages(String, Vec<Storage>),
    Event(Event),
}

enum Tried {
    Works(Box<PrinterConfig>, DeviceInfo, Arc<dyn Printer>),
    /// There are several printers behind the address.
    Choose(Vec<Device>),
}

/// Trying out a connection that the user is setting up.
#[derive(Default)]
pub struct Attempt {
    number: u64,
    pub state: AttemptState,
    task: Option<AbortHandle>,
    /// User name and key that a login brought, to be taken over into the form.
    pub login: Option<(String, Secret)>,
}

#[derive(Default)]
pub enum AttemptState {
    #[default]
    None,
    Trying,
    Refused(Arc<Error>),
    Choose(Vec<Device>),
}

#[derive(Default)]
pub struct Search {
    number: u64,
    pub is_running: bool,
    pub found: Vec<Found>,
    task: Option<AbortHandle>,
}

struct Wish {
    printer: String,
    command: Command,
    since: Instant,
}

struct Running {
    runtime: Runtime,
    fleet: Arc<Fleet>,
    queue: Arc<UploadQueue>,
}

pub struct Printers {
    network: Arc<dyn Network>,
    secrets: Arc<dyn SecretStore>,
    wake: Arc<dyn Fn() + Send + Sync>,
    running: OnceLock<Running>,
    /// Whether anything about printers is on the screen.
    is_shown: Arc<AtomicBool>,
    /// What each printer was connected with, and the task that does it.
    known: HashMap<String, (PrinterConfig, Option<AbortHandle>)>,
    unusable: HashMap<String, Arc<Error>>,
    storages: HashMap<String, Vec<Storage>>,
    wishes: Vec<Wish>,
    pub attempt: Attempt,
    pub search: Search,
    camera: camera::Camera,
    /// Of files that did not arrive yet, and of those that may be sent again.
    loads: HashMap<JobId, Parcel>,
    /// By printer, what it was told to print last.
    last: HashMap<String, Parcel>,
    /// The same as long as it is not reported yet.
    started: HashMap<String, Sent>,
    /// When each printer last answered.
    seen: HashMap<String, chrono::DateTime<chrono::Local>>,
    reported: HashSet<JobId>,
    /// Printers whose login is being moved out of the address.
    moving: HashSet<String>,
    inbox: (Sender<Inner>, Receiver<Inner>),
    numbers: u64,
}

/// What is in the places of the spools that the user chose for a print.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Chosen {
    Same,
    Other,
    /// Without a connection nobody knows.
    Unknown,
}

impl Printers {
    /// `wake` asks for a redraw and may be called from any thread.
    pub fn new(
        network: Arc<dyn Network>,
        secrets: Arc<dyn SecretStore>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self {
            seen: HashMap::new(),
            network,
            secrets,
            wake: Arc::new(wake),
            running: OnceLock::new(),
            is_shown: Arc::default(),
            known: HashMap::new(),
            unusable: HashMap::new(),
            storages: HashMap::new(),
            wishes: Vec::new(),
            attempt: Attempt::default(),
            search: Search::default(),
            camera: camera::Camera::default(),
            loads: HashMap::new(),
            last: HashMap::new(),
            started: HashMap::new(),
            reported: HashSet::new(),
            moving: HashSet::new(),
            inbox: channel(),
            numbers: 0,
        }
    }

    fn running(&self) -> &Running {
        self.running.get_or_init(|| {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .thread_name("printers")
                .enable_all()
                .build()
                .expect("the system can start a thread");
            let (fleet, queue) = (Arc::new(Fleet::new()), Arc::new(UploadQueue::new()));
            let (mut statuses, mut jobs) = (fleet.changes(), queue.changes());
            let (wake, is_shown) = (self.wake.clone(), self.is_shown.clone());
            runtime.spawn(async move {
                loop {
                    let is_alive = tokio::select! {
                        change = statuses.changed() => change.is_ok(),
                        change = jobs.changed() => change.is_ok(),
                    };
                    if !is_alive {
                        return;
                    }
                    wake();
                    tokio::time::sleep(PACE[usize::from(!is_shown.load(Ordering::Relaxed))]).await;
                }
            });
            Running { runtime, fleet, queue }
        })
    }

    /// A way for tasks to report to this thread.
    fn post(&self) -> impl Fn(Inner) + Send + Sync + Clone + 'static {
        let (sender, wake) = (self.inbox.0.clone(), self.wake.clone());
        move |message| {
            _ = sender.send(message);
            wake();
        }
    }

    fn number(&mut self) -> u64 {
        self.numbers += 1;
        self.numbers
    }

    // ---- Connections ----

    /// Connects to the user's printers and drops those that are gone. Nothing happens on the network before the first call,
    /// which comes when the user first looks at printers.
    pub fn follow(&mut self, configs: &[PrinterConfig]) {
        let gone: Vec<String> =
            self.known.keys().filter(|id| !configs.iter().any(|c| c.id == **id)).cloned().collect();
        for id in gone {
            self.disconnect(&id);
        }
        for config in configs {
            if self.known.get(&config.id).is_none_or(|(known, _)| known != config) {
                self.reconnect(config);
            }
        }
    }

    /// Earlier versions kept logins that were typed as part of an address in the preferences, which are plain text. This moves
    /// them to the system's store; the address stays as it is until that has worked.
    pub fn move_logins(&mut self, configs: &[PrinterConfig]) {
        for config in configs {
            if !config.address.contains('@') || self.moving.contains(&config.id) {
                continue;
            }
            self.moving.insert(config.id.clone());
            let (mut config, mut credentials) = (config.clone(), Credentials::default());
            let before = config.address.clone();
            // The one in the address is the one that was used.
            config.user.clear();
            if config.split_login(&mut credentials).is_err() || config.address == before {
                continue;
            }
            let (secrets, post) = (self.secrets.clone(), self.post());
            self.running().runtime.spawn(async move {
                match secrets.set(&config.id, SecretKind::Password, &credentials.password).await {
                    Ok(()) => post(Inner::Event(Event::LoginMoved(Box::new(config)))),
                    Err(error) => tracing::warn!(%error, "could not move the login of a printer"),
                }
            });
        }
    }

    /// Notes that details of a printer were filled in that do not change its connection.
    pub fn adopt(&mut self, config: &PrinterConfig) {
        if let Some((known, _)) = self.known.get_mut(&config.id) {
            known.clone_from(config);
        }
    }

    fn disconnect(&mut self, id: &str) {
        if let Some((_, Some(task))) = self.known.remove(id) {
            task.abort();
        }
        self.unusable.remove(id);
        self.storages.remove(id);
        if let Some(running) = self.running.get() {
            running.fleet.remove(id);
        }
    }

    /// Starts over with a printer, for example after an error that only the user could solve.
    pub fn reconnect(&mut self, config: &PrinterConfig) {
        self.disconnect(&config.id);
        let (network, secrets, post) = (self.network.clone(), self.secrets.clone(), self.post());
        let Running { runtime, fleet, .. } = self.running();
        let (fleet, own) = (fleet.clone(), config.clone());
        let task = runtime.spawn(async move {
            let open = async {
                let credentials = Credentials::load(&*secrets, &own.id).await?;
                network.connect(&own, credentials)
            };
            match open.await {
                Ok(printer) => fleet.insert(own.id, printer),
                Err(error) => post(Inner::Unusable(own.id, error)),
            }
        });
        self.known.insert(config.id.clone(), (config.clone(), Some(task.abort_handle())));
    }

    /// Forgets a printer together with its credentials.
    pub fn forget(&mut self, id: &str) {
        self.disconnect(id);
        self.last.remove(id);
        let (secrets, id) = (self.secrets.clone(), id.to_owned());
        self.running().runtime.spawn(async move {
            if let Err(error) = Credentials::default().save(&*secrets, &id).await {
                tracing::warn!(%error, "could not delete the credentials of a printer");
            }
        });
    }

    /// Whether a connection was opened, or at least tried.
    pub fn is_followed(&self, id: &str) -> bool {
        self.known.contains_key(id)
    }

    pub fn status(&self, id: &str) -> Option<Arc<PrinterStatus>> {
        self.running.get()?.fleet.status(id)
    }

    pub fn printer(&self, id: &str) -> Option<Arc<dyn Printer>> {
        self.running.get()?.fleet.printer(id)
    }

    /// Why there is no connection at all, for example a certificate file that is gone.
    pub fn unusable(&self, id: &str) -> Option<&Arc<Error>> {
        self.unusable.get(id)
    }

    /// Where files can go on a printer. Empty until it has answered, and if there is no choice.
    pub fn storages(&mut self, id: &str) -> &[Storage] {
        if !self.storages.contains_key(id)
            && let Some(printer) = self.printer(id).filter(|p| p.capabilities().storages)
        {
            self.storages.insert(id.to_owned(), Vec::new());
            let (post, id) = (self.post(), id.to_owned());
            self.running().runtime.spawn(async move {
                match printer.storages().await {
                    Ok(storages) => post(Inner::Storages(id, storages)),
                    Err(error) => tracing::debug!(%error, "could not list the storages of a printer"),
                }
            });
        }
        self.storages.get(id).map_or(&[], Vec::as_slice)
    }

    // ---- Adding ----

    pub fn start_search(&mut self) {
        self.stop_search();
        let number = self.number();
        let (network, post) = (self.network.clone(), self.post());
        let task = self.running().runtime.spawn(async move {
            network.search(&|found| post(Inner::Found(number, found))).await;
            post(Inner::Searched(number));
        });
        self.search = Search { number, is_running: true, found: Vec::new(), task: Some(task.abort_handle()) };
    }

    pub fn stop_search(&mut self) {
        if let Some(task) = std::mem::take(&mut self.search).task {
            task.abort();
        }
    }

    /// Tests a connection and stores its credentials if it works. Empty credentials stand for those that are stored
    /// already.
    pub fn attempt(&mut self, mut config: PrinterConfig, mut given: Credentials) {
        self.stop_attempt();
        if let Err(error) = config.split_login(&mut given) {
            self.attempt.state = AttemptState::Refused(error.into());
            return;
        }
        let number = self.number();
        let (network, secrets, post) = (self.network.clone(), self.secrets.clone(), self.post());
        // What is stored was given for one printer and must not be shown to another.
        let is_same = self.known.get(&config.id).is_some_and(|(known, _)| is_same_printer(known, &config));
        let task = self.running().runtime.spawn(async move {
            let test = async {
                let stored = match is_same {
                    true => Credentials::load(&*secrets, &config.id).await.unwrap_or_default(),
                    false => Credentials::default(),
                };
                let either = |given: Secret, stored: Secret| if given.is_empty() { stored } else { given };
                let credentials = Credentials {
                    api_key: either(given.api_key, stored.api_key),
                    password: either(given.password, stored.password),
                    access_code: either(given.access_code, stored.access_code),
                };
                let printer = network.connect(&config, credentials.clone())?;
                if printer.capabilities().devices && config.device.is_empty() {
                    let devices = printer.devices().await?;
                    if devices.len() > 1 {
                        return Ok(Tried::Choose(devices));
                    }
                }
                let info = printer.test().await?;
                if let Err(error) = credentials.save(&*secrets, &config.id).await {
                    post(Inner::Event(Event::NotKept(error.into())));
                }
                Ok(Tried::Works(Box::new(config), info, printer))
            };
            let result = test.await;
            post(Inner::Tried(number, result));
        });
        let task = Some(task.abort_handle());
        self.attempt = Attempt { number, state: AttemptState::Trying, task, login: None };
    }

    /// Obtains a key that the user cannot type in, see [`login`].
    pub fn log_in(&mut self, config: PrinterConfig) {
        self.stop_attempt();
        let number = self.number();
        let post = self.post();
        let task = self.running().runtime.spawn(async move {
            let result = match config.kind {
                HostKind::UltiMaker => login::ultimaker_request(&config).await,
                HostKind::ThreeDPrinterOs => match login::threedprinteros(&config).await {
                    Ok(login) => {
                        post(Inner::OpenPage(login.url.clone()));
                        login.finish().await
                    }
                    Err(error) => Err(error),
                },
                _ => Err(Error::Unsupported("logging in")),
            };
            post(Inner::LoggedIn(number, result));
        });
        let task = Some(task.abort_handle());
        self.attempt = Attempt { number, state: AttemptState::Trying, task, login: None };
    }

    pub fn stop_attempt(&mut self) {
        if let Some(task) = std::mem::take(&mut self.attempt).task {
            task.abort();
        }
    }

    // ---- Orders ----

    /// Sends an order. The printer's status tells when it was carried out; until then see [`Printers::wished`].
    pub fn command(&mut self, id: &str, command: Command) {
        self.command_on(id, None, command);
    }

    /// The same for something that was decided about a certain print. It does not reach the next one.
    pub fn command_on(&mut self, id: &str, print: Option<PrintId>, command: Command) {
        let Some(printer) = self.printer(id) else { return };
        let same = |wish: &Wish| {
            wish.printer == id && std::mem::discriminant(&wish.command) == std::mem::discriminant(&command)
        };
        self.wishes.retain(|wish| !same(wish));
        self.wishes.push(Wish { printer: id.into(), command: command.clone(), since: Instant::now() });
        let (post, id) = (self.post(), id.to_owned());
        self.running().runtime.spawn(async move {
            let result = match print {
                Some(print) => printer.command_on(&print, command).await,
                None => printer.command(command).await,
            };
            if let Err(error) = result {
                post(Inner::Event(Event::Refused(id, error.into())));
            }
        });
    }

    /// What was ordered a moment ago and may not be in the status yet.
    pub fn wished<T>(&self, id: &str, pick: impl Fn(&Command) -> Option<T>) -> Option<T> {
        let fresh = self.wishes.iter().filter(|w| w.printer == id && w.since.elapsed() < FAITH);
        fresh.rev().find_map(|wish| pick(&wish.command))
    }

    // ---- Files ----

    /// Queues a file for a printer. Returns whether there is a connection to it.
    pub fn send(&mut self, parcel: Parcel) -> bool {
        let Some(printer) = self.printer(&parcel.printer) else { return false };
        let running = self.running();
        let _guard = running.runtime.enter();
        let job = running.queue.add(parcel.printer.clone(), printer, parcel.job.clone());
        self.loads.insert(job, parcel);
        true
    }

    /// Whether the spools that the user chose for this print are still in the printer.
    pub fn spools_for(&self, job: &QueuedJob) -> Chosen {
        self.loads.get(&job.id).map_or(Chosen::Same, |parcel| self.spools_of(parcel))
    }

    fn spools_of(&self, parcel: &Parcel) -> Chosen {
        if parcel.spools.is_empty() {
            return Chosen::Same;
        }
        let Some(status) = self.status(&parcel.printer).filter(|status| status.link == Link::Online) else {
            return Chosen::Unknown;
        };
        let now = spools::spools(&status);
        let look = |f: &FilamentSlot| {
            (f.loaded, f.material.clone(), f.brand.clone(), f.preset_id.clone(), f.colors.clone())
        };
        let is_same = parcel.spools.iter().all(|then| {
            let now = now.iter().find(|spool| spool.id == then.id);
            now.is_some_and(|now| look(&now.filament) == look(&then.filament))
        });
        if is_same { Chosen::Same } else { Chosen::Other }
    }

    /// What was printed there last from here: its name on the printer, and whether its spools are still in it.
    pub fn last_print(&self, id: &str) -> Option<(&str, Chosen)> {
        let parcel = self.last.get(id)?;
        Some((&parcel.job.remote_name, self.spools_of(parcel)))
    }

    /// What was printed there last, as it looked on the plate.
    pub fn last_picture(&self, id: &str) -> Option<(&str, &Arc<image::RgbaImage>)> {
        let parcel = self.last.get(id)?;
        Some((&parcel.job.remote_name, parcel.picture.as_ref()?))
    }

    /// The lines of what is being printed, if it was sliced here and is not gone since. `job` is what the printer calls it.
    pub fn lines(&self, id: &str, job: &str) -> Option<&PrintLines> {
        self.last.get(id).filter(|parcel| is_same_file(&parcel.job.remote_name, job))?.lines.as_ref()
    }

    pub fn last_seen(&self, id: &str) -> Option<chrono::DateTime<chrono::Local>> {
        self.seen.get(id).copied()
    }

    /// To send it once more. `None` if it would be printed from other spools than the user chose.
    pub fn last_parcel(&self, id: &str) -> Option<Parcel> {
        self.last.get(id).filter(|parcel| self.spools_of(parcel) == Chosen::Same).cloned()
    }

    pub fn jobs(&self) -> Vec<QueuedJob> {
        self.running.get().map(|running| running.queue.jobs()).unwrap_or_default()
    }

    /// Whether a file has not arrived yet.
    pub fn is_sending(&self) -> bool {
        self.jobs().iter().any(|job| !job.state.is_over())
    }

    /// Sends a file again, unless it would now be printed from other spools than the user chose.
    pub fn retry(&mut self, job: JobId) {
        let is_safe = |job: &QueuedJob| self.spools_for(job) == Chosen::Same;
        if !self.jobs().iter().find(|known| known.id == job).is_some_and(is_safe) {
            return;
        }
        self.reported.remove(&job);
        let running = self.running();
        let _guard = running.runtime.enter();
        running.queue.retry(job);
    }

    pub fn cancel(&self, job: JobId) {
        if let Some(running) = self.running.get() {
            running.queue.cancel(job);
        }
    }

    /// Forgets a job that is over, with the file that was made for it.
    pub fn forget_job(&mut self, job: JobId) {
        if let Some(running) = self.running.get() {
            running.queue.remove(job);
            self.loads.remove(&job);
            self.reported.remove(&job);
        }
    }

    // ---- The camera ----

    /// The latest picture of a printer's camera. Pictures come for as long as somebody asks for them.
    pub fn camera(&mut self, id: &str) -> Sight {
        let Some(printer) = self.printer(id) else { return Sight::default() };
        let runtime = self.running().runtime.handle().clone();
        self.camera.look(id, &runtime, printer, self.wake.clone())
    }

    // ---- Every frame ----

    /// Takes in what happened. `is_shown` says whether anything about printers is on the screen.
    pub fn poll(&mut self, is_shown: bool) -> Vec<Event> {
        self.is_shown.store(is_shown, Ordering::Relaxed);
        self.camera.rest();
        self.wishes.retain(|wish| wish.since.elapsed() < FAITH);
        let mut events = Vec::new();
        while let Ok(message) = self.inbox.1.try_recv() {
            match message {
                Inner::Found(number, found) if number == self.search.number => self.search.found.push(found),
                Inner::Searched(number) if number == self.search.number => self.search.is_running = false,
                Inner::Tried(number, result) if number == self.attempt.number => match result {
                    Ok(Tried::Works(config, info, printer)) => {
                        self.attempt = Attempt::default();
                        self.disconnect(&config.id);
                        let running = self.running();
                        let _guard = running.runtime.enter();
                        running.fleet.insert(config.id.clone(), printer);
                        self.known.insert(config.id.clone(), ((*config).clone(), None));
                        events.push(Event::Connected(config, info));
                    }
                    Ok(Tried::Choose(devices)) => self.attempt.state = AttemptState::Choose(devices),
                    Err(error) => self.attempt.state = AttemptState::Refused(error.into()),
                },
                Inner::LoggedIn(number, result) if number == self.attempt.number => match result {
                    Ok(login) => self.attempt = Attempt { login: Some(login), ..Attempt::default() },
                    Err(error) => self.attempt.state = AttemptState::Refused(error.into()),
                },
                // What was given up in the meantime.
                Inner::Found(..) | Inner::Searched(_) | Inner::Tried(..) | Inner::LoggedIn(..) => {}
                Inner::OpenPage(url) => open_page(&url),
                Inner::Unusable(id, error) => _ = self.unusable.insert(id, error.into()),
                Inner::Storages(id, storages) => _ = self.storages.insert(id, storages),
                Inner::Event(event) => {
                    if let Event::Refused(id, _) = &event {
                        self.wishes.retain(|wish| wish.printer != *id);
                    }
                    events.push(event);
                }
            }
        }
        for job in self.jobs() {
            if job.state.is_over() && self.reported.insert(job.id) {
                // A failed job may be tried again and needs its file.
                if !matches!(job.state, JobState::Failed(_)) {
                    let parcel = self.loads.remove(&job.id);
                    if let JobState::Done(uploaded) = &job.state
                        && uploaded.started
                    {
                        // Without anything to skip, what is known about the print before is outdated all the same.
                        let sent = parcel.as_ref().and_then(|parcel| parcel.sent.clone());
                        self.started.insert(job.printer.clone(), sent.unwrap_or_default());
                        self.last.extend(parcel.map(|parcel| (job.printer.clone(), parcel)));
                    }
                    self.forget_job(job.id);
                }
                events.push(Event::Uploaded(job));
            }
        }
        self.follow_prints(&mut events);
        events
    }

    /// Finds out under which name of its own a printer runs what it was sent.
    fn follow_prints(&mut self, events: &mut Vec<Event>) {
        let ids: Vec<String> = self.known.keys().cloned().collect();
        for id in ids {
            let Some(status) = self.status(&id).filter(|status| status.link == Link::Online) else {
                continue;
            };
            self.seen.insert(id.clone(), chrono::Local::now());
            match status.job.as_ref().filter(|_| status.activity.is_busy()) {
                Some(Job { name, id: Some(print), .. }) => {
                    if let Some(sent) = self.started.remove(&id)
                        && sent.is_of(name)
                    {
                        events.push(Event::Began(id, Sent { print: print.text.clone(), ..sent }));
                    }
                }
                None if status.activity != Activity::Unknown => {
                    // A printer that was just told to print may not have begun.
                    if !self.started.contains_key(&id)
                        && let Some(lines) = self.last.get_mut(&id).and_then(|parcel| parcel.lines.as_mut())
                    {
                        lines.let_go();
                    }
                    events.push(Event::Rests(id));
                }
                _ => {}
            }
        }
    }

    /// Whether the connection to a camera is open.
    pub fn is_watching(&self) -> bool {
        self.camera.is_open()
    }

    /// How long until there is something new to show that nobody wakes for.
    pub fn refresh_after(&self) -> Option<Duration> {
        let is_sending = self.jobs().iter().any(|job| matches!(job.state, JobState::Sending));
        if is_sending {
            return Some(Duration::from_millis(100));
        }
        (!self.wishes.is_empty()).then_some(Duration::from_millis(500))
    }
}

/// Whether what is stored for `known` may be sent to `now`: to the same address, or to whoever proves to be the printer
/// that was trusted before.
pub fn is_same_printer(known: &PrinterConfig, now: &PrinterConfig) -> bool {
    let place = |config: &PrinterConfig| {
        let address = config.address.trim().trim_end_matches('/').to_lowercase();
        match address.split_once("://") {
            Some((scheme, rest)) => (scheme.to_owned(), rest.rsplit('@').next().unwrap_or(rest).to_owned()),
            None => (String::new(), address.rsplit('@').next().unwrap_or(&address).to_owned()),
        }
    };
    let is_proven = !known.trust.pins.is_empty() && known.trust.pins == now.trust.pins;
    place(known) == place(now) || is_proven && known.kind == HostKind::BambuLan
}

/// Opens a page in the user's browser.
pub fn open_page(url: &str) {
    // Only what a browser is for, whatever a printer or service says.
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return;
    }
    #[cfg(target_os = "macos")]
    let command = std::process::Command::new("open").arg(url).spawn();
    #[cfg(windows)]
    let command = std::process::Command::new("explorer").arg(url).spawn();
    #[cfg(not(any(target_os = "macos", windows)))]
    let command = std::process::Command::new("xdg-open").arg(url).spawn();
    if let Err(error) = command {
        tracing::warn!(%error, "could not open the browser");
    }
}
