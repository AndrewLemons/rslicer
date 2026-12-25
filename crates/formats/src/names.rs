//! Names of files in archives that everybody reads the same.

/// The name under which a file from somewhere else may go into an archive of ours, or `None` for those that are left out:
/// G-code that does not belong to a plate, and names that some would read as another one.
pub(crate) fn plain_name(name: &str) -> Option<String> {
    if !is_plain(name) {
        return None;
    }
    let lower = name.to_ascii_lowercase();
    let Some(path) = lower.strip_suffix(".gcode") else { return Some(name.to_owned()) };
    let number: usize = path.strip_prefix("metadata/plate_")?.parse().ok()?;
    let new = format!("Metadata/plate_{number}.gcode");
    new.eq_ignore_ascii_case(name).then_some(new)
}

/// Whether a name has only one reading. The writer of archives refuses all others.
pub(crate) fn is_plain(name: &str) -> bool {
    let is_plain = |part: &str| !part.is_empty() && !part.ends_with(['.', ' ']) && !part.starts_with(' ');
    name.len() <= 512
        && !name.contains(|c: char| c.is_control() || c == '\\')
        && name.split('/').all(is_plain)
}
