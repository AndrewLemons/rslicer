//! Libraries of others and presets of other programs, from the folder to what the user is offered.

use std::fs;
use std::io::{Cursor, Write};

use rslicer_presets::Installed;
use rslicer_presets::sources::{Fetch, FetchError, NewLibrary};
use tempfile::TempDir;
use url::Url;

use super::tests::{settle, shelf_in, with_shelf, workspace};
use super::*;
use crate::state::project::tests::{X1C, key};

const ONE: &str = "work:petg";

/// Writes the library "work" with one filament.
fn write(folder: &Path, version: &str, more: &str) {
    fs::create_dir_all(folder.join("filaments")).unwrap();
    let manifest = format!("schema = 1\nid = \"work\"\nname = \"Workshop\"\nversion = \"{version}\"\n");
    fs::write(folder.join("library.toml"), manifest).unwrap();
    let preset = "schema = 1\nkind = \"filament\"\nid = \"petg\"\nname = \"Workshop PETG\"\n\
                  extends = \"rslicer:bambu/petg-basic\"\n";
    fs::write(folder.join("filaments/petg.toml"), format!("{preset}\n{more}")).unwrap();
}

fn arrange(w: &mut Workspace, task: Task) {
    w.arrange_libraries(task);
    settle(w);
}

fn is_there(w: &Workspace) -> bool {
    w.presets().libraries.find(Kind::Filament, &key(ONE)).is_some()
}

/// Agrees to the only thing that waits.
fn agree(w: &mut Workspace) {
    let [review] = &w.shelf.reviews[..] else { panic!("{:?}", w.shelf.reviews) };
    let task = Task::Agree(review.pending.id.clone(), review.pending.content.hash);
    arrange(w, task);
}

fn said(w: &mut Workspace) -> Vec<(NoteKind, String)> {
    std::mem::take(&mut w.notes).into_iter().map(|note| (note.kind, note.text)).collect()
}

/// A repository of which the newest state can change.
#[derive(Default)]
struct Repository(std::sync::Mutex<Vec<u8>>);

const REPOSITORY: &str = "https://github.com/acme/work";

impl Repository {
    fn push(&self, version: &str, more: &str) {
        let folder = TempDir::new().unwrap();
        write(folder.path(), version, more);
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for name in ["library.toml", "filaments/petg.toml"] {
            zip.start_file(format!("work-HEAD/{name}"), zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(&fs::read(folder.path().join(name)).unwrap()).unwrap();
        }
        *self.0.lock().unwrap() = zip.finish().unwrap().into_inner();
    }
}

impl Fetch for Repository {
    fn get(&self, address: &Url, _: u64) -> Result<Vec<u8>, FetchError> {
        match address.path() {
            "/acme/work/archive/HEAD.zip" => Ok(self.0.lock().unwrap().clone()),
            _ => Err(FetchError::NotFound(address.clone())),
        }
    }
}

#[test]
fn a_library_is_used_after_a_look_at_it_and_can_go_back() {
    let data = TempDir::new().unwrap();
    let web = Arc::new(Repository::default());
    web.push("1", "[settings]\nflow.ratio = 0.9\n");
    let shelf = Shelf::open(data.path(), rslicer_library::official(), web.clone());
    let mut w = with_shelf(shelf, Prefs { printer: X1C.into(), ..Prefs::default() });
    let id: LibraryId = "work".parse().unwrap();
    let flow = |w: &Workspace| w.number(Scope::Filament, 0, keys::FLOW_RATIO);
    arrange(&mut w, Task::Add(REPOSITORY.into()));
    assert!(!is_there(&w), "nobody agreed yet");
    assert_eq!(w.shelf.reviews[0].new, ["Workshop PETG"], "{:?}", w.notes);
    agree(&mut w);
    assert!(is_there(&w) && w.shelf.reviews.is_empty(), "{:?}", w.notes);
    w.choose_filament(0, &key(ONE));
    assert_eq!(flow(&w), 0.9);

    // What is new waits as well, and what is in use stays until then.
    web.push("2", "[settings]\nflow.ratio = 0.8\n");
    arrange(&mut w, Task::Update(id.clone()));
    assert_eq!(w.shelf.reviews[0].changed, ["Workshop PETG"]);
    assert_eq!(flow(&w), 0.9);
    agree(&mut w);
    assert_eq!(flow(&w), 0.8);
    arrange(&mut w, Task::RollBack(id.clone()));
    assert_eq!(flow(&w), 0.9);

    arrange(&mut w, Task::Remove(id));
    assert!(!is_there(&w) && w.presets().failure.is_some());
}

#[test]
fn a_refused_library_leaves_nothing() {
    let folder = TempDir::new().unwrap();
    write(folder.path(), "1", "");
    let mut w = workspace();
    arrange(&mut w, Task::Add(folder.path().display().to_string()));
    arrange(&mut w, Task::Refuse("work".parse().unwrap()));
    assert!(w.shelf.reviews.is_empty() && !is_there(&w));
}

struct Unplugged;

impl Fetch for Unplugged {
    fn get(&self, address: &Url, _: u64) -> Result<Vec<u8>, FetchError> {
        Err(FetchError::NotFound(address.clone()))
    }
}

#[test]
fn without_a_network_only_who_asked_hears_of_it() {
    let data = TempDir::new().unwrap();
    let text = "[work]\nsource = \"https://example.org/presets\"\nupdates = true\n";
    fs::write(data.path().join("libraries.toml"), text).unwrap();
    let shelf = Shelf::open(data.path(), rslicer_library::official(), Arc::new(Unplugged));
    let mut w = with_shelf(shelf, Prefs { printer: X1C.into(), ..Prefs::default() });
    said(&mut w);
    w.look_for_updates();
    settle(&mut w);
    assert_eq!(said(&mut w), [], "{:?}", w.shelf.problems);
    arrange(&mut w, Task::Add("https://example.org/other".into()));
    assert!(matches!(&said(&mut w)[..], [(NoteKind::Error, _)]));
}

#[test]
fn a_library_is_made_and_packed() {
    let place = TempDir::new().unwrap();
    let (folder, out) = (place.path().join("mine"), place.path().join("out"));
    let id: LibraryId = "shed".parse().unwrap();
    let mut w = workspace();
    let new = NewLibrary { id: id.clone(), name: "The shed".into(), authors: vec!["Somebody".into()] };
    arrange(&mut w, Task::Create(folder.clone(), new));
    assert!(w.shelf.list.iter().any(|one| one.id == id && one.is_enabled), "{:?}", w.notes);
    assert!(w.shelf.reviews.is_empty(), "it is the user's own");
    fs::create_dir_all(folder.join("filaments")).unwrap();
    let preset =
        "schema = 1\nkind = \"filament\"\nid = \"x\"\nname = \"X\"\nextends = \"rslicer:bambu/petg-basic\"\n";
    fs::write(folder.join("filaments/x.toml"), preset).unwrap();
    said(&mut w);
    fs::create_dir_all(&out).unwrap();
    arrange(&mut w, Task::Publish { folder, out: out.clone(), id: None });
    assert!(matches!(&said(&mut w)[..], [(NoteKind::Success, _)]));
    assert!(out.join("index.toml").is_file());
}

#[test]
fn presets_of_an_earlier_version_are_offered_once() {
    let data = TempDir::new().unwrap();
    let old = data.path().join("presets/filament");
    fs::create_dir_all(&old).unwrap();
    let preset = r#"{"name": "Dried PLA", "from": "User", "version": "2.5.4.0",
        "inherits": "Bambu PLA Basic @BBL X1C", "filament_settings_id": ["Dried PLA"], "filament_flow_ratio": ["0.91"]}"#;
    fs::write(old.join("Dried PLA.json"), preset).unwrap();
    let mut w = with_shelf(shelf_in(data.path()), Prefs { printer: X1C.into(), ..Prefs::default() });
    said(&mut w);
    w.offer_old_presets();
    let [note] = &w.notes[..] else { panic!("{:?}", w.notes) };
    let (moment, action) = (note.moment, note.action.clone().unwrap());
    w.act(moment, action);
    assert!(!w.has_own_preset(Kind::Filament, "Dried PLA"), "a worker reads them");
    settle(&mut w);
    assert!(w.has_own_preset(Kind::Filament, "Dried PLA"), "{:?}", w.notes);
    assert!(old.join("Dried PLA.json").is_file(), "the old files stay");
    said(&mut w);
    w.offer_old_presets();
    assert_eq!(said(&mut w), []);
}

#[test]
fn an_installation_brings_a_first_printer() {
    let data = TempDir::new().unwrap();
    let mut w = with_shelf(shelf_in(data.path()), Prefs::default());
    assert!(w.needs_printer() && w.stage().sheet() == Some(Sheet::FirstRun));
    let model = key(X1C);
    w.shelf.change(|own, all| own.add_printer(all, &model, Some("Cellar"), &Installed::default())).unwrap();
    // As it is told after one was found there.
    let folder = TempDir::new().unwrap();
    fs::create_dir_all(folder.path().join("user/default/filament")).unwrap();
    w.import_installation(folder.path());
    settle(&mut w);
    assert!(!w.needs_printer(), "{:?}", w.notes);
    assert_eq!(w.stage().sheet(), None, "the first run is over");
}
