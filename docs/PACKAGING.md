# Packaging

## macOS

```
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

The command does nothing with `/Applications`, with what opens which file or with other settings of the system. File paths of
the machine that builds are kept out of the programs.

The signature is ad hoc: it has no identity and is only good for the machine that made it. On other machines macOS blocks
the app until the user allows it under Privacy & Security. Since the signature changes with every build, macOS may ask
again for the local network and for passwords in the keychain.

### For others: Developer ID and notarization

This needs a paid Apple developer account and is never done by our tools. Sign the inner program first, with the
hardened runtime, then the app:

```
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

The whole workspace passes `cargo check` for both, except `rslicer-parity` on Windows, but nobody has run it there.
There are no packages. `cargo build --release -p rslicer-app -p rslicer-cli` makes two programs that need no other files.
On Linux the build needs the development files of Fontconfig, Wayland and xkbcommon.
`cargo xtask notice <target> THIRD-PARTY.txt` writes the notices that have to go with them.

## Licenses and other languages

`cargo xtask licenses` looks at everything the programs are built from on macOS, Linux and Windows. It fails for licenses
that do not go with the AGPL, version 3, and for crates that compile C or C++ or link a library. The few exceptions are
listed with their reasons in `crates/xtask/src/licenses.rs`. As a proof, CI builds with `CC` and `CXX` set to a program that
always fails.
