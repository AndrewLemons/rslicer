//! `cargo parity`: slices a corpus with OrcaSlicer and rslicer and scores how alike the prints are.

mod bridges;
mod cooling;
mod corpus;
mod gcode;
mod holding;
mod overlay;
mod raster;
mod runner;
mod safety;
mod score;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use rayon::prelude::*;

use corpus::{Case, Corpus};
use gcode::Print;
use runner::{Run, Runner, read_run};
use score::{Report, Status};

#[derive(Parser)]
#[command(name = "cargo parity", about = "Scores rslicer against OrcaSlicer 2.5.4; see docs/PARITY.md")]
struct Cli {
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// List the corpus, easiest cases first.
    List { filter: Option<String> },
    /// Slice with the official app and cache the results.
    Reference {
        filter: Option<String>,
        /// Slice again even when cached.
        #[arg(long)]
        force: bool,
        /// Runs per case; the fastest counts.
        #[arg(long, default_value_t = 3)]
        repeat: u32,
    },
    /// Save the arranged plate of a case as project.3mf in its directory and print the path.
    Project { case: String },
    /// Slice with rslicer, score against the reference and print a summary.
    Run {
        filter: Option<String>,
        #[arg(long, default_value_t = 1)]
        repeat: u32,
        /// Use this rslicer instead of building target/fast/rslicer.
        #[arg(long)]
        bin: Option<PathBuf>,
        /// Measure both slicers now, best of five, instead of using the cached cost of the reference.
        #[arg(long)]
        bench: bool,
        /// Print every row of every case.
        #[arg(long, short)]
        verbose: bool,
    },
    /// Print all rows of one case from its last run, with the worst places.
    Show { case: String },
    /// Print the first textual differences of a case, with layer and feature. An aid, not a verdict.
    Diff {
        case: String,
        #[arg(long, short = 'n', default_value_t = 10)]
        count: usize,
    },
    /// Draw a layer of a case as PNG and SVG: grey both, red reference only, blue rslicer only.
    Overlay {
        case: String,
        /// Layer index from 0; by default the one that overlaps least.
        #[arg(long, short)]
        layer: Option<usize>,
        /// Only this feature, such as "Outer wall".
        #[arg(long, short)]
        feature: Option<String>,
        /// Draw only the reference, coloured by feature. Implied when rslicer has not run.
        #[arg(long)]
        reference_only: bool,
        /// Pixels per mm.
        #[arg(long, default_value_t = 20.0)]
        scale: f64,
        /// Output path without extension; by default overlay-<layer> in the case directory.
        #[arg(long, short)]
        output: Option<PathBuf>,
    },
    /// Run any G-code files on a pretend printer and list what would damage a real one.
    Check { files: Vec<PathBuf> },
    /// Score any two G-code files.
    Compare { reference: PathBuf, candidate: PathBuf },
}

fn main() -> Result<ExitCode> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize()?;
    let corpus = Corpus::load(&root)?;
    match Cli::parse().command {
        Action::List { filter } => {
            for case in corpus.select(filter.as_deref())? {
                println!("{:<28} {:<42} {}", case.name, corpus.printer(case).machine, case.tags.join(" "));
            }
        }
        Action::Reference { filter, force, repeat } => {
            return reference(&corpus, filter.as_deref(), force, repeat);
        }
        Action::Run { filter, repeat, bin, bench, verbose } => {
            let repeat = if bench { 5 } else { repeat };
            return run(&corpus, filter.as_deref(), repeat, bin, bench, verbose);
        }
        Action::Project { case } => {
            let runner = Runner { corpus: &corpus, repeat: 1 };
            println!("{}", runner.export_project(one(&corpus, &case)?)?.display());
        }
        Action::Show { case } => {
            let case = one(&corpus, &case)?;
            print_report(&score_cached(&corpus, case)?);
            let dir = corpus.dir(case);
            if let (Ok(a), Ok(b)) = (read_run(&dir.join("reference")), read_run(&dir.join("rslicer"))) {
                println!("  Cost: {}", cost(&a, &b));
            }
        }
        Action::Diff { case, count } => {
            let dir = corpus.dir(one(&corpus, &case)?);
            let a = read_text(&dir.join("reference/plate_1.gcode"))?;
            let b = read_text(&dir.join("rslicer/plate_1.gcode"))?;
            text_diff(&a, &b, count);
        }
        Action::Overlay { case, layer, feature, reference_only, scale, output } => {
            let case = one(&corpus, &case)?;
            let dir = corpus.dir(case);
            let reference = Print::parse(&read_text(&dir.join("reference/plate_1.gcode"))?);
            let candidate = if reference_only {
                None
            } else {
                fs::read_to_string(dir.join("rslicer/plate_1.gcode")).ok()
            };
            let candidate = candidate.map(|text| Print::parse(&text));
            let layer = layer.unwrap_or_else(|| {
                candidate
                    .as_ref()
                    .map_or(reference.layers.len() / 2, |c| score::compare(&reference, c).worst_layer)
            });
            let other = candidate
                .as_ref()
                .and_then(|c| score::pair_layers(&reference, c).into_iter().find(|(i, _)| *i == layer))
                .map_or(layer, |(_, j)| j);
            let view = overlay::View {
                reference: &reference,
                candidate: candidate.as_ref(),
                layers: (layer, other),
                feature: feature.as_deref(),
                scale,
            };
            let base = output.unwrap_or_else(|| dir.join(format!("overlay-{layer}")));
            for extension in ["png", "svg"] {
                // Not with_extension: the name may hold a dot of its own.
                let path = PathBuf::from(format!("{}.{extension}", base.display()));
                if extension == "png" {
                    view.write_png(&path)?
                } else {
                    view.write_svg(&path)?
                }
                println!("{}", path.display());
            }
        }
        Action::Check { files } => {
            let mut ok = true;
            for file in files {
                let row = safety::row(&read_text(&file)?, None);
                ok &= row.status != Status::Fail;
                println!("{}: {}", file.display(), row.value);
                row.worst.iter().for_each(|place| println!("  - {place}"));
            }
            return Ok(exit(ok));
        }
        Action::Compare { reference, candidate } => {
            let report = score(&read_text(&reference)?, &read_text(&candidate)?, &[]);
            print_report(&report);
            return Ok(exit(report.status() != Status::Fail));
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn exit(ok: bool) -> ExitCode {
    if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn one<'a>(corpus: &'a Corpus, name: &str) -> Result<&'a Case> {
    corpus
        .cases
        .iter()
        .find(|c| c.name == name)
        .with_context(|| format!("no case {name:?}; see `cargo parity list`"))
}

fn read_text(path: &Path) -> Result<String> {
    fs::read_to_string(path).with_context(|| format!("reading {} (run the case first)", path.display()))
}

fn score_cached(corpus: &Corpus, case: &Case) -> Result<Report> {
    let read = |side: &str| read_text(&corpus.dir(case).join(side).join("plate_1.gcode"));
    Ok(score(&read("reference")?, &read("rslicer")?, &case.unstable))
}

/// All rows. Nothing excuses the one about safety.
fn score(reference: &str, candidate: &str, unstable: &[String]) -> Report {
    let mut report = score::compare(&Print::parse(reference), &Print::parse(candidate));
    report.excuse(unstable);
    report.rows.push(safety::row(candidate, Some(reference)));
    report
}

fn reference(corpus: &Corpus, filter: Option<&str>, force: bool, repeat: u32) -> Result<ExitCode> {
    let runner = Runner { corpus, repeat };
    let mut failures = 0;
    println!(
        "{:<28} {:>7} {:>8} {:>7} {:>9} {:>9}  features",
        "case", "wall s", "RSS MB", "layers", "print s", "cm³"
    );
    for case in corpus.select(filter)? {
        match runner
            .reference(case, force)
            .and_then(|(run, path)| Ok((run, Print::parse(&read_text(&path)?))))
        {
            Ok((run, print)) => println!(
                "{:<28} {:>7.2} {:>8.0} {:>7} {:>9.0} {:>9.2}  {}",
                case.name,
                run.wall,
                run.peak_rss as f64 / 1e6,
                print.layers.len(),
                print.time.unwrap_or(0.0),
                print.volume / 1000.0,
                print.features[1..].join(", ")
            ),
            Err(error) => {
                failures += 1;
                println!("{:<28} FAILED: {error:#}", case.name);
            }
        }
    }
    Ok(exit(failures == 0))
}

fn build_rslicer(root: &Path) -> Result<PathBuf> {
    let status = Command::new("cargo")
        .args(["build", "--quiet", "--profile", "fast", "--package", "rslicer-cli"])
        .current_dir(root)
        .status()?;
    if !status.success() {
        bail!("rslicer-cli does not build");
    }
    let binary = root.join("target/fast/rslicer");
    if !binary.is_file() {
        bail!("{} does not exist; the cli crate must name its binary `rslicer`", binary.display());
    }
    Ok(binary)
}

fn run(
    corpus: &Corpus,
    filter: Option<&str>,
    repeat: u32,
    bin: Option<PathBuf>,
    bench: bool,
    verbose: bool,
) -> Result<ExitCode> {
    let cases = corpus.select(filter)?;
    let binary = match bin {
        Some(path) => path.canonicalize().with_context(|| format!("finding {}", path.display()))?,
        None => build_rslicer(&corpus.root)?,
    };
    // Slice one at a time so the measurements mean something, then score in parallel.
    let runs: Vec<Result<(Run, Run)>> = cases
        .iter()
        .map(|case| {
            let (reference, _) =
                Runner { corpus, repeat: repeat.max(3) }.reference(case, bench).context("reference")?;
            let (candidate, _) = Runner { corpus, repeat }.rslicer(&binary, case)?;
            Ok((reference, candidate))
        })
        .collect();
    let reports: Vec<Result<Report>> = cases
        .par_iter()
        .zip(&runs)
        .map(|(case, run)| {
            if run.is_err() {
                bail!("not sliced");
            }
            let report = score_cached(corpus, case)?;
            fs::write(corpus.dir(case).join("report.json"), serde_json::to_string_pretty(&report)?)?;
            Ok(report)
        })
        .collect();

    let mut counts = [0usize; 3];
    let (mut wall, mut rss, mut scored) = (0.0, 0.0, 0);
    let header = "case                         verdict coverage by-feat  layers  time×   RSS×  failing rows";
    println!("{header}\n{}", "-".repeat(header.len()));
    for ((case, run), report) in cases.iter().zip(&runs).zip(&reports) {
        let (Ok((a, b)), Ok(report)) = (run, report) else {
            counts[2] += 1;
            let error = run.as_ref().err().or(report.as_ref().err()).context("one of the two failed")?;
            println!("{:<28} FAIL    {error:#}", case.name);
            continue;
        };
        let status = report.status();
        let (index, label) = match status {
            Status::Info | Status::Pass => (0, "pass"),
            Status::Warn => (1, "warn"),
            Status::Fail => (2, "FAIL"),
        };
        counts[index] += 1;
        let first = |name: &str| {
            let value = report.row(name).map_or("", |r| r.value.as_str());
            value.split([',', ' ']).next().unwrap_or("").to_owned()
        };
        let failing: Vec<&str> =
            report.rows.iter().filter(|r| r.status >= Status::Warn).map(|r| r.name.as_str()).collect();
        println!(
            "{:<28} {label:<7} {:>8} {:>7} {:>7} {:>6.2} {:>6.2}  {}",
            case.name,
            first("Coverage"),
            first("Coverage by feature"),
            first("Layers"),
            b.wall / a.wall,
            b.peak_rss as f64 / a.peak_rss as f64,
            failing.join(", ")
        );
        wall += (b.wall / a.wall).ln();
        rss += (b.peak_rss as f64 / a.peak_rss as f64).ln();
        scored += 1;
        if verbose {
            print_report(report);
        }
    }
    println!("\n{} pass, {} warn, {} fail", counts[0], counts[1], counts[2]);
    if scored > 0 {
        let mean = |sum: f64| (sum / f64::from(scored)).exp();
        println!(
            "rslicer / OrcaSlicer, geometric mean: wall time {:.2}, peak memory {:.2}",
            mean(wall),
            mean(rss)
        );
    }
    Ok(exit(counts[2] == 0))
}

fn cost(a: &Run, b: &Run) -> String {
    let mb = |run: &Run| run.peak_rss as f64 / 1e6;
    format!(
        "{:.2} s vs {:.2} s ({:.2}×), peak {:.0} MB vs {:.0} MB ({:.2}×)",
        b.wall,
        a.wall,
        b.wall / a.wall,
        mb(b),
        mb(a),
        mb(b) / mb(a)
    )
}

/// Values read "rslicer vs reference" throughout.
fn print_report(report: &Report) {
    for row in &report.rows {
        let label = match row.status {
            Status::Info => "    ",
            Status::Pass => "pass",
            Status::Warn => "warn",
            Status::Fail => "FAIL",
        };
        let target = if row.target.is_empty() { String::new() } else { format!("  [{}]", row.target) };
        println!("  {label} {:<20} {}{target}", row.name, row.value);
        if row.status >= Status::Warn {
            for place in &row.worst {
                println!("         - {place}");
            }
        }
    }
}

fn text_diff(a: &str, b: &str, count: usize) {
    /// How far to look ahead for the point where both files agree again.
    const WINDOW: usize = 200;
    let keep = |l: &&str| !l.starts_with("; generated by") && !l.starts_with("M73");
    let (a, b): (Vec<&str>, Vec<&str>) = (a.lines().filter(keep).collect(), b.lines().filter(keep).collect());
    let (mut i, mut j, mut shown) = (0, 0, 0);
    let (mut layer, mut feature) = (None::<usize>, "");
    while i < a.len() && j < b.len() && shown < count {
        if a[i] == b[j] {
            if a[i] == ";LAYER_CHANGE" || a[i] == "; CHANGE_LAYER" {
                layer = Some(layer.map_or(0, |l| l + 1));
            }
            if let Some(name) = a[i].strip_prefix(";TYPE:").or(a[i].strip_prefix("; FEATURE: ")) {
                feature = name;
            }
            i += 1;
            j += 1;
            continue;
        }
        // Two equal lines in a row count as agreement again.
        let agree =
            |p: usize, q: usize| p + 1 < a.len() && q + 1 < b.len() && a[p] == b[q] && a[p + 1] == b[q + 1];
        let resync = (1..2 * WINDOW)
            .find_map(|sum| (0..=sum).map(|p| (p, sum - p)).find(|&(p, q)| agree(i + p, j + q)));
        let (di, dj) = resync.unwrap_or((a.len() - i, b.len() - j));
        let place = layer.map_or("start".to_owned(), |l| format!("layer {l}, {feature}"));
        println!("@ {place}, reference line {}, rslicer line {}", i + 1, j + 1);
        (i.saturating_sub(2)..i).for_each(|k| println!("    {}", a[k]));
        a[i..i + di].iter().take(8).for_each(|l| println!("  - {l}"));
        b[j..j + dj].iter().take(8).for_each(|l| println!("  + {l}"));
        if di.max(dj) > 8 {
            println!("    ... {di} lines removed, {dj} added");
        }
        i += di;
        j += dj;
        shown += 1;
    }
    if shown == 0 && a.len() == b.len() {
        println!("no differences");
    }
}
