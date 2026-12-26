//! Keeps a job from taking all memory of the computer.
//!
//! What a plate needs depends on its shapes, settings and number of layers together, so no limit on any of them alone is
//! enough. A [`Watch`] looks at what the whole process uses and stops the job through its usual way to be cancelled. The
//! caller then drops what was made and tells the user.

use std::fmt;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const GB: u64 = 1_000_000_000;
/// How often a watch looks, which takes about a microsecond.
const INTERVAL: Duration = Duration::from_millis(20);
/// Giving freed memory back can take some milliseconds, so it is not tried more often.
const BETWEEN_RELEASES: Duration = Duration::from_secs(1);
/// Large but honest jobs get this much on every computer that has twice as much.
const ENOUGH: u64 = 6 * GB;

/// How much memory the whole process may use, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Budget(u64);

impl Budget {
    pub const UNLIMITED: Self = Self(u64::MAX);

    pub fn new(bytes: u64) -> Self {
        Self(bytes)
    }

    pub fn bytes(self) -> u64 {
        self.0
    }

    /// Three fifths of the memory, or less if other programs need theirs. They can be asked to give some up, and the
    /// numbers are not exact, so that a certain part is always allowed.
    pub fn of_machine() -> Self {
        let Some((total, free)) = system::total_and_free() else { return Self::UNLIMITED };
        Self::of(total, system::used().unwrap_or(0).saturating_add(free))
    }

    /// `within_reach` is what the process has and could still get without pushing others out.
    fn of(total: u64, within_reach: u64) -> Self {
        let share = total / 5 * 3;
        Self(share.min(within_reach / 10 * 9).max(ENOUGH.min(total / 2)))
    }
}

/// A job needs more memory than it may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutOfMemory {
    pub budget: Budget,
    /// Bytes that the job would need at least, if it was stopped before it took them.
    pub foreseen: Option<u64>,
}

impl fmt::Display for OutOfMemory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let gb = |bytes: u64| bytes as f64 / GB as f64;
        let budget = gb(self.budget.0);
        match self.foreseen {
            Some(bytes) => write!(
                f,
                "This would take more than {:.1} GB of memory, and only {budget:.1} GB can be used here.",
                gb(bytes)
            ),
            None => write!(
                f,
                "This was stopped because it takes more than the {budget:.1} GB of memory that can be used here."
            ),
        }
    }
}

impl std::error::Error for OutOfMemory {}

/// Bytes that the process uses, with what the system has compressed or swapped out. `None` if the system does not tell.
pub fn used() -> Option<u64> {
    system::used()
}

/// Gives freed memory back, as far as the allocator does so on request.
pub(crate) fn release() {
    system::release();
}

/// How far the process may go. The allocator of macOS keeps most of what is freed, for blocks of about the same size. After a
/// job that needed much, the next one would never get to start if that counted in full. It cannot count for nothing
/// either, as not all of it fits what the next job needs.
struct Limit {
    budget: u64,
    /// The most with what the allocator keeps.
    whole: u64,
}

impl Limit {
    fn new(Budget(budget): Budget) -> Self {
        let used = system::used().unwrap_or(0);
        let kept = used.saturating_sub(system::in_use().unwrap_or(u64::MAX));
        if kept == 0 {
            return Self { budget, whole: budget };
        }
        let most = system::total_and_free().map_or(u64::MAX, |(total, _)| total / 10 * 9);
        let whole = used.max(budget).saturating_add(kept.min(budget / 4)).min(most);
        Self { budget, whole: whole.max(budget) }
    }

    fn is_exceeded(&self) -> bool {
        let Some(used) = system::used().filter(|used| *used > self.budget) else { return false };
        used > self.whole || system::in_use().is_none_or(|live| live > self.budget)
    }
}

struct Look {
    limit: Limit,
    released: Option<Instant>,
}

impl Look {
    /// Whether the limit is exceeded, even after giving back what was freed.
    fn finds_too_much(&mut self) -> bool {
        if !self.limit.is_exceeded() {
            return false;
        }
        if self.released.is_none_or(|at| at.elapsed() > BETWEEN_RELEASES) {
            release();
            self.released = Some(Instant::now());
        }
        self.limit.is_exceeded()
    }
}

/// Watches the memory of the process until it is dropped.
#[derive(Debug)]
pub struct Watch {
    budget: Budget,
    exceeded: Arc<OnceLock<OutOfMemory>>,
    /// Dropped to stop the thread.
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Watch {
    /// Calls `stop` once the process uses more than the budget. The job has to end soon after. It is not even to start if that
    /// is so already, or a quick one would be over before the thread of the watch gets its turn.
    pub fn new(budget: Budget, stop: impl FnOnce() + Send + 'static) -> Self {
        let exceeded = Arc::new(OnceLock::new());
        if budget == Budget::UNLIMITED {
            return Self { budget, exceeded, stop: None, thread: None };
        }
        let found = exceeded.clone();
        let stop = move || {
            let _ = found.set(OutOfMemory { budget, foreseen: None });
            tracing::warn!(budget = budget.0, used = system::used(), "too much memory");
            stop();
        };
        let mut look = Look { limit: Limit::new(budget), released: None };
        if look.finds_too_much() {
            stop();
            return Self { budget, exceeded, stop: None, thread: None };
        }
        let (sender, stopped) = channel::<()>();
        let watch = move || {
            while stopped.recv_timeout(INTERVAL) == Err(RecvTimeoutError::Timeout) {
                if look.finds_too_much() {
                    return stop();
                }
            }
        };
        let thread = std::thread::Builder::new().name("memory".into()).spawn(watch);
        let thread = thread.inspect_err(|error| tracing::error!(%error, "nothing watches the memory")).ok();
        Self { budget, exceeded, stop: Some(sender), thread }
    }

    pub fn budget(&self) -> Budget {
        self.budget
    }

    /// Stops the job before it takes the memory that it is going to need.
    pub(crate) fn foresee(&self, bytes: u64) {
        if bytes > self.budget.0 {
            let _ = self.exceeded.set(OutOfMemory { budget: self.budget, foreseen: Some(bytes) });
        }
    }

    /// Why the job was stopped, if it was because of its memory.
    pub fn exceeded(&self) -> Option<OutOfMemory> {
        self.exceeded.get().copied()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::ffi::c_void;
    use std::mem::{MaybeUninit, size_of};
    use std::ptr::null_mut;

    unsafe extern "C" {
        fn malloc_zone_pressure_relief(zone: *mut c_void, goal: usize) -> usize;
        fn malloc_zone_statistics(zone: *mut c_void, statistics: *mut libc::malloc_statistics_t);
    }

    /// The footprint, which the system goes by when it runs out of memory. What is resident leaves out compressed pages.
    pub fn used() -> Option<u64> {
        let mut usage = MaybeUninit::<libc::rusage_info_v0>::zeroed();
        // SAFETY: this version of the call fills in this struct, which is valid with zeros.
        unsafe {
            let id = libc::getpid();
            let result = libc::proc_pid_rusage(id, libc::RUSAGE_INFO_V0, usage.as_mut_ptr().cast());
            (result == 0).then(|| usage.assume_init().ri_phys_footprint)
        }
    }

    /// What was allocated and not freed. Takes about a millisecond.
    pub fn in_use() -> Option<u64> {
        let mut found = MaybeUninit::<libc::malloc_statistics_t>::zeroed();
        // SAFETY: no zone means all, and the struct is valid with zeros.
        let found = unsafe {
            malloc_zone_statistics(null_mut(), found.as_mut_ptr());
            found.assume_init()
        };
        Some(found.size_in_use as u64)
    }

    pub fn total_and_free() -> Option<(u64, u64)> {
        let mut total = 0_u64;
        let mut size = size_of::<u64>();
        let name = c"hw.memsize".as_ptr();
        // SAFETY: the value is a u64, and `size` says so.
        let result = unsafe { libc::sysctlbyname(name, (&raw mut total).cast(), &mut size, null_mut(), 0) };
        if result != 0 {
            return None;
        }
        let mut pages = MaybeUninit::<libc::vm_statistics64>::zeroed();
        let mut count = libc::HOST_VM_INFO64_COUNT;
        // SAFETY: `count` is the size of the struct, which is valid with zeros.
        #[allow(deprecated)] // In favour of another crate with the same function.
        let (result, page) = unsafe {
            let host = libc::mach_host_self();
            let info = pages.as_mut_ptr().cast();
            (
                libc::host_statistics64(host, libc::HOST_VM_INFO64, info, &mut count),
                libc::sysconf(libc::_SC_PAGESIZE),
            )
        };
        if result != 0 {
            return None;
        }
        // SAFETY: filled in above.
        let pages = unsafe { pages.assume_init() };
        // Copies of files can go at any time.
        let free = u64::from(pages.free_count)
            + u64::from(pages.external_page_count)
            + u64::from(pages.purgeable_count);
        Some((total, free * u64::try_from(page).ok()?))
    }

    pub fn release() {
        // SAFETY: no zone means all, and no goal as much as possible.
        unsafe { malloc_zone_pressure_relief(null_mut(), 0) };
    }
}

#[cfg(target_os = "linux")]
mod system {
    use std::fs::read_to_string;

    /// Fields such as `VmSwap:  12 kB`, added up.
    fn sum(text: &str, names: &[&str]) -> Option<u64> {
        let fields =
            text.lines().filter_map(|line| line.split_once(':')).filter(|(name, _)| names.contains(name));
        let numbers = fields.map(|(_, value)| value.split_whitespace().next()?.parse::<u64>().ok());
        numbers
            .collect::<Option<Vec<_>>>()
            .filter(|all| !all.is_empty())
            .map(|all| all.iter().sum::<u64>() * 1024)
    }

    pub fn used() -> Option<u64> {
        sum(&read_to_string("/proc/self/status").ok()?, &["RssAnon", "RssShmem", "VmSwap"])
    }

    pub fn total_and_free() -> Option<(u64, u64)> {
        let text = read_to_string("/proc/meminfo").ok()?;
        let (total, free) = (sum(&text, &["MemTotal"])?, sum(&text, &["MemAvailable"])?);
        // Containers may have less. Without a limit there is no number.
        let limit = |name| read_to_string(name).ok()?.trim().parse::<u64>().ok();
        let total = limit("/sys/fs/cgroup/memory.max").map_or(total, |most| most.min(total));
        Some((total, free))
    }

    /// Freed memory goes back early enough, or in `release`.
    pub fn in_use() -> Option<u64> {
        used()
    }

    pub fn release() {
        // SAFETY: may be called at any time.
        #[cfg(target_env = "gnu")]
        unsafe {
            libc::malloc_trim(0);
        }
    }
}

#[cfg(windows)]
mod system {
    use std::mem::size_of;

    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    /// What only this process has, in memory or in the page file.
    pub fn used() -> Option<u64> {
        let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let mut counters = PROCESS_MEMORY_COUNTERS_EX { cb: size, ..Default::default() };
        // SAFETY: the call takes either version of the struct and tells them apart by the size.
        let is_done =
            unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut counters).cast(), size) } != 0;
        is_done.then_some(counters.PrivateUsage as u64)
    }

    pub fn total_and_free() -> Option<(u64, u64)> {
        let mut status =
            MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        // SAFETY: the struct has its size in it.
        let is_done = unsafe { GlobalMemoryStatusEx(&mut status) } != 0;
        is_done.then_some((status.ullTotalPhys, status.ullAvailPhys))
    }

    /// Freed memory goes back early enough.
    pub fn in_use() -> Option<u64> {
        used()
    }

    /// The heap of the system gives large blocks back by itself.
    pub fn release() {}
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod system {
    pub fn used() -> Option<u64> {
        None
    }

    pub fn in_use() -> Option<u64> {
        None
    }

    pub fn total_and_free() -> Option<(u64, u64)> {
        None
    }

    pub fn release() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budgets_are_a_share_of_the_machine() {
        let budget = |total, reach| Budget::of(total * GB, reach * GB).0 / GB;
        assert_eq!(budget(64, 60), 38);
        assert_eq!(budget(20, 10), 9, "others need theirs");
        assert_eq!(budget(20, 2), 6, "enough for large jobs");
        assert_eq!(budget(8, 1), 4, "never more than half when there is little");
        assert!(Budget::of_machine().0 >= GB);
    }

    #[test]
    fn follows_the_memory_of_the_process() {
        const SIZE: usize = 100_000_000;
        let before = used().unwrap();
        let block = std::hint::black_box(vec![1_u8; SIZE]);
        let with = used().unwrap();
        assert!(with > before + SIZE as u64 / 2, "{before} {with}");
        let in_use = system::in_use().unwrap();
        drop(block);
        assert!(system::in_use().unwrap() < in_use - SIZE as u64 / 2);
    }

    #[test]
    fn what_was_freed_does_not_stop_the_next_job() {
        const SIZE: u64 = 200_000_000;
        drop(std::hint::black_box(vec![1_u8; SIZE as usize]));
        let used = used().unwrap();
        // On systems that take it back at once, the budget is not reached.
        assert!(!Limit::new(Budget((used - used / 10).max(SIZE / 2))).is_exceeded());
        let _block = std::hint::black_box(vec![1_u8; SIZE as usize]);
        assert!(Limit::new(Budget(SIZE / 2)).is_exceeded());
    }

    #[test]
    fn stops_what_takes_too_much() {
        let (sender, stopped) = channel();
        let watch = Watch::new(Budget::new(1), move || sender.send(()).unwrap());
        stopped.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(watch.exceeded(), Some(OutOfMemory { budget: Budget::new(1), foreseen: None }));
        let calm = Watch::new(Budget::new(u64::MAX - 1), || panic!("there is no need"));
        std::thread::sleep(3 * INTERVAL);
        assert_eq!(calm.exceeded(), None);
    }

    #[test]
    fn a_job_is_never_quicker_than_its_watch() {
        for _ in 0..50 {
            let (sender, stopped) = channel();
            let watch = Watch::new(Budget::new(1), move || sender.send(()).unwrap());
            assert!(stopped.try_recv().is_ok() && watch.exceeded().is_some());
        }
    }
}
