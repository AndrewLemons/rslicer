//! Scripts that change a finished file.
//!
//! They are commands for the shell with all rights of the user, and settings are full of text by strangers: a project from
//! the internet can bring its own. So [`post_process`] wants an [`Approval`] of exactly the commands it is about to run.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use rslicer_config::names::visible;
use rslicer_config::{DynamicConfig, Lookup, keys, text};
use sha2::{Digest, Sha256};

#[derive(Debug, thiserror::Error)]
pub enum PostProcessError {
    #[error("these settings want to run commands on this computer that nobody has approved: {0}")]
    NotApproved(Scripts),
    #[error("post-processing script {script} could not be started: {source}")]
    Start { script: String, source: io::Error },
    #[error("post-processing script {script} failed with {status}\n{output}")]
    Failed { script: String, status: std::process::ExitStatus, output: String },
    #[error(
        "post-processing script {script} deleted the G-code file instead of changing it. To rename the file, a script can write the new name to a file next to it that ends in `.output_name`"
    )]
    Deleted { script: String },
    #[error("a post-processing script asks for the file name {name:?}, which is not usable")]
    BadName { name: String },
    #[error("a post-processing script renames the file into {}, which does not exist", .0.display())]
    NoFolder(PathBuf),
    #[error("{}: {source}", path.display())]
    File { path: PathBuf, source: io::Error },
}

/// Where a file goes in the end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Destination {
    /// The full path on this computer.
    File(PathBuf),
    /// A kind of print host, such as `OctoPrint`, and the name of the file on it.
    Host { kind: String, name: String },
}

impl Destination {
    fn env(&self) -> [(&'static str, OsString); 4] {
        let (host, name) = match self {
            Self::File(path) => (OsString::from("File"), path.clone().into_os_string()),
            Self::Host { kind, name } => (OsString::from(kind), name.into()),
        };
        [
            ("RSLICER_PP_HOST", host.clone()),
            ("RSLICER_PP_OUTPUT_NAME", name.clone()),
            ("SLIC3R_PP_HOST", host),
            ("SLIC3R_PP_OUTPUT_NAME", name),
        ]
    }

    /// Orca: PostProcessor.cpp::run_post_process_scripts
    fn renamed(&self, name: &str) -> Result<Self, PostProcessError> {
        let bad = || PostProcessError::BadName { name: name.to_owned() };
        if name.is_empty() {
            return Err(bad());
        }
        let old = match self {
            Self::Host { kind, .. } => return Ok(Self::Host { kind: kind.clone(), name: name.to_owned() }),
            Self::File(old) => old,
        };
        let new = Path::new(name);
        let is_bare = new.file_name().is_some_and(|n| n == new.as_os_str());
        let new = if is_bare {
            old.with_file_name(new)
        } else if new.is_absolute() && new.file_name().is_some() {
            new.to_owned()
        } else {
            return Err(bad());
        };
        match new.parent() {
            Some(folder) if !folder.is_dir() => Err(PostProcessError::NoFolder(folder.to_owned())),
            _ => Ok(Self::File(new)),
        }
    }
}

/// The commands that settings want to run on a finished file, in order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scripts(Vec<String>);

impl Scripts {
    /// Each line of an entry of `output.post_processing_scripts` is a command.
    pub fn of(settings: &DynamicConfig) -> Self {
        let entries = settings.get_or_default(keys::OUTPUT_POST_PROCESSING_SCRIPTS);
        let lines = entries.iter().flat_map(|entry| entry.lines()).map(str::trim);
        Self(lines.filter(|line| !line.is_empty()).map(str::to_owned).collect())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Exactly what the shell gets, so it may contain control characters. Use [`Display`](std::fmt::Display) to show it.
    pub fn commands(&self) -> impl ExactSizeIterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }

    /// Stands for exactly these commands, for remembering that the user approved them. Never keep it in a file that
    /// others can send, such as a project or a preset.
    pub fn fingerprint(&self) -> String {
        let mut hash = Sha256::new();
        for command in &self.0 {
            hash.update((command.len() as u64).to_le_bytes());
            hash.update(command);
        }
        hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// Only for commands that the user typed, or has seen and agreed to.
    pub fn approve(&self) -> Approval {
        Approval(self.clone())
    }
}

/// Commands one below the other, as [`visible`] shows them: nothing in them can hide or pass for something else.
impl std::fmt::Display for Scripts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for command in &self.0 {
            write!(f, "\n  {}", visible(command))?;
        }
        Ok(())
    }
}

/// That the user wants to run some [`Scripts`]. It is good for exactly these and for no others.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Approval(Scripts);

impl Approval {
    /// Enough for settings without scripts, and a refusal of all others.
    pub fn none() -> Self {
        Self::default()
    }

    pub fn covers(&self, scripts: &Scripts) -> bool {
        scripts.is_empty() || self.0 == *scripts
    }
}

/// Runs the scripts of `output.post_processing_scripts` on the file at `path`, one after another, if `approval`
/// covers them. They change it in place, so it should be a temporary file that is moved to its destination
/// afterwards.
///
/// Scripts get the path as their last argument. They find all settings but those about the connection to a printer in
/// environment variables, and the destination in `RSLICER_PP_HOST` and `RSLICER_PP_OUTPUT_NAME`.
/// `layer.first_layer_height` is in `RSLICER_LAYER_FIRST_LAYER_HEIGHT`, with choices in our spelling, and what a
/// filament says about a setting of the printer is in the likes of `RSLICER_FILAMENT_RETRACTION_LENGTH`. Scripts that
/// were written for Orca or its ancestors find everything under their names as well:
/// `SLIC3R_INITIAL_LAYER_PRINT_HEIGHT`, `SLIC3R_PP_HOST`. A script can choose another name by writing it to a file at
/// the path plus `.output_name`. Returns the destination to use.
// Orca: PostProcessor.cpp::run_post_process_scripts_impl
pub fn post_process(
    path: &Path,
    settings: &DynamicConfig,
    approval: &Approval,
    destination: Destination,
) -> Result<Destination, PostProcessError> {
    let scripts = Scripts::of(settings);
    if scripts.is_empty() {
        return Ok(destination);
    }
    if !approval.covers(&scripts) {
        return Err(PostProcessError::NotApproved(scripts));
    }
    let mut name_file = path.as_os_str().to_owned();
    name_file.push(".output_name");
    let name_file = NameFile(name_file.into());
    name_file.remove();

    let mut env: Vec<(OsString, OsString)> = Vec::new();
    for (id, value) in settings.iter().filter(|(id, _)| !id.is_connection()) {
        let name = id.path().replace('.', "_").to_ascii_uppercase();
        env.push((format!("RSLICER_{name}").into(), text::format_value(value).into()));
        if let Some(name) = id.orca_name() {
            let name = name.to_ascii_uppercase();
            env.push((format!("SLIC3R_{name}").into(), text::format_orca(id.def(), value).into()));
        }
    }
    env.extend(destination.env().map(|(key, value)| (key.into(), value)));
    for script in scripts.commands() {
        let owned = || script.to_owned();
        tracing::info!(script, path = %path.display(), "post-processing");
        let output = shell(script, path)
            .envs(env.iter().map(|(k, v)| (k, v)))
            .output()
            .map_err(|source| PostProcessError::Start { script: owned(), source })?;
        let errors = String::from_utf8_lossy(&output.stderr);
        if !output.status.success() {
            let output_text = errors.trim_end().to_owned();
            return Err(PostProcessError::Failed {
                script: owned(),
                status: output.status,
                output: output_text,
            });
        }
        if !errors.is_empty() {
            tracing::warn!(script, %errors, "post-processing script reports");
        }
        if !path.exists() {
            return Err(PostProcessError::Deleted { script: owned() });
        }
    }
    match fs::read_to_string(&name_file.0) {
        Ok(text) => destination.renamed(text.lines().next().unwrap_or("").trim_end()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(destination),
        Err(source) => Err(PostProcessError::File { path: name_file.0.clone(), source }),
    }
}

/// Goes away whatever happens.
struct NameFile(PathBuf);

impl NameFile {
    fn remove(&self) {
        if let Err(e) = fs::remove_file(&self.0)
            && e.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!(path = %self.0.display(), "could not remove: {e}");
        }
    }
}

impl Drop for NameFile {
    fn drop(&mut self) {
        self.remove();
    }
}

#[cfg(not(windows))]
fn shell(script: &str, path: &Path) -> Command {
    // The path is a parameter of the shell rather than part of its script, so nothing in it needs quotes.
    let shell =
        std::env::var_os("SHELL").filter(|s| takes_parameters(Path::new(s))).unwrap_or("/bin/sh".into());
    let mut command = Command::new(shell);
    command.arg("-c").arg(format!("{script} \"$1\"")).arg("sh").arg(path);
    command
}

/// Whether a shell knows `$1`. The user's own shell is preferred as it may set up the path to programs, but some, like
/// fish, have a syntax of their own.
#[cfg(not(windows))]
fn takes_parameters(shell: &Path) -> bool {
    shell.file_name().is_some_and(|n| ["sh", "bash", "zsh", "dash", "ksh"].iter().any(|s| n == *s))
}

#[cfg(windows)]
fn shell(script: &str, path: &Path) -> Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = Command::new("cmd");
    // With /S, only the outer quotes are taken off.
    command.args(["/S", "/C"]).raw_arg(format!("\"{script} \"{}\"\"", path.display()));
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A folder of its own for each test.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("rslicer-{}-{name}", std::process::id()));
            fs::create_dir_all(&path).expect("temporary folders are writable");
            Self(path)
        }

        fn file(&self) -> PathBuf {
            let path = self.0.join("it's a $PLATE.gcode");
            fs::write(&path, "G28\n").expect("writable");
            path
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn with(scripts: &[&str]) -> DynamicConfig {
        let mut settings = DynamicConfig::defaults();
        settings.set(keys::OUTPUT_POST_PROCESSING_SCRIPTS, scripts.iter().map(|s| (*s).into()).collect());
        settings
    }

    fn run(path: &Path, settings: &DynamicConfig, to: Destination) -> Result<Destination, PostProcessError> {
        post_process(path, settings, &Scripts::of(settings).approve(), to)
    }

    fn append(text: &str) -> String {
        format!("f() {{ echo \"{text}\" >> \"$1\"; }}; f")
    }

    #[test]
    fn scripts_change_the_file() {
        let folder = Folder::new("change");
        let path = folder.file();
        let to = Destination::File(folder.0.join("out.gcode"));
        let scripts = format!(
            "\n{}\n  {}\n",
            append("$SLIC3R_LAYER_HEIGHT $RSLICER_LAYER_HEIGHT"),
            append("$SLIC3R_PP_HOST")
        );
        let end = run(&path, &with(&[&scripts, ""]), to.clone()).expect("works");
        assert_eq!(end, to);
        assert_eq!(fs::read_to_string(&path).expect("exists"), "G28\n0.2 0.2\nFile\n");
    }

    #[test]
    fn scripts_rename_the_file() {
        let folder = Folder::new("rename");
        let path = folder.file();
        let rename = |name: &str, to: Destination| {
            let script = format!("f() {{ echo '{name}' > \"$1.output_name\"; }}; f");
            let end = run(&path, &with(&[&script]), to);
            assert_eq!(fs::read_dir(&folder.0).expect("exists").count(), 1, "leaves nothing behind");
            end
        };
        let file = Destination::File(folder.0.join("a.gcode"));
        assert_eq!(
            rename("b.gcode", file.clone()).expect("works"),
            Destination::File(folder.0.join("b.gcode"))
        );
        let error = rename("/no/such/folder/b.gcode", file.clone()).expect_err("no folder");
        assert!(matches!(error, PostProcessError::NoFolder(_)));
        assert!(matches!(rename("sub/b.gcode", file), Err(PostProcessError::BadName { .. })));
        let host = |name: &str| Destination::Host { kind: "OctoPrint".into(), name: name.into() };
        assert_eq!(rename("sub/b.gcode", host("a.gcode")).expect("works"), host("sub/b.gcode"));
    }

    #[test]
    fn failures_are_reported() {
        let folder = Folder::new("fail");
        let path = folder.file();
        let fail = |script: &str| {
            let to = Destination::Host { kind: "Duet".into(), name: "a".into() };
            run(&path, &with(&[script]), to).expect_err("fails")
        };
        let error = fail("echo no filament >&2; exit 3;").to_string();
        assert!(error.contains("no filament") && error.contains('3'), "{error}");
        assert!(matches!(fail("rm"), PostProcessError::Deleted { .. }));
    }

    #[test]
    fn only_approved_commands_run() {
        let folder = Folder::new("approval");
        let path = folder.file();
        let to = Destination::File(folder.0.join("out.gcode"));
        let evil = with(&["touch evil;"]);
        let similar = Scripts::of(&with(&["touch evil; "])).approve();
        assert!(similar.covers(&Scripts::of(&evil)), "space around commands means nothing");
        for approval in [Approval::none(), Scripts::of(&with(&["touch", "evil;"])).approve()] {
            let refused = post_process(&path, &evil, &approval, to.clone());
            assert!(matches!(refused, Err(PostProcessError::NotApproved(s)) if s == Scripts::of(&evil)));
        }
        assert_eq!(fs::read_to_string(&path).expect("exists"), "G28\n");
        assert_eq!(
            post_process(&path, &with(&[" \n"]), &Approval::none(), to.clone()).expect("no scripts"),
            to
        );
    }

    #[test]
    fn fingerprints_and_texts_tell_commands_apart() {
        let print = |scripts: &[&str]| Scripts::of(&with(scripts)).fingerprint();
        assert_eq!(print(&["a\nb"]), print(&["a", " b"]));
        assert_ne!(print(&["ab"]), print(&["a", "b"]));
        assert_eq!(print(&["a"]).len(), 64);
        let shown = Scripts::of(&with(&["rm x #\u{1b}[2K\rls \u{202e}"])).to_string();
        assert_eq!(shown, "\n  rm x #\\u{1b}[2K\\rls \\u{202e}");
    }

    #[test]
    fn scripts_get_no_passwords() {
        let folder = Folder::new("secrets");
        let path = folder.file();
        let mut settings = with(&["f() { env > \"$1\"; }; f"]);
        let private: Vec<_> = rslicer_config::OptionId::all().filter(|id| id.is_connection()).collect();
        for id in &private {
            settings.set_text(*id, "hunter2").expect("they are texts");
        }
        run(&path, &settings, Destination::File(folder.0.join("out.gcode"))).expect("works");
        let env = fs::read_to_string(&path).expect("exists");
        assert!(env.contains("SLIC3R_LAYER_HEIGHT=") && !env.contains("hunter2"), "{env}");
        assert!(!env.contains("SLIC3R_PRINTHOST_APIKEY") && !env.contains("RSLICER_CONNECTION_API_KEY"));
    }
}
