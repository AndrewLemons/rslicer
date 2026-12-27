//! Makes `rslicer.app` for macOS. See docs/RELEASING.md.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{env, fs};

use anyhow::{Context, bail, ensure};
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{Options, Resolvers, Tree};
use serde_json::Value;

use crate::{notice, root};

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The oldest macOS that Rust builds for on Apple silicon.
const OLDEST_SYSTEM: &str = "11.0";

/// What the app opens: names for people, and the extensions of files.
const DOCUMENTS: [(&str, &[&str]); 10] = [
    ("3MF project or model", &["3mf"]),
    ("STL model", &["stl"]),
    ("OLTP model", &["oltp"]),
    ("OBJ model", &["obj"]),
    ("AMF model", &["amf"]),
    ("PLY model", &["ply"]),
    ("glTF model", &["glb", "gltf"]),
    ("Draco model", &["drc"]),
    ("SVG drawing", &["svg", "svgz"]),
    ("STEP model", &["step", "stp", "p21"]),
];

/// What `crates/device` looks for. Bambu Lab, Flashforge and Creality printers are found in other ways.
const SERVICES: [&str; 2] = ["_octoprint._tcp", "_moonraker._tcp"];

/// Kinds of pictures in an icon file and their sides in pixels.
const PICTURES: [(&[u8; 4], u32); 10] = [
    (b"icp4", 16),
    (b"ic11", 32),
    (b"icp5", 32),
    (b"ic12", 64),
    (b"ic07", 128),
    (b"ic13", 256),
    (b"ic08", 256),
    (b"ic14", 512),
    (b"ic09", 512),
    (b"ic10", 1024),
];

/// Builds the programs and puts `rslicer.app` into `folder`.
pub fn bundle(folder: &Path) -> anyhow::Result<()> {
    if !cfg!(target_os = "macos") {
        bail!("only macOS can make and sign an app for macOS");
    }
    let root = root().canonicalize()?;
    let target = format!("{}-apple-darwin", env::consts::ARCH);
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut build = Command::new(cargo);
    build.args(["build", "--release", "--locked", "-p", "rslicer-app", "-p", "rslicer-cli"]);
    // The tool of Rust's toolchain that drops symbols does not work everywhere, so that of the system does it below.
    build.args(["--config", "profile.release.strip=\"none\""]);
    // Messages about panics name source files. The name of who builds is none of their readers' business.
    let sources = env::var_os("CARGO_HOME").map(PathBuf::from);
    let sources =
        sources.or_else(|| Some(env::home_dir()?.join(".cargo"))).context("there is no home folder")?;
    let remap = |from: &Path, to| format!("--remap-path-prefix={}={to}", from.display());
    let flags = [remap(&sources, "/cargo"), remap(&root, "/rslicer")].join("\x1f");
    build.env("CARGO_ENCODED_RUSTFLAGS", flags).env("MACOSX_DEPLOYMENT_TARGET", OLDEST_SYSTEM);
    run(build.current_dir(&root))?;
    let built = env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), |dir| root.join(dir));
    let built = built.join("release");

    // It takes its place only once it is complete.
    fs::create_dir_all(folder)?;
    let folder = folder.canonicalize()?;
    let app = folder.join("rslicer.app");
    let partial = folder.join("rslicer.app.part");
    remove(&partial)?;
    let contents = partial.join("Contents");
    let (programs, resources) = (contents.join("MacOS"), contents.join("Resources"));
    fs::create_dir_all(&programs)?;
    fs::create_dir_all(&resources)?;
    for name in ["rslicer-app", "rslicer"] {
        let from = built.join(name);
        let to = programs.join(name);
        fs::copy(&from, &to).with_context(|| format!("cannot copy {}", from.display()))?;
        // Makes the signature of the linker invalid, so this comes before signing.
        run(Command::new("/usr/bin/strip").arg(&to))?;
    }
    fs::write(contents.join("Info.plist"), info())?;
    fs::write(resources.join("rslicer.icns"), icon(&fs::read_to_string(root.join("assets/icon.svg"))?)?)?;
    fs::copy(root.join("LICENSE"), resources.join("LICENSE"))?;
    fs::write(resources.join("THIRD-PARTY.txt"), notice::notice(&target)?)?;

    // Apple silicon runs nothing unsigned. `-` is a signature without an identity.
    for path in [programs.join("rslicer"), partial.clone()] {
        run(Command::new("codesign").args(["--force", "--sign", "-"]).arg(path))?;
    }
    run(Command::new("codesign").args(["--verify", "--strict", "--deep"]).arg(&partial))?;
    remove(&app)?;
    fs::rename(&partial, &app)?;
    println!("{}", app.display());
    Ok(())
}

/// Signs the app in the usual folder for other machines. With credentials for `notarytool` it also has Apple check the app, and
/// attaches the ticket, so that macOS opens it without asking Apple.
pub fn sign(identity: &str, credentials: &[&str]) -> anyhow::Result<()> {
    let folder = usual_folder();
    let app = folder.join("rslicer.app");
    ensure!(app.exists(), "there is no {}: run `cargo xtask bundle` first", app.display());
    // What is inside comes first, since the signature of the app covers it.
    for path in [app.join("Contents/MacOS/rslicer"), app.clone()] {
        let options = ["--force", "--options", "runtime", "--timestamp", "--sign", identity];
        run(Command::new("codesign").args(options).arg(path))?;
    }
    run(Command::new("codesign").args(["--verify", "--strict", "--deep"]).arg(&app))?;
    if credentials.is_empty() {
        println!("signed, but not notarized: {}", app.display());
        return Ok(());
    }

    let archive = folder.join("notarize.zip");
    run(Command::new("ditto").args(["-c", "-k", "--keepParent"]).arg(&app).arg(&archive))?;
    let notary = |command: &str| {
        let mut notary = Command::new("xcrun");
        notary.args(["notarytool", command]).args(credentials);
        notary
    };
    println!("waiting for Apple to check the app");
    let output = notary("submit")
        .args(["--wait", "--timeout", "30m", "--output-format", "json"])
        .arg(&archive)
        .stderr(Stdio::inherit())
        .output()
        .context("cannot run notarytool")?;
    fs::remove_file(&archive)?;
    let text = String::from_utf8_lossy(&output.stdout);
    // The exit code does not say what Apple thinks of the app.
    let answer: Value = serde_json::from_str(&text).with_context(|| format!("notarytool failed: {text}"))?;
    if answer["status"] != "Accepted" {
        if let Some(id) = answer["id"].as_str() {
            run(notary("log").arg(id))?;
        }
        bail!("the app was not notarized: {answer}");
    }
    run(Command::new("xcrun").args(["stapler", "staple"]).arg(&app))?;
    // What macOS asks before it opens a download.
    run(Command::new("spctl").args(["--assess", "--type", "execute", "--verbose"]).arg(&app))?;
    println!("signed and notarized: {}", app.display());
    Ok(())
}

fn remove(folder: &Path) -> anyhow::Result<()> {
    if folder.exists() {
        fs::remove_dir_all(folder).with_context(|| format!("cannot replace {}", folder.display()))?;
    }
    Ok(())
}

fn run(command: &mut Command) -> anyhow::Result<()> {
    let status = command.status().with_context(|| format!("cannot run {:?}", command.get_program()))?;
    ensure!(status.success(), "{:?} failed", command.get_program());
    Ok(())
}

/// Where the app goes unless told otherwise.
pub fn usual_folder() -> PathBuf {
    root().join("target/bundle")
}

fn info() -> String {
    let documents: String = DOCUMENTS
        .iter()
        .map(|(name, extensions)| {
            let extensions: String = extensions.iter().map(|e| format!("<string>{e}</string>")).collect();
            // `Alternate` offers the app under "Open with" and leaves what opens these files as it is.
            format!(
                "\t\t<dict>\n\
                 \t\t\t<key>CFBundleTypeName</key><string>{name}</string>\n\
                 \t\t\t<key>CFBundleTypeRole</key><string>{role}</string>\n\
                 \t\t\t<key>LSHandlerRank</key><string>Alternate</string>\n\
                 \t\t\t<key>CFBundleTypeExtensions</key><array>{extensions}</array>\n\
                 \t\t</dict>\n",
                role = if name.starts_with("3MF") { "Editor" } else { "Viewer" },
            )
        })
        .collect();
    let services: String = SERVICES.iter().map(|service| format!("<string>{service}</string>")).collect();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleIdentifier</key><string>com.lemonyclick.rslicer</string>
	<key>CFBundleName</key><string>rslicer</string>
	<key>CFBundleDisplayName</key><string>rslicer</string>
	<key>CFBundleExecutable</key><string>rslicer-app</string>
	<key>CFBundleIconFile</key><string>rslicer</string>
	<key>CFBundlePackageType</key><string>APPL</string>
	<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
	<key>CFBundleDevelopmentRegion</key><string>en</string>
	<key>CFBundleShortVersionString</key><string>{VERSION}</string>
	<key>CFBundleVersion</key><string>{VERSION}</string>
	<key>LSMinimumSystemVersion</key><string>{OLDEST_SYSTEM}</string>
	<key>LSApplicationCategoryType</key><string>public.app-category.graphics-design</string>
	<key>NSPrincipalClass</key><string>NSApplication</string>
	<key>NSHighResolutionCapable</key><true/>
	<key>NSSupportsAutomaticGraphicsSwitching</key><true/>
	<key>NSHumanReadableCopyright</key><string>Free software under the AGPL, version 3</string>
	<key>NSLocalNetworkUsageDescription</key><string>rslicer finds 3D printers on your network, sends prints to them and shows how they are doing.</string>
	<key>NSBonjourServices</key><array>{services}</array>
	<key>CFBundleDocumentTypes</key>
	<array>
{documents}	</array>
</dict>
</plist>
"#
    )
}

/// A square drawing as PNG files of these sizes.
fn pictures(svg: &str, sides: &[u32]) -> anyhow::Result<Vec<Vec<u8>>> {
    let tree =
        Tree::from_str(svg, &Options::default(), &Resolvers::default()).context("the icon cannot be read")?;
    let draw = |&side: &u32| {
        let mut picture = Pixmap::new(side, side).context("the icon has no size")?;
        let scale = side as f32 / tree.size().width();
        resvg::render(&tree, Transform::from_scale(scale, scale), &mut picture.as_mut());
        Ok(picture.encode_png()?)
    };
    sides.iter().map(draw).collect()
}

/// Writes the icons for windows and for the `.exe`, from `assets/icon.svg`.
pub fn icons() -> anyhow::Result<()> {
    const SIDES: [u32; 5] = [16, 32, 48, 64, 256];
    let assets = root().join("assets");
    let all = pictures(&fs::read_to_string(assets.join("icon.svg"))?, &SIDES)?;
    fs::write(assets.join("icon.png"), &all[4])?;
    // The list of an ICO file comes before all pictures; 0 stands for 256.
    let mut file = vec![0, 0, 1, 0, SIDES.len() as u8, 0];
    let mut at = file.len() + 16 * SIDES.len();
    for (side, png) in SIDES.iter().zip(&all) {
        let side = (side % 256) as u8;
        file.extend_from_slice(&[side, side, 0, 0, 1, 0, 32, 0]);
        file.extend_from_slice(&u32::try_from(png.len())?.to_le_bytes());
        file.extend_from_slice(&u32::try_from(at)?.to_le_bytes());
        at += png.len();
    }
    all.iter().for_each(|png| file.extend_from_slice(png));
    fs::write(assets.join("icon.ico"), file)?;
    Ok(())
}

/// An icon file with all sizes of a square drawing.
fn icon(svg: &str) -> anyhow::Result<Vec<u8>> {
    let mut entries = Vec::new();
    for ((kind, _), png) in PICTURES.iter().zip(pictures(svg, &PICTURES.map(|(_, side)| side))?) {
        entries.extend_from_slice(*kind);
        entries.extend_from_slice(&u32::try_from(png.len() + 8)?.to_be_bytes());
        entries.extend_from_slice(&png);
    }
    let mut file = b"icns".to_vec();
    file.extend_from_slice(&u32::try_from(entries.len() + 8)?.to_be_bytes());
    file.append(&mut entries);
    Ok(file)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use rslicer_formats::Format;

    use super::*;

    #[test]
    fn the_app_offers_to_open_what_it_can_read() {
        let listed: BTreeSet<&str> =
            DOCUMENTS.iter().flat_map(|(_, extensions)| *extensions).copied().collect();
        let known: BTreeSet<&str> = Format::EXTENSIONS.iter().map(|(extension, _)| *extension).collect();
        assert_eq!(listed, known);
        let info = info();
        assert!(listed.iter().all(|extension| info.contains(&format!("<string>{extension}</string>"))));
    }

    #[test]
    fn the_icon_has_all_sizes() {
        let file = icon(&fs::read_to_string(root().join("assets/icon.svg")).unwrap()).unwrap();
        let number = |at: usize| u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) as usize;
        assert_eq!((&file[..4], number(4)), (&b"icns"[..], file.len()));
        let mut at = 8;
        for (kind, side) in PICTURES {
            assert_eq!(&file[at..at + 4], kind);
            // The width in the first chunk of the PNG file.
            assert_eq!(number(at + 8 + 16), side as usize);
            at += number(at + 4);
        }
        assert_eq!(at, file.len());
    }
}
