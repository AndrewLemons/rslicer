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

Releases are signed with the Developer ID of Lemony Click, LLC and notarized by Apple, so that macOS opens them without
complaint. The release workflow does it with these secrets of the repository. Without them a tag fails, and a run by hand
gives an app with the ad hoc signature.

| Secret | Contents |
| --- | --- |
| `MACOS_CERTIFICATE` | the certificate *Developer ID Application* with its private key, as a `.p12` file in Base64 |
| `MACOS_CERTIFICATE_PASSWORD` | the password of that file |
| `NOTARY_KEY` | a team key for the App Store Connect API, the text of the `.p8` file |
| `NOTARY_KEY_ID`, `NOTARY_ISSUER` | the ID of that key, and the issuer ID shown above the list of keys |

To set them up, or to replace the certificate before it expires:

1. Create a *Developer ID Application* certificate at [developer.apple.com](https://developer.apple.com/account/resources/certificates/add)
   with the intermediate *G2 Sub-CA*. Only the account holder can. Open it, find it in Keychain Access under *My
   Certificates*, and export it with its key as `certificate.p12`.
2. Create a team key at [App Store Connect](https://appstoreconnect.apple.com/access/integrations/api) with the role
   *Developer*. Its `.p8` file can be downloaded only once.
3. Store them. The commands without a file ask for the value:

   ```sh
   base64 -i certificate.p12 | gh secret set MACOS_CERTIFICATE
   gh secret set MACOS_CERTIFICATE_PASSWORD
   gh secret set NOTARY_KEY < AuthKey_<id>.p8
   gh secret set NOTARY_KEY_ID
   gh secret set NOTARY_ISSUER
   ```

4. Keep both files in a password manager and delete them from the disk. Run the release workflow by hand to try the secrets.

What was signed before a certificate expired keeps working.

On your own machine, `cargo xtask sign` does the same with the app from `cargo xtask bundle`:

```sh
security find-identity -v -p codesigning           # lists certificates; use the hash if two have the same name
xcrun notarytool store-credentials rslicer         # once; asks for the key and keeps it in the keychain
cargo xtask sign <hash> --keychain-profile rslicer # without the profile it signs only
```

## Linux and Windows

`cargo build --release -p rslicer-app -p rslicer-cli` makes two programs that need no other files. There are no installers.
On Linux the build needs a C linker and the development files of Fontconfig, Wayland and xkbcommon:

```sh
sudo apt install gcc libfontconfig-dev libwayland-dev libxkbcommon-dev   # Debian, Ubuntu
```

`cargo xtask notice <target> THIRD-PARTY.txt` writes the notices that have to go with the programs.

## Licenses

`deny.toml` lists the licenses that go with the AGPL, version 3. CI runs `cargo deny check licenses` with
[cargo-deny](https://github.com/EmbarkStudios/cargo-deny) and fails for a dependency with any other license.
