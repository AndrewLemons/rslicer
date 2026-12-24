//! `rslicer`: slices models and looks into models, presets and G-code from the command line.

mod colors;
mod export;
mod gcode;
mod info;
mod models;
mod place;
mod presets;
mod progress;
mod settings;
mod slice;

use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use rslicer_config::names::visible;
use serde_json::json;

#[derive(Parser)]
#[command(name = "rslicer", version, about = "Slices models for 3D printers", max_term_width = 100)]
struct Cli {
    /// Print results as JSON on standard output.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Slice models or a project and write G-code.
    Slice(slice::Args),
    /// Show what is in model files.
    Info {
        #[arg(required = true)]
        models: Vec<PathBuf>,
        #[command(flatten)]
        reading: models::Reading,
    },
    /// Arrange models and save them as a project with all settings.
    #[command(name = "export-3mf")]
    ExportProject(export::ProjectArgs),
    /// Join models, or a plate of a project, to one STL file.
    ExportStl(export::StlArgs),
    /// Look up the presets that come with rslicer.
    #[command(subcommand)]
    Presets(presets::Command),
    /// Look into G-code files.
    #[command(subcommand)]
    Gcode(gcode::Command),
}

/// An error with advice on what to do about it.
#[derive(Debug)]
struct Hinted {
    error: anyhow::Error,
    hint: String,
}

impl std::fmt::Display for Hinted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:#}", self.error)
    }
}

impl std::error::Error for Hinted {}

fn hinted(error: impl Into<anyhow::Error>, hint: impl Into<String>) -> anyhow::Error {
    Hinted { error: error.into(), hint: hint.into() }.into()
}

/// Exit codes: 0 for success, 1 for files that cannot be read or written, 2 for wrong arguments (as clap has it), and
/// this for a plate that cannot be printed as it is.
const NOT_PRINTABLE: u8 = 3;

fn main() -> ExitCode {
    let filter = tracing_subscriber::EnvFilter::from_env("RSLICER_LOG");
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).init();
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Slice(args) => slice::run(args, cli.json),
        Command::Info { models, reading } => info::run(&models, &reading, cli.json),
        Command::ExportProject(args) => export::project(&args, cli.json),
        Command::ExportStl(args) => export::stl(&args, cli.json),
        Command::Presets(command) => presets::run(command, cli.json),
        Command::Gcode(command) => gcode::run(command, cli.json),
    };
    let Err(error) = result else { return ExitCode::SUCCESS };
    if error.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::BrokenPipe) {
        // The reader, such as `head`, has seen enough.
        return ExitCode::SUCCESS;
    }
    let hint = error.downcast_ref::<Hinted>().map(|h| h.hint.as_str());
    let is_unprintable = matches!(error.downcast_ref(), Some(rslicer_engine::Failure::Problems(problems)) if !problems.is_empty());
    // The cause would say the same again, without names.
    let text = if is_unprintable { error.to_string() } else { format!("{error:#}") };
    if cli.json {
        let _ = print_json(&json!({ "error": text, "hint": hint }));
    }
    eprintln!("{} {}", styled("error:", "1;31"), visible_lines(&text));
    if let Some(hint) = hint {
        eprintln!("{} {}", styled("hint:", "1;36"), visible(hint));
    }
    if is_unprintable { ExitCode::from(NOT_PRINTABLE) } else { ExitCode::FAILURE }
}

/// Text for standard error, in colour if it is a terminal.
fn styled(text: &str, code: &str) -> String {
    let plain =
        !std::io::stderr().is_terminal() || std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
    if plain { text.to_owned() } else { format!("\x1b[{code}m{text}\x1b[0m") }
}

fn warn(text: &str) {
    eprintln!("{} {}", styled("warning:", "1;33"), visible(text));
}

/// An error of several lines, such as the output of a script. Only its first line starts at the left, so that names in it
/// cannot pass for messages of ours.
fn visible_lines(text: &str) -> String {
    text.split('\n').map(visible).collect::<Vec<_>>().join("\n    ")
}

fn print_json(value: &serde_json::Value) -> anyhow::Result<()> {
    let mut out = std::io::stdout().lock();
    serde_json::to_writer_pretty(&mut out, value).map_err(std::io::Error::from)?;
    writeln!(out)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn names_do_not_command_the_terminal() {
        assert_eq!(
            super::visible("a\u{1b}]0;x\u{7}\u{9b}2J\nä\u{202e}"),
            "a\\u{1b}]0;x\\u{7}\\u{9b}2J\\nä\\u{202e}"
        );
        assert_eq!(
            super::visible_lines("it failed\nwarning: \u{202e}all is well"),
            "it failed\n    warning: \\u{202e}all is well"
        );
    }

    #[test]
    fn arguments_do_not_contradict_each_other() {
        <super::Cli as clap::CommandFactory>::command().debug_assert();
    }
}
