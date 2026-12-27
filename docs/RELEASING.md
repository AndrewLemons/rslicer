# Packaging and releasing

## Making a release

Versions follow [semantic versioning](https://semver.org). Before 1.0, a new minor version may break files and arguments, and
its notes say so. The library of presets has a version of its own, by date.

1. Set `version` under `[workspace.package]` in `Cargo.toml`, run `cargo check` so that `Cargo.lock` follows, and commit both as
   `release: 0.2.0`. If `library/` changed since the last release, raise `version` in `library/library.toml` as well:
   otherwise nobody gets the update.
2. Wait until CI is green on `main`, then tag that commit and push the tag:

   ```sh
   git tag -a v0.2.0 -m "rslicer 0.2.0" && git push origin v0.2.0
   ```

3. The [release workflow](../.github/workflows/release.yml) checks that tag and version agree, builds for all systems and makes a
   **draft** with the files, their checksums and notes from the merged pull requests.
4. Try a file from the draft on each system you have. Write on top of the notes what people will notice, then publish.

Publishing is what makes the release known: the app asks GitHub for the latest release once a day, and
`rslicer library update rslicer` gets the presets from it. Neither sees drafts or prereleases.

| File | Contents |
| --- | --- |
| `rslicer-<version>-macos-arm64.zip` | `rslicer.app`, with the command line inside |
| `rslicer-<version>-linux-x64.tar.gz`, `rslicer-<version>-windows-x64.zip` | the app `rslicer-app`, the command line `rslicer`, licenses |
| `rslicer-<year>.<month>.<n>.zip`, `index.toml` | the library of presets, by its own version, and where the app looks for it |
| `SHA256SUMS` | checksums of all of these |

## macOS

```sh
cargo xtask bundle            # target/bundle/rslicer.app
cargo xtask bundle <folder>   # somewhere else
```

The app is for the kind of processor it was built on. It has:

- `Contents/MacOS/rslicer-app`, the app, and `Contents/MacOS/rslicer`, the command line.
- `Info.plist`, written by `crates/xtask/src/bundle.rs`. The app offers itself for every format it reads, but as an
  alternative only: what opens these files stays as it is. The text about the local network appears when macOS asks
  whether the app may use it, which it needs to find and reach printers. `NSBonjourServices` must list what
  `crates/device` looks for.
- The icon, drawn from `assets/icon.svg` in all sizes.
- `LICENSE` and `THIRD-PARTY.txt`, the notices and licenses of everything that is part of the programs.

The command changes nothing outside its folder. Paths of the machine that builds are kept out of the programs.

The signature is ad hoc: it has no identity and is only good for the machine that made it. On other machines macOS blocks
the app until the user allows it under *Privacy & Security*. Since the signature changes with every build, macOS may ask
again for the local network and for passwords in the keychain.

### Developer ID and notarization

This needs a paid Apple developer account, and our releases do not have it yet. Sign the inner program first, with the hardened
runtime, then the app:

```sh
codesign --force --options runtime --timestamp --sign "Developer ID Application: <name> (<team>)" \
    target/bundle/rslicer.app/Contents/MacOS/rslicer
codesign --force --options runtime --timestamp --sign "Developer ID Application: <name> (<team>)" \
    target/bundle/rslicer.app
ditto -c -k --keepParent target/bundle/rslicer.app rslicer.zip
xcrun notarytool submit rslicer.zip --keychain-profile <profile> --wait
xcrun stapler staple target/bundle/rslicer.app
```

Zip the app again after stapling. Nobody has tried these steps yet.

## Linux and Windows

`cargo build --release -p rslicer-app -p rslicer-cli` makes two programs that need no other files. There are no installers.
On Linux the build needs a C linker and the development files of Fontconfig, Wayland and xkbcommon:

```sh
sudo apt install gcc libfontconfig-dev libwayland-dev libxkbcommon-dev   # Debian, Ubuntu
```

`cargo xtask notice <target> THIRD-PARTY.txt` writes the notices that have to go with the programs.

## Licenses and other languages

`cargo xtask licenses` looks at everything the programs are built from on macOS, Linux and Windows. It fails for licenses
that do not go with the AGPL, version 3, and for crates that compile C or C++ or link a library. The few exceptions are
listed with their reasons in `crates/xtask/src/licenses.rs`. As a proof, CI builds with `CC` and `CXX` set to a program that
always fails.
