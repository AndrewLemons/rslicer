//! Files next to a model, such as the images that it is covered with.

use std::fs::File;
use std::io::{Cursor, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use image::{ImageFormat, ImageReader, RgbaImage};

/// Material libraries and images are never larger.
const MAX_SIZE: u64 = 256 << 20;
/// Pixels along a side of an image.
const MAX_SIDE: u32 = 16384;
const MAX_PIXELS: u64 = 512 << 20;

/// The folder of a model. Nothing outside of it can be read, whatever the model says.
pub(crate) struct Folder(Option<PathBuf>);

impl Folder {
    /// Without a folder, there are no other files.
    pub fn new(path: Option<&Path>) -> Self {
        let path = path.map(|path| if path.as_os_str().is_empty() { Path::new(".") } else { path });
        Self(path.and_then(|path| path.canonicalize().ok()))
    }

    /// Finds a file by the path in the model. Models are often moved without adapting these, so that the name alone will do.
    pub fn read(&self, name: &str) -> Option<Vec<u8>> {
        let root = self.0.as_ref()?;
        let name = name.trim().trim_matches('"').replace('\\', "/");
        let path = Path::new(&name);
        let is_inside = path.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
        if is_inside && let Some(data) = self.read_inside(&root.join(path)) {
            return Some(data);
        }
        let base = path.file_name()?;
        self.read_inside(&root.join(base)).or_else(|| {
            let mut files: Vec<_> =
                root.read_dir().ok()?.filter_map(|entry| Some(entry.ok()?.file_name())).collect();
            files.sort_unstable();
            let file = files.into_iter().find(|file| file.eq_ignore_ascii_case(base))?;
            self.read_inside(&root.join(file))
        })
    }

    fn read_inside(&self, path: &Path) -> Option<Vec<u8>> {
        // A link in a downloaded folder could lead anywhere.
        let path =
            path.canonicalize().ok().filter(|path| self.0.as_ref().is_some_and(|r| path.starts_with(r)))?;
        read_file(&path, MAX_SIZE).ok()
    }

    pub fn image(&self, name: &str) -> Option<Arc<RgbaImage>> {
        let image = self.read(name).and_then(|data| decode_image(&data));
        if image.is_none() {
            tracing::warn!(name, "an image is missing or damaged");
        }
        image
    }
}

/// Reads a file of limited size, and nothing that is not a file, which might never end.
pub(crate) fn read_file(path: &Path, limit: u64) -> std::io::Result<Vec<u8>> {
    if !path.metadata()?.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "it is not a file"));
    }
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut data = Vec::with_capacity(size.min(limit) as usize + 1);
    file.take(limit + 1).read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Err(std::io::Error::new(std::io::ErrorKind::FileTooLarge, "the file is too large"));
    }
    Ok(data)
}

/// Reads a PNG or JPEG image.
pub(crate) fn decode_image(data: &[u8]) -> Option<Arc<RgbaImage>> {
    let mut reader = ImageReader::new(Cursor::new(data)).with_guessed_format().ok()?;
    if !matches!(reader.format()?, ImageFormat::Png | ImageFormat::Jpeg) {
        return None;
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_PIXELS);
    reader.limits(limits);
    Some(Arc::new(reader.decode().ok()?.into_rgba8()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_files_of_the_folder_can_be_read() {
        let root = std::env::temp_dir().join(format!("rslicer-folder-{}", std::process::id()));
        let inside = root.join("inside");
        std::fs::create_dir_all(inside.join("maps")).unwrap();
        std::fs::write(root.join("secret.txt"), "secret").unwrap();
        std::fs::write(inside.join("Lib.mtl"), "library").unwrap();
        std::fs::write(inside.join("maps/a b.png"), "image").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("secret.txt"), inside.join("link.txt")).unwrap();
        let folder = Folder::new(Some(&inside));
        for (name, content) in [
            ("Lib.mtl", Some("library")),
            ("lib.MTL", Some("library")),
            ("C:\\Users\\x\\Lib.mtl", Some("library")),
            ("/home/x/lib.mtl", Some("library")),
            ("./maps/a b.png", Some("image")),
            ("maps\\a b.png", Some("image")),
            ("../secret.txt", None),
            ("maps/../../secret.txt", None),
            ("link.txt", None),
            ("maps", None),
            ("", None),
            ("..", None),
        ] {
            assert_eq!(folder.read(name).as_deref(), content.map(str::as_bytes), "{name}");
        }
        assert_eq!(folder.read(&root.join("secret.txt").to_string_lossy()), None);
        assert_eq!(Folder::new(None).read("Lib.mtl"), None);
        std::fs::remove_dir_all(root).unwrap();
    }
}
