//! What programs carry is what the repository has.

use std::path::Path;

use rslicer_config::Value;
use rslicer_config::template::{Template, to_orca_names, to_our_names};
use rslicer_library::{official, official_with_assets};
use rslicer_presets::check::check_library;
use rslicer_presets::{Kind, Libraries, Library, LibraryId};

#[test]
fn it_is_the_library_of_the_repository() {
    let folder = Library::open_folder(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library")).unwrap();
    let embedded = official();
    assert_eq!(embedded.id().as_str(), LibraryId::OFFICIAL);
    assert_eq!(embedded.manifest(), folder.manifest());
    assert_eq!(embedded.entries(), folder.entries());
    for kind in Kind::ALL {
        let entry = embedded.of_kind(kind).first().expect("it has presets of every kind");
        let text = |library: &Library| library.text(kind, &entry.id).unwrap().unwrap().into_owned();
        assert_eq!(text(&embedded), text(&folder));
    }
}

#[test]
fn it_is_read_once() {
    assert!(std::sync::Arc::ptr_eq(&official(), &official()));
    assert_eq!(official_with_assets().entries(), official().entries());
}

#[test]
fn nothing_is_wrong_with_it() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library");
    let findings = check_library(&folder, &Libraries::new()).unwrap();
    let text: Vec<_> = findings.iter().take(20).map(ToString::to_string).collect();
    assert!(findings.is_empty(), "{} findings\n{}", findings.len(), text.join("\n"));
}

/// Its templates call settings what the rest of the files call them, and Orca can have them back.
#[test]
fn templates_have_our_names() {
    let library = official();
    let mut renamed = 0;
    for entry in library.entries() {
        let preset = library.load(entry.kind(), &entry.id).unwrap().unwrap();
        let stated = preset.settings.iter().chain(preset.when.iter().flat_map(|when| &when.settings));
        for setting in stated.filter(|setting| setting.id.def().is_template) {
            let texts = match &setting.value {
                Value::Str(text) => std::slice::from_ref(text),
                Value::Strs(texts) => texts.as_slice(),
                value => panic!("{value:?} as a template"),
            };
            for text in texts {
                // Some are damaged in Orca already.
                if Template::parse(text).is_err() {
                    continue;
                }
                let orca = to_orca_names(text);
                renamed += usize::from(orca != **text);
                assert_eq!(to_our_names(text), **text, "{}", entry.id);
                assert_eq!(to_our_names(&orca), **text, "{}", entry.id);
            }
        }
    }
    assert!(renamed > 500, "{renamed}");
}
