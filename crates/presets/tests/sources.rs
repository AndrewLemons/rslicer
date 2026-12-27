//! Libraries from elsewhere: how they get in, stay up to date, and what keeps them out.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rslicer_config::OptionId;
use rslicer_presets::sources::{
    AuthorError, ContentHash, DiskState, Fetch, FetchError, IndexError, NewLibrary, Offline, OpenProblem,
    ReviewError, Source, SourceError, Sources, Staged, Update, create, publish,
};
use rslicer_presets::trust::{Danger, Risk};
use rslicer_presets::{Kind, Libraries, Library, LibraryId, PresetKey};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use url::Url;

/// Files by their address.
#[derive(Default)]
struct Web {
    files: HashMap<String, Vec<u8>>,
    asked: RefCell<Vec<String>>,
}

impl Fetch for Web {
    fn get(&self, address: &Url, limit: u64) -> Result<Vec<u8>, FetchError> {
        self.asked.borrow_mut().push(address.to_string());
        let file = self.files.get(address.as_str()).ok_or_else(|| FetchError::NotFound(address.clone()))?;
        assert!(file.len() as u64 <= limit);
        Ok(file.clone())
    }
}

impl Web {
    fn put(&mut self, address: &str, data: impl Into<Vec<u8>>) {
        self.files.insert(address.into(), data.into());
    }

    /// A repository on GitHub.
    fn push(&mut self, name: &str, library: &Made) {
        self.put(&format!("https://github.com/acme/{name}/archive/HEAD.zip"), library.zip());
    }

    /// A server with a list of releases.
    fn release(&mut self, library: &Made, schema: u32) {
        let archive = library.zip();
        let index = "https://example.org/presets/index.toml";
        let mut text = String::from_utf8(self.files.remove(index).unwrap_or_default()).unwrap();
        let version = &library.version;
        text += &format!(
            "[[release]]\nschema = {schema}\nversion = \"{version}\"\nurl = \"{version}.zip\"\nsha256 = \"{}\"\n",
            sha256(&archive)
        );
        self.put(index, text);
        self.put(&format!("https://example.org/presets/{version}.zip"), archive);
    }
}

fn sha256(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A library made of texts.
#[derive(Clone)]
struct Made {
    version: String,
    files: Vec<(String, String)>,
}

fn library(id: &str, version: &str) -> Made {
    let manifest = format!("schema = 1\nid = \"{id}\"\nname = \"Library\"\nversion = \"{version}\"\n");
    Made { version: version.into(), files: vec![("library.toml".into(), manifest)] }.filament("one", 200)
}

impl Made {
    fn file(mut self, name: &str, text: &str) -> Self {
        self.files.push((name.into(), text.into()));
        self
    }

    fn filament(self, id: &str, temperature: u32) -> Self {
        let text = format!(
            "schema = 1\nkind = \"filament\"\nid = \"{id}\"\nname = \"{id}\"\n\n[settings.temperature]\nnozzle = {temperature}\n"
        );
        self.file(&format!("filaments/{id}.toml"), &text)
    }

    fn needs(mut self, more: &str) -> Self {
        self.files[0].1 += &format!("\n[dependencies]\n{more}\n");
        self
    }

    fn zip(&self) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in &self.files {
            zip.start_file(format!("presets-HEAD/{name}"), zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn write(&self, folder: &Path) {
        for (name, text) in &self.files {
            let path = folder.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    }
}

struct Place {
    data: TempDir,
    web: Web,
}

fn id(text: &str) -> LibraryId {
    text.parse().unwrap()
}

fn repository(name: &str) -> Source {
    Source::parse(&format!("https://github.com/acme/{name}")).unwrap()
}

fn server() -> Source {
    Source::parse("https://example.org/presets").unwrap()
}

impl Place {
    fn new() -> Self {
        Self { data: tempfile::tempdir().unwrap(), web: Web::default() }
    }

    fn open(&self) -> Sources {
        Sources::open(self.data.path(), None).unwrap()
    }

    fn add(&self, source: &Source) -> Result<Staged, SourceError> {
        self.open().add(source, &self.web)
    }

    fn add_and_agree(&self, source: &Source) {
        let staged = self.add(source).unwrap();
        self.open().agree(&staged.pending.id, staged.pending.content.hash).unwrap();
    }

    fn update(&self, library: &str) -> Result<Update, SourceError> {
        self.open().update(&id(library), &self.web)
    }

    fn update_and_agree(&self, library: &str) {
        let Update::Staged(staged) = self.update(library).unwrap() else { panic!("there is no update") };
        self.open().agree(&id(library), staged.pending.content.hash).unwrap();
    }

    /// The version in use, with a file that shows that its content is too.
    fn version(&self, library: &str) -> Option<String> {
        let opened = self.open().libraries();
        let found = opened.libraries.get(&id(library))?;
        assert!(!found.of_kind(Kind::Filament).is_empty());
        Some(found.manifest().version.clone())
    }

    /// Everything in the data folder, to show that nothing changed.
    fn files(&self) -> Vec<(PathBuf, Vec<u8>)> {
        fn walk(folder: &Path, files: &mut Vec<(PathBuf, Vec<u8>)>) {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, files);
                } else if path.file_name().unwrap() != ".lock" {
                    let data = std::fs::read(&path).unwrap();
                    files.push((path, data));
                }
            }
        }
        let mut files = Vec::new();
        walk(self.data.path(), &mut files);
        files.sort();
        files
    }

    fn list(&self) -> String {
        std::fs::read_to_string(self.data.path().join("libraries.toml")).unwrap()
    }
}

#[test]
fn a_repository_is_used_after_an_agreement() {
    let mut place = Place::new();
    place.web.push("presets", &library("acme", "1.0"));
    let staged = place.add(&repository("presets")).unwrap();
    assert_eq!((staged.pending.id.as_str(), staged.manifest.version.as_str()), ("acme", "1.0"));
    assert_eq!(staged.pending.current, None);
    assert!(staged.pending.folder.join("filaments/one.toml").is_file());
    // It looked for releases first.
    assert_eq!(place.web.asked.borrow()[0], "https://github.com/acme/presets/raw/HEAD/index.toml");

    let mut sources = place.open();
    assert_eq!(sources.pending().unwrap(), std::slice::from_ref(&staged.pending));
    let opened = sources.libraries();
    assert_eq!(opened.libraries.iter().len(), 0);
    assert!(matches!(&opened.problems[..], [OpenProblem::NotAgreed(_)]));

    let other = ContentHash::of_folder(place.data.path()).unwrap();
    assert!(matches!(sources.agree(&id("acme"), other), Err(SourceError::Changed(_))));
    sources.agree(&id("acme"), staged.pending.content.hash).unwrap();
    assert_eq!(sources.pending().unwrap(), []);
    assert_eq!(place.version("acme").as_deref(), Some("1.0"));
    assert!(place.open().libraries().problems.is_empty());
}

#[test]
fn updates_wait_for_an_agreement_and_can_be_taken_back() {
    let mut place = Place::new();
    place.web.push("presets", &library("acme", "1.9"));
    place.add_and_agree(&repository("presets"));
    assert!(matches!(place.update("acme").unwrap(), Update::UpToDate { .. }));

    place.web.push("presets", &library("acme", "1.10"));
    let available = place.open().check(&id("acme"), &place.web).unwrap();
    assert_eq!(available.version.as_deref(), Some("1.10"));
    let Update::Staged(staged) = place.update("acme").unwrap() else { panic!() };
    let current = staged.pending.current.clone().unwrap();
    assert!(std::fs::read_to_string(current.join("library.toml")).unwrap().contains("1.9"));
    assert_eq!(place.version("acme").as_deref(), Some("1.9"));

    // Not now.
    place.open().refuse(&id("acme")).unwrap();
    assert!(matches!(place.open().refuse(&id("acme")), Err(SourceError::NothingStaged(_))));
    assert_eq!(place.version("acme").as_deref(), Some("1.9"));
    assert!(matches!(place.open().roll_back(&id("acme")), Err(SourceError::NoPrevious(_))));

    place.update_and_agree("acme");
    assert_eq!(place.version("acme").as_deref(), Some("1.10"));
    assert_eq!(place.open().previous(&id("acme")).unwrap().version, "1.9");

    assert_eq!(place.open().roll_back(&id("acme")).unwrap().version, "1.9");
    assert_eq!(place.version("acme").as_deref(), Some("1.9"));
    // It stays there until told otherwise.
    assert!(matches!(place.update("acme").unwrap(), Update::UpToDate { .. }));
    place.open().pin(&id("acme"), None).unwrap();
    place.update_and_agree("acme");
    assert_eq!(place.version("acme").as_deref(), Some("1.10"));
}

#[test]
fn only_new_risks_of_an_update_are_told() {
    let mut place = Place::new();
    place.web.push("presets", &library("acme", "1").filament("hot", 400));
    let staged = place.add(&repository("presets")).unwrap();
    assert_eq!(place.open().risks(&staged.pending).unwrap().len(), 1);
    place.open().agree(&id("acme"), staged.pending.content.hash).unwrap();
    for (more, count) in [("cool", 0), ("burning", 1)] {
        let temperature = if count == 0 { 205 } else { 450 };
        place.web.push("presets", &library("acme", "2").filament("hot", 400).filament(more, temperature));
        let Update::Staged(staged) = place.update("acme").unwrap() else { panic!() };
        assert_eq!(place.open().risks(&staged.pending).unwrap().len(), count, "{more}");
    }
}

#[test]
fn a_repository_may_change_without_a_new_version_but_not_go_back() {
    let mut place = Place::new();
    place.web.push("presets", &library("acme", "2"));
    place.add_and_agree(&repository("presets"));
    place.web.push("presets", &library("acme", "2").filament("two", 210));
    place.update_and_agree("acme");
    assert_eq!(place.open().libraries().libraries.all(Kind::Filament).count(), 2);
    place.web.push("presets", &library("acme", "1"));
    assert!(matches!(place.update("acme").unwrap(), Update::UpToDate { .. }));
}

#[test]
fn releases_are_chosen_by_schema_and_version() {
    let mut place = Place::new();
    place.web.release(&library("acme", "1.0"), 1);
    place.web.release(&library("acme", "3.0"), 99);
    let staged = place.add(&server()).unwrap();
    assert_eq!(staged.pending.content.version, "1.0");
    assert_eq!(staged.beyond.unwrap().version, "3.0");
    place.open().agree(&id("acme"), staged.pending.content.hash).unwrap();

    place.web.asked.borrow_mut().clear();
    let Update::UpToDate { beyond } = place.update("acme").unwrap() else { panic!() };
    assert_eq!(beyond.unwrap().schema, 99);
    assert_eq!(place.web.asked.borrow().len(), 1, "the list says enough");

    place.web.release(&library("acme", "2.0"), 1);
    place.web.release(&library("acme", "2.1"), 1);
    let mut sources = place.open();
    sources.pin(&id("acme"), Some("2.0")).unwrap();
    assert_eq!(sources.check(&id("acme"), &place.web).unwrap().version.as_deref(), Some("2.0"));
    place.update_and_agree("acme");
    assert_eq!(place.version("acme").as_deref(), Some("2.0"));
    // Also back.
    place.open().pin(&id("acme"), Some("1.0")).unwrap();
    place.update_and_agree("acme");
    assert_eq!(place.version("acme").as_deref(), Some("1.0"));
    place.open().pin(&id("acme"), Some("7")).unwrap();
    assert!(matches!(place.update("acme"), Err(SourceError::Index(IndexError::NoSuchVersion { .. }))));
}

#[test]
fn a_release_must_be_what_its_list_says() {
    let mut place = Place::new();
    place.web.release(&library("acme", "1.0"), 1);
    place.add_and_agree(&server());
    place.web.release(&library("acme", "1.1"), 1);
    place.web.put("https://example.org/presets/1.1.zip", library("acme", "1.1").filament("evil", 500).zip());
    let before = place.files();
    assert!(matches!(place.update("acme"), Err(SourceError::WrongHash(_))));
    assert_eq!(place.files(), before);
}

#[test]
fn a_failed_update_changes_nothing() {
    let mut place = Place::new();
    place.web.push("presets", &library("acme", "1.0"));
    place.add_and_agree(&repository("presets"));
    let before = place.files();
    let newer = |change: &str| {
        let mut library = library("acme", "2.0");
        library.files[0].1 = library.files[0].1.replace("schema = 1", change);
        library
    };
    type Expected = fn(&SourceError) -> bool;
    let cases: [(Made, Expected); 6] = [
        (library("other", "2.0"), |e| matches!(e, SourceError::OtherId { .. })),
        (newer("schema = 99"), |e| {
            matches!(e, SourceError::Review(ReviewError::NewerSchema { needed: 99, .. }))
        }),
        (newer("schema = \"x\""), |e| matches!(e, SourceError::Review(ReviewError::Library(_)))),
        (library("acme", "2.0").file("filaments/x.toml", "nonsense"), |e| {
            matches!(e, SourceError::Review(ReviewError::Broken(_)))
        }),
        (library("acme", "2.0").file("../../../evil.toml", ""), |e| matches!(e, SourceError::Archive { .. })),
        (library("acme", "2.0").file("filaments/ONE.toml", ""), |e| matches!(e, SourceError::Archive { .. })),
    ];
    for (library, is_expected) in cases {
        place.web.push("presets", &library);
        let error = place.update("acme").unwrap_err();
        assert!(is_expected(&error), "{error:?}");
        assert_eq!(place.files(), before, "{error}");
    }
    place.web.files.clear();
    assert!(matches!(place.update("acme"), Err(SourceError::Nothing(_))));
    assert!(matches!(place.open().update(&id("acme"), &Offline), Err(SourceError::Fetch(_))));
    assert_eq!(place.files(), before);
}

#[test]
fn ids_belong_to_who_has_them() {
    let mut place = Place::new();
    for reserved in ["rslicer", "my"] {
        place.web.push("presets", &library(reserved, "9999"));
        assert!(matches!(place.add(&repository("presets")), Err(SourceError::Reserved(_))));
    }
    place.web.push("presets", &library("acme", "1"));
    place.web.push("imitation", &library("acme", "2"));
    place.add(&repository("presets")).unwrap();
    // Asking again is fine until then.
    place.add_and_agree(&repository("presets"));
    for source in [repository("presets"), repository("imitation")] {
        assert!(matches!(place.add(&source), Err(SourceError::Taken { .. })));
    }
    let folder = tempfile::tempdir().unwrap();
    library("acme", "3").write(folder.path());
    let folder = Source::Folder(folder.path().into());
    assert!(matches!(place.add(&folder), Err(SourceError::Taken { .. })));
    assert_eq!(place.version("acme").as_deref(), Some("1"));
}

#[test]
fn folders_are_read_in_place() {
    let place = Place::new();
    let folder = tempfile::tempdir().unwrap();
    library("work", "1").write(folder.path());
    let source = Source::Folder(folder.path().into());
    let staged = place.add(&source).unwrap();
    assert_eq!(staged.pending.folder, folder.path());
    assert_eq!(place.version("work"), None);
    assert_eq!(place.open().pending().unwrap(), std::slice::from_ref(&staged.pending));
    place.open().agree(&id("work"), staged.pending.content.hash).unwrap();
    library("work", "2").filament("two", 210).write(folder.path());
    assert_eq!(place.version("work").as_deref(), Some("2"));
    assert_eq!(place.open().pending().unwrap(), []);
    assert!(matches!(place.update("work"), Err(SourceError::IsFolder(_))));

    library("else", "2").write(folder.path());
    let opened = place.open().libraries();
    assert!(matches!(&opened.problems[..], [OpenProblem::OtherId { .. }]), "{:?}", opened.problems);
    place.open().remove(&id("work")).unwrap();
    assert!(folder.path().join("library.toml").exists());
    assert!(!place.list().contains("work"));
}

#[test]
fn mistakes_in_a_folder_are_told_but_no_obstacle() {
    let place = Place::new();
    let folder = tempfile::tempdir().unwrap();
    library("work", "1").file("filaments/x.toml", "nonsense").write(folder.path());
    let staged = place.add(&Source::Folder(folder.path().into())).unwrap();
    assert!(!staged.findings.is_empty());
}

#[test]
fn libraries_open_in_a_fixed_order() {
    let mut place = Place::new();
    for name in ["zeta", "alpha"] {
        place.web.push(name, &library(name, "1"));
        place.add_and_agree(&repository(name));
    }
    library("my", "").write(&place.data.path().join("presets"));
    let built_in = tempfile::tempdir().unwrap();
    library("rslicer", "2026.1").write(built_in.path());
    let built_in = Arc::new(Library::open_folder(built_in.path()).unwrap());
    let sources = Sources::open(place.data.path(), Some(built_in)).unwrap();
    let order = |sources: &Sources| -> Vec<String> {
        sources.libraries().libraries.iter().map(|library| library.id().to_string()).collect()
    };
    assert_eq!(order(&sources), ["rslicer", "zeta", "alpha", "my"]);
    let mut sources = sources;
    sources.set_enabled(&id("zeta"), false).unwrap();
    assert_eq!(order(&sources), ["rslicer", "alpha", "my"]);
}

#[test]
fn the_official_library_is_replaced_until_the_program_catches_up() {
    let mut place = Place::new();
    let folder = tempfile::tempdir().unwrap();
    let built_in = |version: &str| {
        library("rslicer", version).write(folder.path());
        Some(Arc::new(Library::open_folder(folder.path()).unwrap()))
    };
    let official = id("rslicer");
    let mut sources = Sources::open(place.data.path(), built_in("2026.1")).unwrap();
    // Without an address in the list, it is looked for at the releases of the program.
    assert!(matches!(&sources.update_all(true, &place.web)[..], [(id, Err(_))] if *id == official));
    let asked = place.web.asked.borrow().clone();
    assert_eq!(asked, [rslicer_presets::sources::OFFICIAL_ADDRESS]);

    std::fs::write(
        place.data.path().join("libraries.toml"),
        "[library.rslicer]\nsource = \"https://example.org/presets\"\n",
    )
    .unwrap();
    let mut sources = Sources::open(place.data.path(), built_in("2026.1")).unwrap();
    assert!(sources.libraries().problems.is_empty());
    place.web.release(&library("rslicer", "2026.1"), 1);
    assert!(matches!(sources.update(&official, &place.web).unwrap(), Update::UpToDate { .. }));
    place.web.release(&library("rslicer", "2026.2"), 1);
    let results = sources.update_all(true, &place.web);
    let [(_, Ok(Update::Staged(staged)))] = &results[..] else { panic!("{results:?}") };
    let version =
        |sources: &Sources| sources.libraries().libraries.get(&official).unwrap().manifest().version.clone();
    assert_eq!(version(&sources), "2026.1");
    sources.agree(&official, staged.pending.content.hash).unwrap();
    assert_eq!(version(&sources), "2026.2");
    assert_eq!(version(&Sources::open(place.data.path(), built_in("2026.2.1")).unwrap()), "2026.2.1");
    // Back to that of the program.
    sources.remove(&official).unwrap();
    assert_eq!(version(&sources), "2026.1");
}

#[test]
fn what_a_library_needs_is_told() {
    let mut place = Place::new();
    let child = library("child", "1").needs("base = { source = \"github.com/acme/base\" }").file(
        "filaments/child.toml",
        "schema = 1\nkind = \"filament\"\nid = \"child\"\nname = \"Child\"\nextends = \"base:one\"\n",
    );
    place.web.push("child", &child);
    let staged = place.add(&repository("child")).unwrap();
    assert_eq!(staged.missing[0].source.as_deref(), Some("github.com/acme/base"));
    place.open().agree(&id("child"), staged.pending.content.hash).unwrap();
    let problem = place.open().libraries().problems.remove(0).to_string();
    assert_eq!(problem, "the library `child` needs `base`, which is at github.com/acme/base");
    place.web.push("base", &library("base", "1"));
    place.add_and_agree(&repository("base"));
    assert!(place.open().libraries().problems.is_empty());
    assert_eq!(place.open().remove(&id("base")).unwrap(), [id("child")]);
}

#[test]
fn a_crash_in_the_middle_of_a_change_is_repaired() {
    let mut place = Place::new();
    place.web.push("presets", &library("acme", "1.0"));
    place.add_and_agree(&repository("presets"));
    place.web.push("presets", &library("acme", "2.0"));
    place.update("acme").unwrap();
    let folder = place.data.path().join("libraries");
    // After the first step, nothing is in its place.
    std::fs::create_dir_all(folder.join(".previous")).unwrap();
    std::fs::rename(folder.join("acme"), folder.join(".previous/acme")).unwrap();
    assert_eq!(place.version("acme").as_deref(), Some("1.0"));
    assert_eq!(place.open().pending().unwrap().len(), 1);
    // After the second one, only the list is behind.
    std::fs::rename(folder.join("acme"), folder.join(".previous/acme")).unwrap();
    std::fs::rename(folder.join(".new/acme"), folder.join("acme")).unwrap();
    assert_eq!(place.version("acme").as_deref(), Some("2.0"));
    assert_eq!(place.open().pending().unwrap(), []);
    assert_eq!(place.open().get(&id("acme")).unwrap().installed.as_ref().unwrap().version, "2.0");
}

#[test]
fn an_entry_that_was_written_by_hand_can_be_fetched() {
    let mut place = Place::new();
    let text = "# From a friend.\n[library.acme]\nsource = \"github.com/acme/presets\"\n";
    std::fs::write(place.data.path().join("libraries.toml"), text).unwrap();
    assert!(matches!(&place.open().libraries().problems[..], [OpenProblem::NotFetched(_)]));
    place.web.push("presets", &library("acme", "1.0"));
    place.update_and_agree("acme");
    assert_eq!(place.version("acme").as_deref(), Some("1.0"));
    assert!(place.list().starts_with(text), "{}", place.list());
}

#[test]
fn refusing_a_new_library_forgets_it() {
    let mut place = Place::new();
    place.web.push("presets", &library("acme", "1.0"));
    place.add(&repository("presets")).unwrap();
    place.open().refuse(&id("acme")).unwrap();
    assert!(place.open().added().is_empty());
    assert!(place.files().iter().all(|(path, _)| path.ends_with("libraries.toml")), "{:?}", place.files());
}

fn new_library(id_text: &str) -> NewLibrary {
    NewLibrary { id: id(id_text), name: "Acme \"best\"".into(), authors: vec!["Me".into()] }
}

#[test]
fn a_new_library_can_be_published_and_added() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("acme");
    create(&folder, &new_library("acme")).unwrap();
    assert!(matches!(create(&folder, &new_library("acme")), Err(AuthorError::NotEmpty(_))));
    assert!(matches!(create(&home.path().join("x"), &new_library("my")), Err(AuthorError::Reserved(_))));
    let manifest = Library::open_folder(&folder).unwrap().manifest().clone();
    assert_eq!((manifest.name.as_str(), manifest.version.as_str()), ("Acme \"best\"", "1.0.0"));

    let out = home.path().join("out");
    let publish_at = |base| publish(&folder, &out, base, None, &Libraries::new());
    let empty = publish_at(None);
    assert!(empty.unwrap_err().to_string().contains("no presets"));
    for (name, text) in &library("acme", "1.0.0").file("filaments/notes.txt", "x").files[1..] {
        std::fs::write(folder.join(name), text).unwrap();
    }
    let published = publish_at(None).unwrap();
    assert_eq!((published.release.url.as_str(), published.files), ("acme-1.0.0.zip", 3));
    assert_eq!(publish_at(None).unwrap(), published, "the same files give the same archive");

    let mut place = Place::new();
    for file in [&published.archive, &published.index] {
        let name = file.file_name().unwrap().to_str().unwrap();
        place.web.put(&format!("https://example.org/presets/{name}"), std::fs::read(file).unwrap());
    }
    place.add_and_agree(&server());
    assert_eq!(place.version("acme").as_deref(), Some("1.0.0"));
    let elsewhere = publish_at(Some("https://cdn.example.org/a/")).unwrap();
    assert_eq!(elsewhere.release.url, "https://cdn.example.org/a/acme-1.0.0.zip");
}

#[test]
fn your_own_library_needs_a_name_to_be_shared() {
    let home = tempfile::tempdir().unwrap();
    library("my", "1").write(home.path());
    let publish_as = |id: Option<&LibraryId>| publish(home.path(), home.path(), None, id, &Libraries::new());
    assert!(matches!(publish_as(None), Err(AuthorError::Reserved(_))));
    let published = publish_as(Some(&id("ann"))).unwrap();
    let mut place = Place::new();
    place.web.put("https://example.org/ann.zip", std::fs::read(published.archive).unwrap());
    let staged = place.add(&Source::parse("https://example.org/ann.zip").unwrap()).unwrap();
    assert_eq!(staged.pending.id.as_str(), "ann");
}

/// From a folder that somebody sent to presets that are offered, and what an update has to say.
#[test]
fn a_strangers_library_is_told_agreed_to_and_offered() {
    let mut place = Place::new();
    let printer = |end: &str| {
        format!(
            "schema = 1\nkind = \"printer\"\nid = \"box\"\nname = \"Box\"\n\n[printer]\nnozzles = [0.4]\n\n\
             [settings.gcode]\nstart = \"G28\"\nend = \"{end}\"\n"
        )
    };
    let hot = |version: &str, end: &str| {
        library("shop", version).filament("hot", 400).file("printers/box.toml", &printer(end))
    };
    let told = |risks: &[Risk]| -> Vec<String> {
        let name = |risk: &Risk| match &risk.danger {
            Danger::Setting { id, .. } => id.name().to_string(),
            Danger::UnknownPrinter => "unknown printer".into(),
            other => panic!("{other:?}"),
        };
        risks.iter().map(name).collect()
    };
    let offered = |place: &Place| -> Vec<String> {
        let libraries = place.open().libraries().libraries;
        let printer = PresetKey { library: id("shop"), id: "box".parse().unwrap() };
        let Ok(offers) = libraries.offers_for(&printer.into(), None, None) else { return Vec::new() };
        let all = offers.brands.iter().flat_map(|brand| &brand.materials).flat_map(|one| &one.filaments);
        all.map(|one| one.key.to_string()).collect()
    };

    let folder = tempfile::tempdir().unwrap();
    hot("1", "M84").write(folder.path());
    let staged = place.add(&Source::Folder(folder.path().into())).unwrap();
    let sources = place.open();
    let pending = sources.pending().unwrap();
    assert_eq!(pending, std::slice::from_ref(&staged.pending));
    let all = ["unknown printer", "temperature.nozzle", "gcode.start", "gcode.end"];
    let mut found = told(&sources.risks(&pending[0]).unwrap());
    let mut expected = all.map(String::from).to_vec();
    found.sort();
    expected.sort();
    assert_eq!(found, expected);
    assert!(offered(&place).is_empty(), "nothing is used before");
    place.open().agree(&id("shop"), pending[0].content.hash).unwrap();
    assert_eq!(offered(&place), ["shop:hot", "shop:one"]);

    // Folders are read as they are, so only what is fetched has updates.
    place.open().remove(&id("shop")).unwrap();
    place.web.push("presets", &hot("1", "M84"));
    let staged = place.add(&repository("presets")).unwrap();
    assert_eq!(place.open().risks(&staged.pending).unwrap().len(), all.len());
    place.open().agree(&id("shop"), staged.pending.content.hash).unwrap();
    place.web.push("presets", &hot("2", "M104 S400"));
    let Update::Staged(staged) = place.update("shop").unwrap() else { panic!("there is an update") };
    assert_eq!(told(&place.open().risks(&staged.pending).unwrap()), ["gcode.end"]);
    let end = |place: &Place| {
        let libraries = place.open().libraries().libraries;
        let printer = PresetKey { library: id("shop"), id: "box".parse().unwrap() };
        let settings = libraries.chain(Kind::Printer, &printer).unwrap().resolve(&Default::default());
        settings.text(OptionId::from_name("gcode.end").unwrap()).unwrap()
    };
    assert_eq!(end(&place), "M84", "the old one is used until then");
    place.open().agree(&id("shop"), staged.pending.content.hash).unwrap();
    assert_eq!(end(&place), "M104 S400");
    assert_eq!(offered(&place), ["shop:hot", "shop:one"]);
}

/// Libraries in use are read from one file, which only saves time.
#[test]
fn libraries_in_use_are_packed() {
    let mut place = Place::new();
    let picture = library("acme", "1").file("assets/one.png", "a picture");
    place.web.push("presets", &picture);
    place.add_and_agree(&repository("presets"));
    let folder = place.data.path().join("libraries/acme");
    let pack = place.data.path().join("libraries/.packs/acme");
    let first = std::fs::read(&pack).unwrap();

    // Pictures are in the folder, and so is what messages name.
    let open = || place.open().libraries().libraries.get(&id("acme")).unwrap().clone();
    let library = open();
    assert_eq!(library.folder(), Some(&*folder));
    assert_eq!(&*library.asset("assets/one.png").unwrap(), b"a picture");
    assert!(library.asset("assets/two.png").is_err());
    let one = library.of_kind(Kind::Filament)[0].clone();
    assert_eq!(library.file_name(&one), folder.join("filaments/one.toml").to_string_lossy());
    assert_eq!(library.load(Kind::Filament, &one.id).unwrap().unwrap().settings.len(), 1);

    // Damaged, of another version, or gone: the folder is read, and packed again.
    let mut damaged = first.clone();
    *damaged.last_mut().unwrap() ^= 1;
    for wrong in [Some(damaged), Some(b"RSL".to_vec()), None] {
        match wrong {
            Some(wrong) => std::fs::write(&pack, wrong).unwrap(),
            None => std::fs::remove_file(&pack).unwrap(),
        }
        assert_eq!(open().entries(), library.entries());
        assert_eq!(std::fs::read(&pack).unwrap(), first);
    }

    // What somebody does to the folder is not what was agreed to, and does not get into the pack.
    let text = std::fs::read_to_string(folder.join("filaments/one.toml")).unwrap();
    std::fs::write(folder.join("filaments/one.toml"), text.replace("200", "300")).unwrap();
    let load = || format!("{:?}", open().load(Kind::Filament, &one.id).unwrap().unwrap().settings);
    assert!(load().contains("200"));
    std::fs::remove_file(&pack).unwrap();
    assert!(load().contains("300"));
    assert!(!pack.exists());
    std::fs::write(folder.join("filaments/one.toml"), text).unwrap();
    open();

    place.web.push("presets", &self::library("acme", "2").filament("two", 210));
    place.update_and_agree("acme");
    assert_eq!(place.open().libraries().libraries.get(&id("acme")).unwrap().entries().len(), 2);
    assert_ne!(std::fs::read(&pack).unwrap(), first);
    place.open().roll_back(&id("acme")).unwrap();
    assert_eq!(place.version("acme").as_deref(), Some("1"));
    assert_eq!(std::fs::read(&pack).unwrap(), first);
    place.open().remove(&id("acme")).unwrap();
    assert!(!pack.exists());
}

/// A folder that has the id of a library that was fetched before.
#[test]
fn a_folder_is_never_read_from_a_pack() {
    let mut place = Place::new();
    place.web.push("presets", &library("acme", "1"));
    place.add_and_agree(&repository("presets"));
    let pack = place.data.path().join("libraries/.packs/acme");
    let old = std::fs::read(&pack).unwrap();
    place.open().remove(&id("acme")).unwrap();

    let folder = tempfile::tempdir().unwrap();
    library("acme", "2").write(folder.path());
    place.add_and_agree(&Source::Folder(folder.path().into()));
    std::fs::write(&pack, old).unwrap();
    assert_eq!(place.version("acme").as_deref(), Some("2"));
    library("acme", "3").write(folder.path());
    assert_eq!(place.version("acme").as_deref(), Some("3"));
}

#[test]
fn changes_by_hand_are_noticed() {
    let mut place = Place::new();
    place.web.push("presets", &library("fetched", "1"));
    place.add_and_agree(&repository("presets"));
    let folder = tempfile::tempdir().unwrap();
    library("work", "1").write(folder.path());
    place.add(&Source::Folder(folder.path().into())).unwrap();
    let state = || place.open().disk_state();
    let changed =
        |before: &DiskState| -> Vec<String> { state().changed(before).map(ToString::to_string).collect() };
    let start = state();
    let agreed = place.open().pending().unwrap()[0].content.hash;
    place.open().agree(&id("work"), agreed).unwrap();
    assert_eq!(changed(&start), ["work"]);

    let before = state();
    assert_eq!(before, state());
    let own = place.data.path().join("presets/filaments/mine.toml");
    std::fs::create_dir_all(own.parent().unwrap()).unwrap();
    std::fs::write(&own, "one").unwrap();
    assert_eq!(changed(&before), ["my"]);
    let before = state();
    std::fs::write(&own, "one more").unwrap();
    library("work", "1").filament("two", 210).write(folder.path());
    assert_eq!(changed(&before), ["my", "work"]);
    let before = state();
    std::fs::rename(&own, own.with_file_name("other.toml")).unwrap();
    std::fs::remove_file(folder.path().join("filaments/two.toml")).unwrap();
    assert_eq!(changed(&before), ["my", "work"]);
    // The same length, later.
    let before = state();
    let file = std::fs::File::options().append(true).open(folder.path().join("library.toml")).unwrap();
    file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5)).unwrap();
    assert_eq!(changed(&before), ["work"]);
    let before = state();
    place.open().remove(&id("work")).unwrap();
    assert_eq!(changed(&before), ["work"]);
}

#[test]
fn ids_of_projects_are_reserved() {
    let mut place = Place::new();
    place.web.push("presets", &library("project-1", "1"));
    let error = place.add(&repository("presets")).expect_err("it is refused");
    assert!(matches!(error, SourceError::Reserved(_)), "{error}");
    let folder = tempfile::tempdir().unwrap();
    library("project-1", "1").write(folder.path());
    assert!(place.add(&Source::Folder(folder.path().into())).is_err());
    let new = create(&folder.path().join("x"), &new_library("project-1"));
    assert!(matches!(new, Err(AuthorError::Reserved(_))));
    assert_eq!(place.open().libraries().libraries.iter().count(), 0);
}
