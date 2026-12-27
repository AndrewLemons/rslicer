//! Libraries: their index, references between them, resolution, and the packed form.

use std::collections::BTreeMap;
use std::path::Path;

use rslicer_config::keys;
use rslicer_presets::pack::{PackError, Quality, pack};
use rslicer_presets::{
    AssetError, ChainError, FileProblem, Kind, Libraries, Library, LoadError, PresetKey, Reference, Section,
};

/// Writes the files of a library, and its manifest if there is none among them.
fn library(id: &str, files: &[(&str, &str)]) -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    let manifest = format!("schema = 1\nid = \"{id}\"\nname = \"Test\"\n");
    for (path, text) in [("library.toml", &*manifest)].iter().chain(files) {
        let path = folder.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    folder
}

fn preset(kind: &str, id: &str, rest: &str) -> String {
    format!("schema = 1\nkind = \"{kind}\"\nid = \"{id}\"\nname = \"{id}\"\n{rest}")
}

fn open(folder: &tempfile::TempDir) -> Library {
    Library::open_folder(folder.path()).unwrap()
}

fn key(text: &str) -> PresetKey {
    text.parse::<Reference>().unwrap().within(&"a".parse().unwrap())
}

/// Two libraries, of which `b` extends `a`.
fn two() -> (Libraries, [tempfile::TempDir; 2]) {
    let base = "[printer]\nmaker = \"Acme\"\nnozzles = [0.4, 0.6]\ndefault_nozzle = 0.6\ntags = [\"ams\"]\ncodes = { x = \"1\", y = \"2\" }\n";
    let pla = "abstract = true\n[settings.material]\ntype = \"PLA\"\nvendor = \"Acme\"\n[settings.flow]\nratio = 0.9\n";
    let a = library(
        "a",
        &[
            ("printers/one.toml", &preset("printer", "one", &format!("formerly = \"uno\"\n{base}"))),
            ("filaments/pla.toml", &preset("filament", "pla", pla)),
            ("processes/fine.toml", &preset("process", "fine", "[settings.layer]\nheight = 0.12\n")),
        ],
    );
    let own = "extends = \"a:uno\"\n[printer]\ncodes = { y = \"3\" }\n[installed]\nnozzle = [0.4, 0.8]\n\
               [settings.extruder]\ntype = [\"direct_drive\", \"bowden\"]\n";
    let silk = "extends = \"a:pla\"\n[for]\nprinter = \"a:uno\"\n[settings.material]\nvendor = \"Bee\"\n\
                [[when]]\nprinter = \"garage\"\n[when.settings.flow]\nratio = 0.95\n";
    let b = library(
        "b",
        &[
            ("printers/garage.toml", &preset("printer", "garage", own)),
            ("filaments/silk.toml", &preset("filament", "silk", silk)),
        ],
    );
    let mut libraries = Libraries::new();
    libraries.insert(open(&a));
    libraries.insert(open(&b));
    (libraries, [a, b])
}

#[test]
fn libraries_extend_each_other() {
    let (libraries, _folders) = two();
    let garage = libraries.find(Kind::Printer, &key("b:garage")).unwrap();
    let Section::Printer(section) = libraries.summary(garage).unwrap().section else { panic!() };
    assert_eq!(section.nozzles, [0.4, 0.6]);
    assert_eq!(section.tags.as_deref(), Some(&["ams".to_owned()][..]));
    let codes = BTreeMap::from([("x".into(), "1".into()), ("y".into(), "3".into())]);
    assert_eq!(section.codes, codes);

    // Each tool has its own nozzle and extruder, and former ids still count.
    let first = libraries.facts(&key("b:garage"), Some(1)).unwrap();
    let second = libraries.facts(&key("b:garage"), Some(2)).unwrap();
    assert_eq!((first.nozzle, first.extruder.as_deref()), (Some(0.4), Some("direct_drive")));
    assert_eq!((second.nozzle, second.extruder.as_deref()), (Some(0.8), Some("bowden")));
    assert_eq!(first.printer, [key("b:garage"), key("a:one"), key("a:uno")]);
    assert_eq!(libraries.facts(&key("one"), None).unwrap().nozzle, Some(0.6));

    let silk = libraries.find(Kind::Filament, &key("b:silk")).unwrap();
    let shown = libraries.summary(silk).unwrap().shown;
    assert_eq!((shown.brand.as_deref(), shown.material.as_deref()), (Some("Bee"), Some("PLA")));
    assert!(libraries.is_offered(silk, &first));
    let ratio = |facts| {
        let chain = libraries.chain(Kind::Filament, &key("b:silk")).unwrap();
        chain.resolve(facts).text(keys::FLOW_RATIO).unwrap()
    };
    assert_eq!(ratio(&first), "0.95");
    assert_eq!(ratio(&libraries.facts(&key("one"), None).unwrap()), "0.9");
}

#[test]
fn lists_and_searches() {
    let (libraries, _folders) = two();
    let ids = |found: Vec<rslicer_presets::Found>| -> Vec<String> {
        found.iter().map(|found| found.key().to_string()).collect()
    };
    assert_eq!(ids(libraries.all(Kind::Filament).collect()), ["a:pla", "b:silk"]);
    // Bases are not for people, but what they say is found.
    assert_eq!(ids(libraries.search(Kind::Filament, "pla BEE", None).collect()), ["b:silk"]);
    assert!(libraries.search(Kind::Filament, "petg", None).next().is_none());
    assert_eq!(libraries.search(Kind::Process, "", None).count(), 1);
    // Printers are found by their maker, which they inherit.
    assert_eq!(ids(libraries.search(Kind::Printer, "acme", None).collect()), ["a:one", "b:garage"]);
    let fine = libraries.find(Kind::Process, &key("fine")).unwrap();
    assert_eq!(fine.entry().shown.layer_height, Some(0.12));
}

#[test]
fn a_library_replaces_the_one_with_its_id() {
    let (mut libraries, folders) = two();
    assert!(libraries.insert(open(&folders[0])).is_some());
    assert_eq!(libraries.iter().len(), 2);
    let a = "a".parse().unwrap();
    assert!(libraries.remove(&a).is_some() && libraries.get(&a).is_none());
    let error = libraries.chain(Kind::Filament, &key("b:silk")).unwrap_err().to_string();
    assert_eq!(error, "the library `a` is missing, which `b:silk` extends");
}

#[test]
fn broken_chains_say_what_is_wrong() {
    let of = |rest: &str| preset("process", "x", rest);
    let folder = library(
        "a",
        &[
            ("processes/a.toml", &preset("process", "a", "extends = \"b\"\n")),
            ("processes/b.toml", &preset("process", "b", "extends = \"c\"\n")),
            ("processes/c.toml", &preset("process", "c", "extends = \"b\"\n")),
            ("processes/x.toml", &of("extends = \"nothing\"\n")),
            ("processes/y.toml", &preset("process", "y", "extends = \"z\"\n")),
            ("printers/z.toml", &preset("printer", "z", "")),
        ],
    );
    let mut libraries = Libraries::new();
    libraries.insert(open(&folder));
    let error = |id: &str| libraries.chain(Kind::Process, &key(id)).unwrap_err();
    assert!(matches!(error("a"), ChainError::Cycle(_)));
    assert_eq!(
        error("a").to_string(),
        "these presets extend each other in a circle: a:a -> a:b -> a:c -> a:b"
    );
    assert_eq!(error("x").to_string(), "there is no process `a:nothing`, which `a:x` extends");
    assert_eq!(error("y").to_string(), "`a:z` is a printer, not a process, which `a:y` extends");
    assert_eq!(error("q").to_string(), "there is no process `a:q`");
}

#[test]
fn bad_files_do_not_spoil_a_library() {
    let folder = library(
        "a",
        &[
            ("processes/good.toml", &preset("process", "good", "")),
            ("processes/copy.toml", &preset("process", "good", "")),
            ("processes/bad.toml", "schema = "),
            ("processes/notes.txt", "not a preset"),
            ("processes/.hidden.toml", "not a preset"),
        ],
    );
    let library = open(&folder);
    assert_eq!(library.entries().len(), 1);
    assert_eq!(library.entries()[0].path(), "processes/good.toml");
    let [FileProblem::Unreadable(bad), FileProblem::Duplicate { file, .. }] = library.problems() else {
        panic!("{:?}", library.problems())
    };
    assert!(bad.to_string().contains("bad.toml:1: this is not valid TOML"), "{bad}");
    assert!(file.ends_with("copy.toml"));
    assert!(pack(folder.path(), Quality::Small).is_err());
    let empty = tempfile::tempdir().unwrap();
    let error = Library::open_folder(empty.path()).unwrap_err().to_string();
    assert!(error.ends_with("`library.toml` is missing; it must be at the top of the library"), "{error}");
}

#[test]
fn a_file_that_became_another_is_noticed() {
    let folder = library("a", &[("processes/x.toml", &preset("process", "x", ""))]);
    let library = open(&folder);
    std::fs::write(folder.path().join("processes/x.toml"), preset("process", "y", "")).unwrap();
    let error = library.load(Kind::Process, &"x".parse().unwrap()).unwrap().unwrap_err();
    assert!(matches!(*error, LoadError::Changed { .. }));
}

fn official() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/library"))
}

#[test]
fn a_pack_is_the_same_as_its_folder() {
    let noise: Vec<u8> = (0..5000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
    let folder = tempfile::tempdir().unwrap();
    copy(official(), folder.path());
    std::fs::create_dir_all(folder.path().join("assets/x")).unwrap();
    std::fs::write(folder.path().join("assets/x/a.svg"), "<svg/>".repeat(1000)).unwrap();
    std::fs::write(folder.path().join("assets/b.png"), &noise).unwrap();

    let packed = pack(folder.path(), Quality::Small).unwrap();
    assert_eq!(pack(folder.path(), Quality::Small).unwrap(), packed, "the same folder gives the same bytes");
    assert!(packed.assets.len() < 6000, "{}", packed.assets.len());
    let one = open(&folder);
    let two = Library::from_pack(packed.presets.clone()).unwrap();
    assert!(matches!(two.asset("assets/b.png"), Err(AssetError::Missing(_))), "they were not asked for");
    let two = two.with_assets(packed.assets).unwrap();

    assert_eq!(one.manifest(), two.manifest());
    assert_eq!(one.entries(), two.entries());
    for entry in one.entries() {
        let (kind, id) = (entry.kind(), &entry.id);
        assert_eq!(one.text(kind, id).unwrap().unwrap(), two.text(kind, id).unwrap().unwrap());
        assert_eq!(one.load(kind, id).unwrap().unwrap(), two.load(kind, id).unwrap().unwrap());
    }
    assert_eq!(two.file_name(&two.entries()[0]), "rslicer:printers/bambu/base.toml");
    for library in [&one, &two] {
        assert_eq!(library.asset("assets/b.png").unwrap(), noise);
        assert_eq!(library.asset("assets/x/a.svg").unwrap().len(), 6000);
        assert!(matches!(library.asset("assets/none"), Err(AssetError::Missing(_))));
        for bad in ["library.toml", "assets/../library.toml", "/etc/hosts", "assets/", "assets//b.png"] {
            assert!(matches!(library.asset(bad), Err(AssetError::BadPath(_))), "{bad}");
        }
    }
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

#[test]
fn damaged_packs_are_refused() {
    let packed = pack(official(), Quality::Small).unwrap().presets;
    assert_eq!(Library::from_pack(&b"RSLPRE"[..]).unwrap_err(), PackError::Foreign);
    let mut foreign = packed.clone();
    foreign[7] = 1;
    assert_eq!(Library::from_pack(foreign).unwrap_err(), PackError::Foreign);
    for len in [8, 15, 100, packed.len() - 1] {
        assert_eq!(Library::from_pack(packed[..len].to_vec()).unwrap_err(), PackError::Corrupt, "{len}");
    }
    // Whatever is wrong with the bytes, there is an answer and not a panic.
    for index in (8..packed.len()).step_by(7) {
        let mut damaged = packed.clone();
        damaged[index] ^= 0x55;
        if let Ok(library) = Library::from_pack(damaged) {
            for entry in library.entries() {
                _ = library.load(entry.kind(), &entry.id);
            }
        }
    }
}

#[test]
fn offers_are_inherited_and_have_stand_ins() {
    let folder = library(
        "a",
        &[
            ("printers/one.toml", &preset("printer", "one", "")),
            ("printers/two.toml", &preset("printer", "two", "")),
            ("processes/fine.toml", &preset("process", "fine", "formerly = \"thin\"\n")),
            ("filaments/all.toml", &preset("filament", "all", "")),
            (
                "filaments/base.toml",
                &preset("filament", "base", "abstract = true\n[for]\nprinter = \"one\"\n"),
            ),
            (
                "filaments/child.toml",
                &preset("filament", "child", "extends = \"base\"\nreplaces = \"all\"\n"),
            ),
            ("filaments/free.toml", &preset("filament", "free", "extends = \"base\"\n[for]\n")),
            (
                "filaments/several.toml",
                &preset(
                    "filament",
                    "several",
                    "[[for]]\nprinter = \"two\"\n[[for]]\nprinter = \"one\"\nprocess = \"thin\"\n",
                ),
            ),
        ],
    );
    let mut libraries = Libraries::new();
    libraries.insert(open(&folder));
    let ids = |found: Vec<rslicer_presets::Found>| -> Vec<String> {
        found.iter().map(|found| found.entry().id.to_string()).collect()
    };
    let one = libraries.facts(&key("one"), None).unwrap();
    let two = libraries.facts(&key("two"), None).unwrap();
    assert_eq!(ids(libraries.offered(Kind::Filament, &one).collect()), ["child", "free"]);
    assert_eq!(ids(libraries.offered(Kind::Filament, &two).collect()), ["all", "free", "several"]);
    let thin = libraries.with_process(one.clone(), &key("fine")).unwrap();
    assert_eq!(ids(libraries.offered(Kind::Filament, &thin).collect()), ["child", "free", "several"]);
    assert_eq!(ids(libraries.search(Kind::Filament, "all", Some(&two)).collect()), ["all"]);
    assert!(libraries.search(Kind::Filament, "all", Some(&one)).next().is_none());
    // It can still be chosen by who asks for it.
    let all = libraries.find(Kind::Filament, &key("all")).unwrap();
    assert!(libraries.is_offered(all, &one));
    let child = libraries.find(Kind::Filament, &key("child")).unwrap();
    assert_eq!(libraries.summary(child).unwrap().replaces, Some(key("all")));
}

#[test]
fn defaults_from_another_library_keep_their_meaning() {
    let a = library(
        "a",
        &[(
            "printers/one.toml",
            &preset("printer", "one", "[printer]\ndefault = { process = \"fine\", filaments = [\"pla\"] }\n"),
        )],
    );
    let own = "extends = \"a:one\"\n[printer]\nstarter_filaments = [\"silk\"]\n";
    let b = library("b", &[("printers/mine.toml", &preset("printer", "mine", own))]);
    let mut libraries = Libraries::new();
    libraries.insert(open(&a));
    libraries.insert(open(&b));
    let mine = libraries.find(Kind::Printer, &key("b:mine")).unwrap();
    let section = libraries.printer(mine, &libraries.facts(&key("b:mine"), None).unwrap()).unwrap();
    assert_eq!(section.default.process.unwrap().to_string(), "a:fine");
    assert_eq!(section.default.filaments.unwrap()[0].to_string(), "a:pla");
    assert_eq!(section.starter_filaments.unwrap()[0].to_string(), "b:silk");
}

#[test]
fn a_library_can_be_in_memory() {
    let broken = "schema = 1\nkind = ";
    let folder = library(
        "a",
        &[
            ("filaments/x/pla.toml", &preset("filament", "x/pla", "[settings.flow]\nratio = 0.9\n")),
            ("filaments/wrong.toml", &preset("filament", "x/pla", "[settings.flow]\nratio = 0.8\n")),
            ("filaments/broken.toml", broken),
            ("filaments/notes.txt", "x"),
            ("other/no.toml", &preset("filament", "no", "")),
            ("printers/one.toml", &preset("printer", "one", "[printer]\nimage = \"assets/one.png\"\n")),
            ("assets/one.png", "a picture"),
        ],
    );
    let paths = [
        "library.toml",
        "filaments/x/pla.toml",
        "filaments/wrong.toml",
        "filaments/broken.toml",
        "filaments/notes.txt",
        "other/no.toml",
        "printers/one.toml",
        "assets/one.png",
    ];
    let mut files: Vec<_> =
        paths.iter().map(|path| (*path, std::fs::read(folder.path().join(path)).unwrap())).collect();
    let memory = Library::from_files(files.clone()).unwrap();
    let folder = open(&folder);
    assert_eq!(memory.manifest(), folder.manifest());
    assert_eq!(memory.entries(), folder.entries());
    assert_eq!((memory.entries().len(), memory.problems().len(), folder.problems().len()), (2, 2, 2));
    assert_eq!(memory.folder(), None);
    let id = "x/pla".parse().unwrap();
    let text = |library: &Library| library.text(Kind::Filament, &id).unwrap().unwrap().into_owned();
    assert_eq!(text(&memory), text(&folder));
    assert_eq!(memory.load(Kind::Filament, &id).unwrap().unwrap().settings.len(), 1);
    assert_eq!(&*memory.asset("assets/one.png").unwrap(), b"a picture");
    assert!(matches!(memory.asset("assets/two.png"), Err(AssetError::Missing(_))));

    files.push(("filaments/bytes.toml", vec![0xff, 0xfe]));
    assert_eq!(Library::from_files(files.clone()).unwrap().problems().len(), 3);
    files[0].1 = vec![0xff];
    assert!(Library::from_files(files.clone()).is_err());
    assert!(Library::from_files(files.split_off(1)).is_err(), "it has no manifest");
}
