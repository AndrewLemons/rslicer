//! Runs either slicer on a case and measures it.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
#[cfg(unix)]
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::corpus::{Case, Corpus};

/// Cost and provenance of one cached run.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Run {
    pub args: Vec<String>,
    /// Fastest of the repeats, in seconds.
    pub wall: f64,
    /// Largest resident set of the repeats, in bytes.
    pub peak_rss: u64,
}

pub struct Runner<'a> {
    pub corpus: &'a Corpus,
    pub repeat: u32,
}

impl Runner<'_> {
    fn app(&self) -> PathBuf {
        self.corpus.root.join(".reference/app-2.5.4/OrcaSlicer.app/Contents/MacOS/OrcaSlicer")
    }

    /// The reference result, from the cache unless the command line changed.
    pub fn reference(&self, case: &Case, force: bool) -> Result<(Run, PathBuf)> {
        let dir = self.corpus.dir(case).join("reference");
        let inputs = self.corpus.reference_inputs(case)?;
        let gcode = dir.join("plate_1.gcode");
        if !force
            && gcode.is_file()
            && let Ok(run) = read_run(&dir)
            && run.args == inputs
        {
            return Ok((run, gcode));
        }
        self.convert_models(case)?;

        let mut args = self.common(&dir)?;
        if case.project {
            let project = self.export_project(case)?;
            args.extend(["--slice".into(), "0".into(), project.display().to_string()]);
        } else {
            args.extend(["--slice".into(), "0".into()]);
            args.extend(inputs.iter().cloned());
        }
        let run = self.repeat(&self.app(), &args, &dir, inputs)?;
        Ok((run, gcode))
    }

    fn common(&self, output: &Path) -> Result<Vec<String>> {
        let data = self.corpus.root.join(".reference/cases/.datadir");
        fs::create_dir_all(&data)?;
        let words = [
            "--datadir",
            &data.display().to_string(),
            "--debug",
            "1",
            "--outputdir",
            &output.display().to_string(),
        ];
        Ok(words.map(str::to_owned).to_vec())
    }

    fn convert_models(&self, case: &Case) -> Result<()> {
        for (source, target) in self.corpus.conversions(case) {
            if !target.is_file() {
                let models = target.parent().context("models directory")?;
                fs::create_dir_all(models)?;
                let mut convert = self.common(models)?;
                convert.extend(["--export-stl".into(), source.display().to_string()]);
                measure(&self.app(), &convert, models, "export.log")?;
                // The app picks the name: stl/obj_1_<object name>.stl.
                let name = source.file_name().unwrap_or_default().to_string_lossy();
                fs::rename(models.join(format!("stl/obj_1_{name}.stl")), &target)
                    .with_context(|| format!("the app did not convert {name}"))?;
            }
        }
        Ok(())
    }

    /// Lets the reference arrange the plate and save it as a project, with its settings and placement.
    pub fn export_project(&self, case: &Case) -> Result<PathBuf> {
        self.convert_models(case)?;
        let project = self.corpus.project_file(case);
        let dir = self.corpus.dir(case);
        fs::create_dir_all(&dir)?;
        let mut args = self.common(&dir)?;
        // Without --slice the app exports before arranging.
        args.extend(["--slice", "0", "--export-3mf", "project.3mf"].map(str::to_owned));
        args.extend(self.corpus.reference_inputs(case)?);
        measure(&self.app(), &args, &dir, "export.log")?;
        for entry in fs::read_dir(&dir)?.flatten() {
            if entry.path().extension().is_some_and(|e| e == "gcode") {
                fs::remove_file(entry.path())?;
            }
        }
        Ok(project)
    }

    pub fn rslicer(&self, binary: &Path, case: &Case) -> Result<(Run, PathBuf)> {
        let dir = self.corpus.dir(case).join("rslicer");
        let args = self.corpus.rslicer_args(case, &dir)?;
        let run = self.repeat(binary, &args, &dir, args.clone())?;
        Ok((run, dir.join("plate_1.gcode")))
    }

    fn repeat(&self, program: &Path, args: &[String], dir: &Path, key: Vec<String>) -> Result<Run> {
        if dir.exists() {
            fs::remove_dir_all(dir)?;
        }
        fs::create_dir_all(dir)?;
        let mut run = Run { args: key, wall: f64::INFINITY, peak_rss: 0 };
        for _ in 0..self.repeat.max(1) {
            let (wall, rss) = measure(program, args, dir, "log.txt")?;
            run.wall = run.wall.min(wall);
            run.peak_rss = run.peak_rss.max(rss);
        }
        if !dir.join("plate_1.gcode").is_file() {
            bail!("no plate_1.gcode in {}", dir.display());
        }
        if dir.join("plate_2.gcode").is_file() {
            bail!("the case spills over to a second plate");
        }
        fs::write(dir.join("run.json"), serde_json::to_string_pretty(&run)?)?;
        Ok(run)
    }
}

pub fn read_run(dir: &Path) -> Result<Run> {
    Ok(serde_json::from_str(&fs::read_to_string(dir.join("run.json"))?)?)
}

/// Longest a single run may take before it counts as hung.
const TIMEOUT: Duration = Duration::from_secs(90);

/// Runs to completion; returns wall seconds and peak resident bytes.
///
/// The reference sometimes deadlocks at start on a busy machine: Thread.cpp::name_tbb_thread_pool_threads_set_locale
/// waits until every TBB worker has shown up, which TBB does not promise. Hence the timeout and the retries.
fn measure(program: &Path, args: &[String], dir: &Path, log: &str) -> Result<(f64, u64)> {
    for _ in 0..4 {
        if let Some(cost) = measure_once(program, args, dir, log)? {
            return Ok(cost);
        }
    }
    bail!("hung for {} s, four times", TIMEOUT.as_secs())
}

/// How a process ended.
struct End {
    /// Bytes, or 0 where the system does not tell.
    peak_rss: u64,
    /// What went wrong, if anything did.
    failure: Option<String>,
}

/// None when the run timed out.
fn measure_once(program: &Path, args: &[String], dir: &Path, log: &str) -> Result<Option<(f64, u64)>> {
    let log = dir.join(log);
    let file = File::create(&log)?;
    let start = Instant::now();
    let child = Command::new(program)
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(file.try_clone()?)
        .stderr(file)
        .spawn()
        .with_context(|| format!("starting {}", program.display()))?;
    let Some(end) = wait(child)? else { return Ok(None) };
    let wall = start.elapsed().as_secs_f64();
    if let Some(how) = end.failure {
        let text = fs::read_to_string(&log).unwrap_or_default();
        let tail: Vec<&str> = text.lines().rev().filter(|l| !l.trim().is_empty()).take(4).collect();
        bail!("{how}: {}", tail.into_iter().rev().collect::<Vec<_>>().join(" | "));
    }
    Ok(Some((wall, end.peak_rss)))
}

/// Waits for a process, and ends it after [`TIMEOUT`]: then there is no result.
#[cfg(unix)]
fn wait(child: Child) -> Result<Option<End>> {
    let pid = child.id() as libc::pid_t;
    let (finished, watch) = mpsc::channel::<()>();
    let watchdog = thread::spawn(move || {
        let hung = watch.recv_timeout(TIMEOUT) == Err(RecvTimeoutError::Timeout);
        if hung {
            // SAFETY: the child is not reaped until wait4 returns, so the pid is still ours.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        hung
    });
    let mut status = 0;
    // SAFETY: an all-zero rusage is valid, and wait4 only writes to the two out-pointers.
    let usage = unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        if libc::wait4(pid, &mut status, 0, &mut usage) < 0 {
            return Err(std::io::Error::last_os_error()).context("wait4");
        }
        usage
    };
    drop(finished);
    if watchdog.join().unwrap_or(false) {
        return Ok(None);
    }
    let failure = (status != 0).then(|| {
        if libc::WIFSIGNALED(status) {
            format!("signal {}", libc::WTERMSIG(status))
        } else {
            format!("exit code {}", libc::WEXITSTATUS(status) as i8)
        }
    });
    // macOS reports bytes, Linux kilobytes.
    let unit = if cfg!(target_os = "macos") { 1 } else { 1024 };
    Ok(Some(End { peak_rss: usage.ru_maxrss as u64 * unit, failure }))
}

/// Waits for a process, and ends it after [`TIMEOUT`]: then there is no result.
#[cfg(not(unix))]
fn wait(mut child: Child) -> Result<Option<End>> {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            let failure = (!status.success()).then(|| status.to_string());
            return Ok(Some(End { peak_rss: 0, failure }));
        }
        if start.elapsed() > TIMEOUT {
            child.kill()?;
            child.wait()?;
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(5));
    }
}
