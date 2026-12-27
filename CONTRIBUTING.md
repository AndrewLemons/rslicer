# Contributing to rslicer

Bug reports, tests on printers, presets and code are all welcome. By taking part you agree to our
[code of conduct](CODE_OF_CONDUCT.md). Please [report security problems privately](SECURITY.md) and not as an issue.

## Ways to help

| | |
| --- | --- |
| Report a bug | [Open an issue](https://github.com/AndrewLemons/rslicer/issues/new/choose). *Help → Report a problem* in the app fills in version and system. Please attach a project file (`.3mf`) that shows the problem. |
| Test a printer | So far we have only tried a Bambu Lab P1S. [docs/HARDWARE-TESTS.md](docs/HARDWARE-TESTS.md) has the steps. |
| Fix or add a preset | Printers, filaments and processes are TOML files in [`library/`](library). See [below](#presets). |
| Try Linux or Windows | We develop on macOS, and nobody has tried the app on the others yet. |
| Write code | Start with an issue marked [good first issue](https://github.com/AndrewLemons/rslicer/labels/good%20first%20issue). |

Please open an issue before you begin something large or change how something works, so that nobody writes code that cannot be
merged. For small fixes just send the pull request.

Before you publish a project, G-code or a log, look through it for addresses, serial numbers and access codes. rslicer
keeps them out of its files, but other slicers may not.

## Setting up

You need [rustup](https://rustup.rs), which fetches the right version of Rust by itself, and

- **macOS**: the command line tools (`xcode-select --install`)
- **Linux**: `sudo apt install gcc libfontconfig-dev libwayland-dev libxkbcommon-dev`, or what your distribution calls them
- **Windows**: the *Desktop development with C++* tools of Visual Studio, for their linker

```sh
git clone https://github.com/AndrewLemons/rslicer && cd rslicer
cargo run -p rslicer-app -- --datadir ./target/data     # the app, with presets and preferences in that folder
cargo run -p rslicer-cli -- slice part.stl --printer bambu/p1s --output-dir out
```

The first build takes some minutes. Tests run with [cargo-nextest](https://nexte.st):

```sh
cargo nextest run -p rslicer-geometry    # the crate you changed
cargo nextest run --workspace            # everything
```

## Making a change

[AGENTS.md](AGENTS.md) has the rules for code, tests and commits. They apply to people and to coding
agents. [docs/](docs/README.md) explains how things work and why.

Before you open a pull request:

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace
```

- One matter per pull request. Its title follows the same rule as commits, `area: imperative summary`, as it becomes the
  commit on `main` and a line in the release notes.
- If prints change, say how you know that the new G-code is right: a comparison, a photo, or a printer it ran on.
- If the interface changes, add a picture. `cargo run -p rslicer-app --example shots -- <folder> <scene>` draws them.
- A new dependency needs a reason, must be pure Rust, and needs a license that `deny.toml` allows.
- You may use AI tools. You must understand and test what you send, and be able to answer questions about it.

### Presets

Each printer, filament and process is one file in `library/`; [docs/PRESETS.md](docs/PRESETS.md) describes the format. After
an edit this must report nothing:

```sh
cargo run -p rslicer-cli -- library check library
```

Say where the numbers come from, for example the maker's data sheet, your own calibration or another slicer. You do not need to touch this
repository to share presets: any Git repository can be [a library](docs/PRESETS.md#a-library) that others add by its address.

### Comparing with OrcaSlicer

Changes to toolpaths and G-code are measured against OrcaSlicer 2.5.4 with `cargo parity`. It only works on macOS so far, and
needs two things in the git-ignored folder `.reference`:

- `.reference/orca-v2.5.4`: the source, `git clone --depth 1 --branch v2.5.4 https://github.com/OrcaSlicer/OrcaSlicer`
- `.reference/app-2.5.4/OrcaSlicer.app`: the app from [its release](https://github.com/OrcaSlicer/OrcaSlicer/releases/tag/v2.5.4)

`cargo parity run cube` is a quick first try, and [docs/PARITY.md](docs/PARITY.md) explains the results. If you have no Mac, say
so in the pull request, and we run it for you.

## License

rslicer is licensed under the [GNU AGPL, version 3](LICENSE). What you contribute is licensed the same way. There is no
agreement to sign, and you keep your copyright.
