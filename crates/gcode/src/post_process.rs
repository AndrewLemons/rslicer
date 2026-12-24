//! Scripts of the user that change a finished file.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use rslicer_config::DynamicConfig;

#[derive(Debug, thiserror::Error)]
pub enum PostProcessError {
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
    fn env(&self) -> [(&'static str, std::ffi::OsString); 2] {
        let (host, name) = match self {
            Self::File(path) => ("File".into(), path.clone().into_os_string()),
            Self::Host { kind, name } => (kind.into(), name.into()),
        };
        [("SLIC3R_PP_HOST", host), ("SLIC3R_PP_OUTPUT_NAME", name)]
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

/// Runs the scripts of `post_process` on the file at `path`, one after another. They change it in place, so it should be
/// a temporary file that is moved to its destination afterwards.
///
/// Each line of an entry is a command for the shell, and gets the path as its last argument. Scripts find all settings
/// in environment variables such as `SLIC3R_LAYER_HEIGHT`, and the destination in `SLIC3R_PP_HOST` and
/// `SLIC3R_PP_OUTPUT_NAME`. A script can choose another name by writing it to a file at the path plus `.output_name`.
/// Returns the destination to use.
// Orca: PostProcessor.cpp::run_post_process_scripts_impl
pub fn post_process<'a>(
    path: &Path,
    scripts: impl IntoIterator<Item = &'a str>,
    settings: &DynamicConfig,
    destination: Destination,
) -> Result<Destination, PostProcessError> {
    let scripts: Vec<&str> =
        scripts.into_iter().flat_map(str::lines).map(str::trim).filter(|s| !s.is_empty()).collect();
    if scripts.is_empty() {
        return Ok(destination);
    }
    let mut name_file = path.as_os_str().to_owned();
    name_file.push(".output_name");
    let name_file = NameFile(name_file.into());
    name_file.remove();

    let mut env: Vec<_> = settings
        .iter()
        .filter_map(|(id, _)| {
            Some((format!("SLIC3R_{}", id.key().to_ascii_uppercase()).into(), settings.text(id)?.into()))
        })
        .collect::<Vec<(std::ffi::OsString, std::ffi::OsString)>>();
    env.extend(destination.env().map(|(key, value)| (key.into(), value)));
    for script in scripts {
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

    fn append(text: &str) -> String {
        format!("f() {{ echo \"{text}\" >> \"$1\"; }}; f")
    }

    #[test]
    fn scripts_change_the_file() {
        let folder = Folder::new("change");
        let path = folder.file();
        let settings = DynamicConfig::defaults();
        let to = Destination::File(folder.0.join("out.gcode"));
        let scripts = format!("\n{}\n  {}\n", append("$SLIC3R_LAYER_HEIGHT"), append("$SLIC3R_PP_HOST"));
        let end = post_process(&path, [scripts.as_str(), ""], &settings, to.clone()).expect("works");
        assert_eq!(end, to);
        assert_eq!(fs::read_to_string(&path).expect("exists"), "G28\n0.2\nFile\n");
    }

    #[test]
    fn scripts_rename_the_file() {
        let folder = Folder::new("rename");
        let path = folder.file();
        let settings = DynamicConfig::defaults();
        let run = |name: &str, to: Destination| {
            let script = format!("f() {{ echo '{name}' > \"$1.output_name\"; }}; f");
            let end = post_process(&path, [script.as_str()], &settings, to);
            assert_eq!(fs::read_dir(&folder.0).expect("exists").count(), 1, "leaves nothing behind");
            end
        };
        let file = Destination::File(folder.0.join("a.gcode"));
        assert_eq!(run("b.gcode", file.clone()).expect("works"), Destination::File(folder.0.join("b.gcode")));
        let error = run("/no/such/folder/b.gcode", file.clone()).expect_err("no folder");
        assert!(matches!(error, PostProcessError::NoFolder(_)));
        assert!(matches!(run("sub/b.gcode", file), Err(PostProcessError::BadName { .. })));
        let host = |name: &str| Destination::Host { kind: "OctoPrint".into(), name: name.into() };
        assert_eq!(run("sub/b.gcode", host("a.gcode")).expect("works"), host("sub/b.gcode"));
    }

    #[test]
    fn failures_are_reported() {
        let folder = Folder::new("fail");
        let path = folder.file();
        let run = |script: &str| {
            let to = Destination::Host { kind: "Duet".into(), name: "a".into() };
            post_process(&path, [script], &DynamicConfig::defaults(), to).expect_err("fails")
        };
        let error = run("echo no filament >&2; exit 3;").to_string();
        assert!(error.contains("no filament") && error.contains('3'), "{error}");
        assert!(matches!(run("rm"), PostProcessError::Deleted { .. }));
    }
}
