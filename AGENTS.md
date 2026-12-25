# rslicer contributor guide

rslicer is a Rust rewrite of OrcaSlicer **v2.5.4**. Same settings plus same model should give the same print: equivalent
G-code, not identical digits. Architecture, UI, speed and memory use should all be better than the original.

- Reference source: `.reference/orca-v2.5.4` (git-ignored). Reference binary: `.reference/app-2.5.4/OrcaSlicer.app`.
- Out of scope: Bambu's proprietary network plugin, Orca's Python plugin system, Orca/Bambu cloud accounts.
- Pure Rust only. No C/C++ dependencies built or linked by our crates, apart from OS frameworks through Rust bindings.
- Read `docs/ARCHITECTURE.md` for crate boundaries and `docs/PARITY.md` for the parity rules before you port anything.

## Working rules

- Own only the crates named in your task. Need a change elsewhere? Small additive changes are fine; tell the
  coordinator in your report. Never rewrite another crate's API.
- Port behaviour, not structure. Understand what the reference achieves, then write the design you would choose from
  scratch: simpler, faster, smaller. Question inherited complexity, dead options and workarounds; keep hard-won
  edge-case handling. When a well-maintained crate does the job, use it.
- Never trade code quality for matching rounding. See `docs/PARITY.md` for what must match.
- Memory is a first-class goal alongside speed: measure both.
- Do not leave stubs that silently return wrong results. If something must wait, return a typed error or
  `todo!("reason")` and list it in your report.
- Comments explain why, not what. Keep a `// Orca: File.cpp::function` pointer on ported algorithms so parity
  bugs can be traced.
- Library crates: `thiserror` errors, `tracing` logs, no `println!`, no panics on user input.
- Never read the user's own slicer data (`~/Library/Application Support/{OrcaSlicer,BambuStudio,PrusaSlicer}`): it holds
  printer passwords and API keys. Use fixtures and temp directories, and pass `--datadir` to the reference app.
- Tests: port the relevant Catch2 cases from `.reference/orca-v2.5.4/tests`, and add differential tests against
  the reference where they catch more. Tests must not need `.reference` to pass unless marked `#[ignore]`.

## Commands

- `cargo nextest run -p rslicer-<crate>`; `cargo clippy -p rslicer-<crate> --all-targets`; `cargo fmt -p rslicer-<crate>`
- `cargo parity ...` compares our G-code with the reference (see `docs/PARITY.md`).
- Several agents share one checkout and one `target/`: always pass `-p`, never run `cargo clean`, and do not
  create extra target directories (disk is limited).
- Keep commands short. Run independent checks as separate parallel calls, not one long chain. Scripts, fuzzers and
  benchmarks finish in about a minute unless a reliable answer needs longer. Never skip a check to save time, and never
  overload the machine: builds are capped at 3 jobs each because several run at once.
- One runaway evaluation took this machine down repeatedly (three processes, 50 GB, 24 GB of memory). Start anything
  whose memory use is not known through `tools/capped.py --gb 4 --seconds 120 <command>`: third-party programs and crates
  under evaluation, fuzzers, parsers fed with new files, large models, new algorithms. Run at most two of them at once,
  4 GB together. A program that hits the cap is a finding: do not raise the cap, find out why.
  Cargo runs every test through it by itself (`.cargo/config.toml`); never start test binaries around it.

## Commits

Commit straight to `main`, small and tested, only your own paths: `git add <paths> && git commit -m "..." -- <paths>`.
Never `git add -A`, `stash`, `reset`, `checkout`, `rebase` or amend: other agents have uncommitted work in this tree.
Never push. Subject style: `area: imperative summary`, for example `geometry: port medial axis`.
Never end messages with any kind of `Co-Authored-By:`.
