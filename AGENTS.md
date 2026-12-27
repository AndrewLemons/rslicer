# Working on rslicer

rslicer is a slicer for 3D printers, written in Rust and based on OrcaSlicer **v2.5.4**, "the reference". The same settings
and the same model should give the same print: equivalent G-code, not identical digits. Architecture, interface, speed and
memory use should all be better.

These are the rules for everybody who changes the code, people and agents alike. How to set up, propose and discuss changes is
in [CONTRIBUTING.md](CONTRIBUTING.md).

- Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for crate boundaries, and [docs/README.md](docs/README.md) for which other
  document goes with what you are about to change.
- Out of scope: Bambu's proprietary network plugin, Orca's Python plugins, cloud accounts.
- Pure Rust only. No C or C++ dependencies built or linked by our crates, apart from OS frameworks through Rust bindings.
  `cargo xtask licenses` checks it.

## Code

- Port behavior, not structure. Understand what the reference achieves, then write the design you would choose from
  scratch: simpler, faster, smaller. Question inherited complexity, dead options and workarounds; keep hard-won
  edge-case handling. When a well-maintained crate does the job, use it.
- Never trade code quality for matching rounding. [docs/PARITY.md](docs/PARITY.md) says what must match.
- Memory is a first-class goal alongside speed: measure both.
- Files, printers and web pages are made by strangers. [docs/THREAT-MODEL.md](docs/THREAT-MODEL.md) says what they may do.
- No stubs that silently return wrong results. If something must wait, return a typed error.
- Comments explain why, not what. Keep an `// Orca: File.cpp::function` pointer on ported algorithms, so that differences
  can be traced.
- Library crates: `thiserror` errors, `tracing` logs, no `println!`, no panics on user input.
- American English everywhere: identifiers, interface, docs, commits.

## Tests

- A fix comes with a test that fails without it.
- Port the relevant Catch2 cases of the reference, and add differential tests against it where they catch more. Tests must
  pass without `.reference`, unless marked `#[ignore]`.
- Never read a user's own slicer data (`~/Library/Application Support/{OrcaSlicer,BambuStudio,PrusaSlicer}` and the like): it
  holds passwords of printers. Use fixtures and temporary folders, and pass `--datadir` to the apps.
- On macOS cargo runs tests through `tools/capped.py`, which ends any that needs more than 4 GB. Start other programs whose
  memory use is not known the same way: `tools/capped.py --gb 4 --seconds 120 <command>`. A program that hits the cap is a
  finding: do not raise the cap, find out why.

## Commands

| | |
| --- | --- |
| `cargo nextest run -p rslicer-<crate>` | tests of one crate |
| `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all` | what CI checks |
| `cargo run -p rslicer-app -- --datadir <folder>` | the app; development builds refuse your own data folder |
| `cargo run -p rslicer-app --example shots -- <folder> [name]` | pictures of every screen, without a window |
| `cargo parity run [filter]` | comparison with OrcaSlicer |
| `cargo xtask` | lists the rest: settings, icons, bundle, licenses, library |

## Commits

`area: imperative summary`, for example `geometry: port medial axis`. The area is a crate without its prefix, or `docs`, `ci`,
`library`, `tools`, `workspace`, `release`. Lower case, no period, at most 72 characters; details go into the body. One
matter per commit. No `Co-Authored-By:` or other trailers for tools.
