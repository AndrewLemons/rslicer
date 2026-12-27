use crate::common;

use std::sync::Arc;

use common::*;
use rslicer_emboss::*;
use rslicer_geometry::Rect;
use rslicer_geometry::glam::DAffine3;
use rslicer_model::PartKind;

const PLAIN: Shaping = Shaping::Plain;

fn style(shaping: Shaping) -> TextStyle {
    TextStyle { shaping, horizontal: Horizontal::Left, vertical: Vertical::Bottom, ..TextStyle::default() }
}

fn bounds(text: &str, style: &TextStyle) -> Rect {
    lay_out(&font(), text, style, TEXT_TOLERANCE).unwrap().drawing.bounds()
}

fn width(text: &str, style: &TextStyle) -> f64 {
    bounds(text, style).size().to_mm().x
}

#[test]
fn kerning_and_ligatures_are_choices() {
    let full = |kerning, ligatures| style(Shaping::Full { kerning, ligatures });
    // Without its rules a font sets the letters side by side, as in the plain way.
    assert!((width("AVAVA", &full(false, false)) - width("AVAVA", &style(PLAIN))).abs() < 1e-3);
    assert!(width("AVAVA", &full(true, false)) < width("AVAVA", &style(PLAIN)) - 0.5);
    // Letter by letter, spaces make no piece.
    let drawing = lay_out(&font(), "a b\n c", &TextStyle::default(), TEXT_TOLERANCE).unwrap().drawing;
    assert_eq!(drawing.pieces.iter().map(|p| p.line).collect::<Vec<_>>(), [0, 0, 1]);
    assert_eq!(drawing.lines.len(), 2);
}

#[test]
fn gaps_and_weight_change_the_size() {
    for shaping in [PLAIN, Shaping::Full { kerning: true, ligatures: true }] {
        let base = style(shaping);
        let per_unit = base.size / font().metrics().units_per_em;
        let spaced = TextStyle { char_gap: 100, ..base.clone() };
        assert!((width("nnnn", &spaced) - width("nnnn", &base) - 300.0 * per_unit).abs() < 1e-3);
        let height = |s: &TextStyle| bounds("n\nn", s).size().to_mm().y;
        let apart = TextStyle { line_gap: 200, ..base.clone() };
        assert!((height(&apart) - height(&base) - 200.0 * per_unit).abs() < 1e-3);
        let bold = TextStyle { boldness: 100.0, ..base.clone() };
        let wider = width("l", &bold) - width("l", &base);
        assert!((wider - 0.2 * per_unit / base.size * 1000.0).abs() < 1e-3, "{wider}");
        assert!(width("l", &TextStyle { skew: 0.5, ..base.clone() }) > width("l", &base) + 1.0);
    }
}

#[test]
fn reports_what_the_font_lacks() {
    for shaping in [PLAIN, Shaping::default()] {
        let text = lay_out(&font(), "a漢b漢\u{200b}\r\n字", &style(shaping), TEXT_TOLERANCE).unwrap();
        assert_eq!(text.missing, ['漢', '字']);
        assert_eq!(text.drawing.pieces.len(), 2);
    }
}

#[test]
fn odd_input_does_no_harm() {
    for text in ["", "\n\n", "\t", "\u{0}\u{7f}", "🙂", "a\u{301}\u{301}", "\u{202e}abc", "ا\u{200d}ب"] {
        for shaping in [PLAIN, Shaping::default()] {
            lay_out(&font(), text, &style(shaping), TEXT_TOLERANCE).unwrap();
            for size in [0.0, -1.0, f64::NAN, f64::INFINITY, 1e-3, 1e4] {
                lay_out(&font(), text, &TextStyle { size, ..style(shaping) }, TEXT_TOLERANCE).unwrap();
            }
        }
    }
    assert!(matches!(Font::new(Arc::new(b"no font".to_vec()), 0, &[]), Err(EmbossError::BadFont)));
    assert!(Font::open("/nowhere/font.ttf".as_ref(), 0, &[]).is_err());
}

#[test]
fn finds_fonts_again() {
    let mut fonts = Fonts::empty();
    assert!(fonts.families().is_empty() && fonts.default_face().is_none());
    let faces = fonts.add_file(&font_path()).unwrap();
    assert!(!faces.is_empty());
    let family = fonts.families();
    assert_eq!(family, ["Atkinson Hyperlegible Next"]);
    let face = &fonts.faces(&family[0])[0];
    assert_eq!((face.style.as_str(), face.weight, face.italic), ("Regular", 400.0, false));
    let reference = face.reference();
    // Other programs only find the file.
    assert_eq!(reference.kind, DescriptorKind::FileName);
    let found = fonts.find(&reference).unwrap();
    assert!(found.exact && found.font.family() == Some(family[0].clone()));

    // Moved to another computer the family still helps.
    let moved = FontRef { descriptor: "/gone.ttf".into(), ..reference };
    assert!(fonts.find(&moved).unwrap().exact);
    let bold = FontRef { weight: Some("bold".into()), style: None, ..moved };
    assert!(!fonts.find(&bold).unwrap().exact);
    let other = FontRef { family: Some("Nowhere Sans".into()), ..bold };
    assert!(fonts.find(&other).is_none());

    let data = std::fs::read(font_path()).unwrap();
    assert!(!Fonts::empty().add_data(Arc::new(data)).unwrap().is_empty());
    assert!(Fonts::empty().add_data(Arc::new(vec![1, 2, 3])).is_err());
}

#[test]
fn projects_open_only_known_fonts() {
    let mut fonts = Fonts::empty();
    let wanted = FontRef {
        kind: DescriptorKind::FileName,
        descriptor: font_path().display().to_string(),
        ..FontRef::default()
    };
    assert!(fonts.find(&wanted).is_none(), "a font, but nobody added it");
    fonts.add_file(&font_path()).unwrap();
    assert!(fonts.find(&wanted).unwrap().exact);
    assert!(fonts.find(&FontRef { collection: 7, ..wanted }).is_none());
    #[cfg(unix)]
    assert!(matches!(fonts.add_file("/dev/zero".as_ref()), Err(EmbossError::FontFile { .. })));
}

#[test]
#[ignore = "needs system fonts"]
fn finds_every_system_font_again() {
    let mut fonts = Fonts::system();
    let families = fonts.families();
    let (mut count, mut lost) = (0, Vec::new());
    for family in &families {
        for face in fonts.faces(family) {
            count += 1;
            let font = fonts.open(&face).unwrap();
            let found = fonts.find(&face.reference());
            let same = found.as_ref().is_some_and(|f| {
                f.exact
                    && f.font.postscript_name() == font.postscript_name()
                    && f.font.variations() == font.variations()
            });
            if !same {
                lost.push(format!("{family} {}: {:?} {:?}", face.style, face.reference(), found));
            }
        }
    }
    println!("{count} faces in {} families; lost {}: {lost:#?}", families.len(), lost.len());
    assert!(count > 0 && lost.len() * 100 <= count);
    assert!(fonts.default_face().is_some());
}

#[test]
fn projects_keep_everything() {
    let mut source = TextSource {
        text: "Two\nlines".into(),
        preset: "Mine".into(),
        font: FontRef {
            descriptor: "1;12;70;90;400;0;0;Skia;0".into(),
            kind: DescriptorKind::MacOs,
            collection: 3,
            family: Some("Skia".into()),
            weight: Some("bold".into()),
            slope: Some("normal".into()),
            variations: vec![
                Variation { axis: "wght".into(), value: 1.25 },
                Variation { axis: "wdth".into(), value: 0.7 },
            ],
            ..FontRef::default()
        },
        style: TextStyle {
            size: 4.5,
            char_gap: -3,
            line_gap: 9,
            boldness: 12.5,
            skew: 0.1,
            horizontal: Horizontal::Right,
            vertical: Vertical::Top,
            shaping: Shaping::Full { kerning: true, ligatures: false },
        },
    };
    assert_eq!(source.part_name(), "Two lines");
    let how = Emboss { depth: 2.5, per_glyph: true, on_surface: true, relief: Relief::Sunk, distance: 0.0 };
    let stored = source.to_model(&how);
    assert_eq!(stored.shaping.as_deref(), Some("full kern"));
    assert_eq!(stored.variations.as_deref(), Some("wght=1.25,wdth=0.7"));
    assert_eq!(TextSource::from_model(&stored), source);
    let shape = how.to_model(None, Some((&source.style, &font())));
    assert!((shape.scale - 4.5e-6).abs() < 1e-9);
    let emboss = rslicer_model::Emboss { shape, text: Some(stored.clone()) };
    assert_eq!(Emboss::from_model(&emboss, PartKind::Negative), how);

    // Texts of the reference look as they do there.
    let theirs =
        TextSource::from_model(&rslicer_model::TextStyle { shaping: None, variations: None, ..stored });
    assert_eq!(theirs.style.shaping, Shaping::Plain);
    assert!(theirs.font.variations.is_empty());
    source.style.shaping = Shaping::Plain;
    source.font.variations.clear();
    let stored = source.to_model(&how);
    assert_eq!((stored.shaping, stored.variations), (None, None));

    let preset =
        Preset { name: "Mine".into(), font: source.font, style: source.style, emboss: how, angle: 0.5 };
    let text = serde_json::to_string(&preset).unwrap();
    assert_eq!(serde_json::from_str::<Preset>(&text).unwrap(), preset);
    assert_eq!(serde_json::from_str::<Preset>("{}").unwrap(), Preset::default());
}

#[test]
fn corrections_of_project_files_are_undone() {
    let part = DAffine3::from_translation(rslicer_geometry::glam::DVec3::new(5.0, 0.0, 1.0));
    let center = DAffine3::from_translation(rslicer_geometry::glam::DVec3::new(1.0, 2.0, 3.0));
    let shape = rslicer_model::EmbossShape { correction: Some(center), ..Default::default() };
    assert!((placement(&(part * center), &shape)).abs_diff_eq(part, 1e-12));
    assert_eq!(placement(&part, &Default::default()), part);
}

#[test]
fn endless_texts_are_refused() {
    let set = |text: &str| lay_out(&font(), text, &TextStyle::default(), TEXT_TOLERANCE);
    assert!(set(&"漢 ".repeat(5000)).is_ok());
    for text in ["A\n".repeat(1_000_000), "漢".repeat(10_001)] {
        assert!(matches!(set(&text), Err(rslicer_emboss::EmbossError::TextTooLong)));
    }
}
