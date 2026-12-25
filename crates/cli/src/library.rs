//! `rslicer library`: where presets come from.

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use rslicer_config::names::visible;
use rslicer_presets::check::{Finding, Severity, check_library};
use rslicer_presets::sources::{
    Https, NewLibrary, OpenProblem, Source, SourceError, Sources, Staged, Update, create, publish,
};
use rslicer_presets::trust::Risk;
use rslicer_presets::{Kind, Library, LibraryId};
use serde_json::{Value, json};

use crate::{NOT_AGREED, Told, data, hinted, print_json, risks, warn};

/// More than anybody reads before an answer.
const MAX_RISKS: usize = 30;

#[derive(clap::Args)]
pub struct Args {
    #[command(flatten)]
    data: data::Args,
    #[command(subcommand)]
    command: Command,
}

#[derive(clap::Subcommand)]
enum Command {
    /// List the libraries in use.
    List,
    /// Add a library: a repository, an archive or an index.toml at an HTTPS address, or a folder.
    ///
    /// It is fetched and checked, and used once you agree. Without a terminal to ask you, the exit code is 4, and
    /// `library accept` or --yes agrees.
    Add {
        source: String,
        /// Use it without asking.
        #[arg(long)]
        yes: bool,
    },
    /// Agree to a library or an update that was fetched before.
    Accept { id: LibraryId },
    /// Forget a library or an update that was fetched and not agreed to.
    Refuse { id: LibraryId },
    /// Remove a library. A folder that was added stays as it is.
    Remove { id: LibraryId },
    /// Fetch newer versions of one library or all, and use them once you agree.
    Update {
        id: Option<LibraryId>,
        /// Only tell what there is.
        #[arg(long, conflicts_with_all = ["yes", "to", "latest", "back"])]
        check: bool,
        /// Use updates without asking.
        #[arg(long)]
        yes: bool,
        /// Get this version and stay at it.
        #[arg(long, value_name = "VERSION", requires = "id")]
        to: Option<String>,
        /// Follow the newest version again.
        #[arg(long, requires = "id", conflicts_with = "to")]
        latest: bool,
        /// Go back to what was in use before the last update, and stay there.
        #[arg(long, requires = "id", conflicts_with_all = ["to", "latest"])]
        back: bool,
    },
    /// Make a folder for a library of your own that others can use.
    New {
        folder: PathBuf,
        /// What presets of other libraries call it. The name of the folder if absent.
        #[arg(long)]
        id: Option<LibraryId>,
        /// What people see.
        #[arg(long)]
        name: Option<String>,
        /// Repeat for several.
        #[arg(long)]
        author: Vec<String>,
    },
    /// Look for mistakes in a library folder. The exit code is 1 if there are any that matter.
    Check { folder: PathBuf },
    /// Pack a library folder into an archive for others, and list it in an index.toml beside it.
    Pack {
        folder: PathBuf,
        /// Where to write both files.
        #[arg(long, short, value_name = "DIR", default_value = ".")]
        output: PathBuf,
        /// Address of the folder that the archive will be in, if that is not where the index.toml will be.
        #[arg(long, value_name = "ADDRESS")]
        url: Option<String>,
        /// Another id for the archive, which your own library needs.
        #[arg(long)]
        id: Option<LibraryId>,
    },
}

pub fn run(args: Args, as_json: bool) -> Result<()> {
    match args.command {
        Command::New { folder, id, name, author } => new(&folder, id, name, author, as_json),
        Command::Check { folder } => check(&folder, &args.data, as_json),
        Command::Pack { folder, output, url, id } => {
            pack(&folder, &output, url.as_deref(), id.as_ref(), &args.data, as_json)
        }
        Command::List => list(&args.data.sources()?, as_json),
        Command::Add { source, yes } => add(args.data.sources()?, &source, yes, as_json),
        Command::Accept { id } => accept(args.data.sources()?, &id, as_json),
        Command::Refuse { id } => {
            args.data.sources()?.refuse(&id)?;
            done(as_json, json!({ "refused": id.as_str() }), &format!("`{id}` is as it was before"))
        }
        Command::Remove { id } => remove(args.data.sources()?, &id, as_json),
        Command::Update { id, check: true, .. } => look(&args.data.sources()?, id, as_json),
        Command::Update { id: Some(id), back: true, .. } => {
            let content = args.data.sources()?.roll_back(&id)?;
            let text = format!("`{id}` is at version {} again and stays there", content.version);
            done(as_json, json!({ "id": id.as_str(), "version": content.version }), &text)
        }
        Command::Update { id, yes, to, latest, .. } => {
            let mut sources = args.data.sources()?;
            if let Some(id) = id.as_ref().filter(|_| latest || to.is_some()) {
                sources.pin(id, to.as_deref())?;
            }
            update(sources, id, yes, as_json)
        }
    }
}

fn done(as_json: bool, value: Value, text: &str) -> Result<()> {
    if as_json {
        return print_json(&value);
    }
    writeln!(std::io::stdout(), "{}", visible(text))?;
    Ok(())
}

/// How many presets of each kind there are to choose from.
fn counts(library: &Library) -> [(Kind, usize); 3] {
    Kind::ALL.map(|kind| (kind, library.of_kind(kind).iter().filter(|entry| !entry.is_abstract).count()))
}

fn counts_text(library: &Library) -> String {
    let count = |(kind, count): (Kind, usize)| match (kind, count) {
        (Kind::Process, 1) => "1 process".into(),
        (Kind::Process, _) => format!("{count} processes"),
        (_, 1) => format!("1 {kind}"),
        _ => format!("{count} {kind}s"),
    };
    counts(library).map(count).join(", ")
}

fn counts_json(library: &Library) -> Value {
    counts(library).into_iter().map(|(kind, count)| (kind.to_string(), Value::from(count))).collect()
}

fn list(sources: &Sources, as_json: bool) -> Result<()> {
    let opened = sources.libraries();
    let mut rows = Vec::new();
    let mut all = Vec::new();
    for library in opened.libraries.iter() {
        let manifest = library.manifest();
        let added = sources.get(library.id());
        let source =
            match (library.id().as_str(), library.folder(), added.and_then(|added| added.source.as_ref())) {
                (_, None, _) => "built in".to_owned(),
                (LibraryId::OWN, ..) => "your own".to_owned(),
                (_, _, Some(source)) => source.to_string(),
                (_, Some(_), None) => "update of the built-in".to_owned(),
            };
        let pin = added.and_then(|added| added.pin.clone());
        let version = match &pin {
            Some(_) => format!("{} (pinned)", manifest.version),
            None => manifest.version.clone(),
        };
        rows.push([library.id().to_string(), version, counts_text(library), source.clone()]);
        all.push(json!({
            "id": library.id().as_str(), "name": manifest.name, "version": manifest.version, "source": source,
            "folder": library.folder().map(Path::to_string_lossy), "pin": pin, "schema": manifest.schema,
            "updates": added.filter(|added| added.folder().is_none()).map(|added| added.updates),
            "presets": counts_json(library),
        }));
    }
    let pending = sources.pending()?;
    let disabled = sources.added().iter().filter(|added| !added.enabled).map(|added| added.id.as_str());
    let disabled: Vec<_> = disabled.collect();
    if as_json {
        let pending: Vec<_> = pending
            .iter()
            .map(|one| {
                json!({ "id": one.id.as_str(), "version": one.content.version, "hash": one.content.hash.to_string(),
                    "folder": one.folder.to_string_lossy(), "current": one.current.as_ref().map(|c| c.to_string_lossy()) })
            })
            .collect();
        let problems: Vec<_> = opened.problems.iter().map(ToString::to_string).collect();
        return print_json(&json!({
            "libraries": all, "pending": pending, "disabled": disabled, "problems": problems,
        }));
    }
    table(&rows)?;
    let mut out = std::io::stdout().lock();
    for one in &pending {
        writeln!(
            out,
            "`{}` {} waits: `rslicer library accept {}`",
            one.id,
            visible(&one.content.version),
            one.id
        )?;
    }
    for id in disabled {
        writeln!(out, "`{id}` is turned off in libraries.toml")?;
    }
    drop(out);
    for problem in &opened.problems {
        if !matches!(problem, OpenProblem::NotAgreed(_)) {
            warn(&problem.to_string());
        }
    }
    Ok(())
}

/// Writes columns that are as wide as they need to be.
pub fn table<const N: usize>(rows: &[[String; N]]) -> Result<()> {
    let rows: Vec<[String; N]> = rows.iter().map(|row| row.each_ref().map(|cell| visible(cell))).collect();
    let mut widths = [0; N];
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let mut out = std::io::stdout().lock();
    for row in &rows {
        let mut line = String::new();
        for (cell, width) in row.iter().zip(widths) {
            line += &format!("{cell:width$}  ");
        }
        writeln!(out, "{}", line.trim_end())?;
    }
    Ok(())
}

fn add(mut sources: Sources, source: &str, yes: bool, as_json: bool) -> Result<()> {
    let staged = sources.add(&Source::parse(source)?, &Https::new()?).map_err(|error| match &error {
        SourceError::Taken { id, .. } => {
            let hint =
                format!("`rslicer library update {id}` updates it, `rslicer library remove {id}` removes it");
            hinted(error, hint)
        }
        _ => error.into(),
    })?;
    let result = decide(&mut sources, staged, yes, as_json)?;
    finish(vec![result], as_json, None)
}

fn accept(mut sources: Sources, id: &LibraryId, as_json: bool) -> Result<()> {
    let pending = sources.pending()?.into_iter().find(|one| one.id == *id);
    let pending = pending.ok_or_else(|| SourceError::NothingStaged(id.clone()))?;
    sources.agree(id, pending.content.hash)?;
    let version = pending.content.version;
    let value = json!({ "id": id.as_str(), "version": version, "accepted": true });
    done(as_json, value, &format!("`{id}` {version} is in use"))
}

/// What became of something that was fetched.
struct Decided {
    staged: Staged,
    risks: Vec<Risk>,
    outcome: Outcome,
}

#[derive(Clone, Copy, PartialEq)]
enum Outcome {
    Accepted,
    Refused,
    Waits,
}

/// Shows what was fetched and asks whether to use it.
fn decide(sources: &mut Sources, staged: Staged, yes: bool, as_json: bool) -> Result<Decided> {
    let id = &staged.pending.id;
    let risks = sources.risks(&staged.pending)?;
    if !as_json {
        describe(&staged, &risks)?;
    }
    let can_ask = !as_json && std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    let is_accepted = match (yes, can_ask) {
        (true, _) => true,
        (false, false) => return Ok(Decided { staged, risks, outcome: Outcome::Waits }),
        (false, true) => {
            eprint!("Use it? [y/N] ");
            let mut answer = String::new();
            std::io::stdin().read_line(&mut answer)?;
            matches!(answer.trim().to_lowercase().as_str(), "y" | "yes")
        }
    };
    let outcome = if is_accepted {
        sources.agree(id, staged.pending.content.hash)?;
        Outcome::Accepted
    } else {
        sources.refuse(id)?;
        Outcome::Refused
    };
    Ok(Decided { staged, risks, outcome })
}

fn describe(staged: &Staged, risks: &[Risk]) -> Result<()> {
    let (pending, manifest) = (&staged.pending, &staged.manifest);
    let library = Library::open_folder(&pending.folder)?;
    let old = pending.current.as_ref().map(|folder| Library::open_folder(folder)).transpose()?;
    let mut out = std::io::stdout().lock();
    let version = match &old {
        Some(old) => format!("{} -> {}", old.manifest().version, manifest.version),
        None => manifest.version.clone(),
    };
    writeln!(out, "{} (`{}`) {}", visible(&manifest.name), manifest.id, visible(&version))?;
    let source = pending.source.as_ref().map(ToString::to_string).unwrap_or_default();
    for (label, text) in [
        ("description", manifest.description.as_str()),
        ("authors", &manifest.authors.join(", ")),
        ("license", &manifest.license),
        ("source", &source),
        ("presets", &counts_text(&library)),
        ("files", &pending.folder.to_string_lossy()),
    ] {
        if !text.is_empty() {
            writeln!(out, "  {label:<12} {}", visible(text))?;
        }
    }
    if !risks.is_empty() {
        let new = if old.is_some() { " and is new" } else { "" };
        writeln!(out, "\nWhat could do harm{new}, the worst first:")?;
        for risk in risks.iter().take(MAX_RISKS) {
            writeln!(out, "  {}", visible(&risks::sentence(risk)))?;
        }
        if risks.len() > MAX_RISKS {
            writeln!(out, "  and {} more, which --json lists", risks.len() - MAX_RISKS)?;
        }
        writeln!(out)?;
    }
    drop(out);
    for missing in &staged.missing {
        let place = missing.source.as_deref().map(|source| format!(": rslicer library add {source}"));
        warn(&format!(
            "it needs the library `{}`, which is not here{}",
            missing.id,
            place.unwrap_or_default()
        ));
    }
    for finding in staged.findings.iter().filter(|finding| finding.severity() == Severity::Error).take(10) {
        warn(&finding.to_string());
    }
    Ok(())
}

fn finish(results: Vec<Decided>, as_json: bool, more: Option<Value>) -> Result<()> {
    let mut waiting = Vec::new();
    let mut all = Vec::new();
    for Decided { staged, risks, outcome } in &results {
        let (id, content) = (&staged.pending.id, &staged.pending.content);
        let word = match outcome {
            Outcome::Accepted => "accepted",
            Outcome::Refused => "refused",
            Outcome::Waits => "waits",
        };
        all.push(json!({
            "id": id.as_str(), "name": staged.manifest.name, "version": content.version, "outcome": word,
            "hash": content.hash.to_string(), "folder": staged.pending.folder.to_string_lossy(),
            "current": staged.pending.current.as_ref().map(|folder| folder.to_string_lossy()),
            "missing": staged.missing.iter()
                .map(|one| json!({ "id": one.id.as_str(), "source": one.source })).collect::<Vec<_>>(),
            "findings": findings_json(&staged.findings),
            "risks": risks.iter().map(risks::to_json).collect::<Vec<_>>(),
        }));
        match outcome {
            Outcome::Accepted if !as_json => {
                writeln!(std::io::stdout(), "`{id}` {} is in use", visible(&content.version))?;
            }
            Outcome::Refused if !as_json => writeln!(std::io::stdout(), "`{id}` is as it was before")?,
            Outcome::Waits => waiting.push(id.to_string()),
            _ => {}
        }
    }
    if as_json {
        let mut value = json!({ "libraries": all });
        if let (Some(Value::Object(more)), Some(object)) = (more, value.as_object_mut()) {
            object.extend(more);
        }
        print_json(&value)?;
    }
    if waiting.is_empty() {
        return Ok(());
    }
    let commands: Vec<_> = waiting.iter().map(|id| format!("`rslicer library accept {id}`")).collect();
    let text = format!("nothing of this is used before {}", commands.join(" and "));
    Err(Told { text, code: NOT_AGREED }.into())
}

fn remove(mut sources: Sources, id: &LibraryId, as_json: bool) -> Result<()> {
    let needed_by = sources.remove(id)?;
    if !as_json {
        for other in &needed_by {
            warn(&format!("`{other}` needs `{id}`"));
        }
    }
    let names: Vec<_> = needed_by.iter().map(LibraryId::as_str).collect();
    done(as_json, json!({ "removed": id.as_str(), "needed_by": names }), &format!("`{id}` was removed"))
}

/// The libraries that an update is for.
fn due(sources: &Sources, id: Option<LibraryId>) -> Vec<LibraryId> {
    match id {
        Some(id) => vec![id],
        None => sources.with_address().cloned().collect(),
    }
}

fn look(sources: &Sources, id: Option<LibraryId>, as_json: bool) -> Result<()> {
    let https = Https::new()?;
    let mut all = Vec::new();
    let mut failed = Vec::new();
    for id in due(sources, id) {
        let found = match sources.check(&id, &https) {
            Ok(found) => found,
            Err(error) => {
                failed.push((id, error));
                continue;
            }
        };
        if as_json {
            let beyond = found.beyond.as_ref();
            let beyond = beyond.map(|one| json!({ "version": one.version, "schema": one.schema }));
            all.push(json!({ "id": id.as_str(), "version": found.version, "beyond": beyond }));
            continue;
        }
        let text = found.version.map_or("up to date".into(), |version| format!("{version} is available"));
        writeln!(std::io::stdout(), "`{id}`: {}", visible(&text))?;
        tell_beyond(&id, found.beyond.as_ref());
    }
    if as_json {
        print_json(&json!({ "libraries": all, "failed": failures_json(&failed) }))?;
    }
    first_failure(failed)
}

fn tell_beyond(id: &LibraryId, beyond: Option<&rslicer_presets::sources::Release>) {
    if let Some(release) = beyond {
        warn(&format!("version {} of `{id}` needs a newer version of rslicer", release.version));
    }
}

fn update(mut sources: Sources, id: Option<LibraryId>, yes: bool, as_json: bool) -> Result<()> {
    let https = Https::new()?;
    let mut results = Vec::new();
    let mut failed = Vec::new();
    let mut current = Vec::new();
    for id in due(&sources, id) {
        match sources.update(&id, &https) {
            Ok(Update::UpToDate { beyond }) => {
                if !as_json {
                    writeln!(std::io::stdout(), "`{id}`: up to date")?;
                    tell_beyond(&id, beyond.as_ref());
                }
                current.push(id.to_string());
            }
            Ok(Update::Staged(staged)) => {
                results.push(decide(&mut sources, *staged, yes, as_json)?);
            }
            Err(error) => failed.push((id, error)),
        }
    }
    let more = json!({ "up_to_date": current, "failed": failures_json(&failed) });
    let result = finish(results, as_json, Some(more));
    first_failure(failed).and(result)
}

fn failures_json(failed: &[(LibraryId, SourceError)]) -> Vec<Value> {
    failed.iter().map(|(id, error)| json!({ "id": id.as_str(), "error": error.to_string() })).collect()
}

/// Reports what went wrong. The others were updated all the same.
fn first_failure(failed: Vec<(LibraryId, SourceError)>) -> Result<()> {
    let texts: Vec<_> = failed.iter().map(|(id, error)| format!("`{id}`: {error}")).collect();
    if texts.is_empty() { Ok(()) } else { Err(Told { text: texts.join("\n"), code: 1 }.into()) }
}

fn new(
    folder: &Path,
    id: Option<LibraryId>,
    name: Option<String>,
    authors: Vec<String>,
    as_json: bool,
) -> Result<()> {
    let folder = std::path::absolute(folder)?;
    let folder_name = folder.file_name().unwrap_or_default().to_string_lossy();
    let id = match id {
        Some(id) => id,
        None => {
            let words = folder_name.to_lowercase();
            let words = words
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '.'))
                .filter(|word| !word.is_empty());
            LibraryId::new(&words.collect::<Vec<_>>().join("-")).map_err(|error| {
                hinted(anyhow!("the name of the folder makes no id: {error}"), "give one with --id")
            })?
        }
    };
    let name = name.unwrap_or_else(|| folder_name.into_owned());
    create(&folder, &NewLibrary { id: id.clone(), name, authors })?;
    let text = format!(
        "`{id}` is in {}. Its README.md says how to go on; `rslicer library add` uses the folder from now on.",
        folder.display()
    );
    done(as_json, json!({ "id": id.as_str(), "folder": folder.to_string_lossy() }), &text)
}

pub fn findings_json(findings: &[Finding]) -> Vec<Value> {
    let one = |finding: &Finding| {
        json!({ "file": finding.file, "line": finding.line, "severity": finding.severity().to_string(),
            "message": finding.kind.to_string() })
    };
    findings.iter().map(one).collect()
}

/// Lists findings, and fails if there is an error among them.
pub fn tell_findings(what: &Path, findings: &[Finding], as_json: bool) -> Result<()> {
    let errors = findings.iter().filter(|finding| finding.severity() == Severity::Error).count();
    if as_json {
        print_json(&json!({ "ok": errors == 0, "findings": findings_json(findings) }))?;
    } else {
        let mut out = std::io::stdout().lock();
        for finding in findings {
            writeln!(out, "{}", visible(&finding.to_string()))?;
        }
        if findings.is_empty() {
            writeln!(out, "{}: nothing is wrong", visible(&what.to_string_lossy()))?;
        }
    }
    let text = match errors {
        0 => return Ok(()),
        1 => "there is a mistake".into(),
        _ => format!("there are {errors} mistakes"),
    };
    Err(Told { text, code: 1 }.into())
}

fn check(folder: &Path, data: &data::Args, as_json: bool) -> Result<()> {
    let libraries = data.libraries()?;
    let findings = check_library(folder, &libraries)?;
    tell_findings(folder, &findings, as_json)
}

fn pack(
    folder: &Path,
    output: &Path,
    url: Option<&str>,
    id: Option<&LibraryId>,
    data: &data::Args,
    as_json: bool,
) -> Result<()> {
    let published = publish(folder, output, url, id, &data.libraries()?).map_err(|error| {
        use rslicer_presets::sources::AuthorError;
        match &error {
            AuthorError::Reserved(_) => hinted(error, "give one with --id"),
            AuthorError::Mistakes(_) => {
                hinted(error, format!("`rslicer library check {}` lists all", folder.display()))
            }
            _ => error.into(),
        }
    })?;
    if as_json {
        let release = &published.release;
        return print_json(&json!({
            "archive": published.archive.to_string_lossy(), "index": published.index.to_string_lossy(),
            "files": published.files, "findings": findings_json(&published.findings),
            "release": { "schema": release.schema, "version": release.version, "url": release.url,
                "sha256": release.sha256 },
        }));
    }
    for finding in published.findings.iter().filter(|finding| finding.severity() == Severity::Warning) {
        warn(&finding.to_string());
    }
    let mut out = std::io::stdout().lock();
    writeln!(out, "{} with {} files", visible(&published.archive.to_string_lossy()), published.files)?;
    writeln!(out, "{} lists it", visible(&published.index.to_string_lossy()))?;
    Ok(())
}
