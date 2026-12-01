# mojave-foundry: agent instructions

mojave-foundry converts a user's own Fallout 3 or Fallout: New Vegas
install into a Fallout 2 format mod layer that `vault-engine` can load.
Both games are supported targets: New Vegas slices live in `slices/`,
Fallout 3 slices in `slices/fo3/`, and a change for one must not break the
other. It is an offline tool. It ships no game data.

## Asset hygiene

- No game asset ever enters git: nothing from a Fallout 3 or New Vegas install,
  nothing from a Fallout 2 install, nothing extracted from either, and no converted
  output. `.gitignore` blocks the file types and output directories; do not
  work around it with `git add -f`.
- Every unit and integration test runs on synthetic fixtures built in memory
  by code in this repository (or small hand-authored text under
  `tests/fixtures/`). A test must not need a game install.
- Do not paste game data into source, tests, docs, commit messages or issue
  text. That includes record contents, dialogue, script text, texture pixels
  and palettes.
- Real-data runs write only to the `--out` directory, which must sit outside
  git or under an ignored path.

## Reference policy

mojave-foundry is **not** a clean-room project (owner decision,
2026-11-19). Its own code may be written with any public reference: format
documentation, wikis, tool documentation, and inspection of the owner's own
game files. The clean-room wall belongs to `vault-engine` and applies only
to what changes that engine's code; see "vault-engine boundary" below.

Three rules still hold here, for licensing rather than clean-room reasons:

- **`fnv_decomp`** is a read-only reference for non-data runtime behaviour.
  Never copy or port its code line by line. Never vendor or mirror it. Never
  build it. Never require a decrypted executable.
- **`nif.xml`** is format documentation only. Every NIF parser here is
  written by hand. No code generation from `nif.xml`, and no copying of its
  text into this repository.
- No third-party source code is pasted into this repository, whatever its
  origin.

## vault-engine boundary

- `vault-formats` is a one-way dependency pinned by revision in the root
  `Cargo.toml`. Never edit `vault-engine` from this repository, and never
  add a dependency in the other direction.
- When this pipeline needs something `vault-engine` lacks, write an owner
  brief under `docs/vault-engine-briefs/`. A brief describes Fallout 1 and 2
  engine behaviour and file layouts in generic terms. It never mentions Fallout 3,
  New Vegas, their file formats, this pipeline's internals, or `fnv_decomp`.
- **Briefs are clean-room.** They change the engine's code, so the
  `vault-engine` wall applies to them in full: a brief is derived only from
  `vault-engine`'s own source and approved specs at the pinned revision.
  Whoever writes a brief must not read, search for or reference
  decompilations or re-implementations of the Fallout 1 or 2 executables
  (`fallout1-re`, `fallout2-ce`, `sfall` and the like) while doing so.
- Until a brief lands upstream, the local adapter lives in `crates/emit`
  behind a trait, so that swapping to the upstream writer is a one-file
  change.

## Engineering rules

- Edition 2024, `rust-version` 1.89, `unsafe_code = "forbid"`, clippy `all`
  at `-D warnings`. These match `vault-engine`.
- Determinism: identical inputs produce byte-identical outputs. Iterate in
  sorted order (`BTreeMap`, sorted `Vec`), never in hash order. No
  timestamps, host names or absolute paths in any output. The number of
  `--jobs` must not change any output byte.
- Parsers return `Result`. Malformed input is an error with an offset, not
  a panic, an unbounded allocation or an endless loop. Bound every count and
  length read from a file against the bytes remaining.
- `docs/contracts.md` holds the interfaces shared between crates. Change it
  first, then the code.

## Gates

A milestone is done when the full gate passes:

```
./scripts/gate.sh
```

It runs `cargo fmt --check`, clippy at `-D warnings`, every test, the brief
linter, and the byte-identity check of the Goodsprings and Prospector
Saloon baselines against the owner's installs (paths in the git-ignored
`gate.env`). `./scripts/gate.sh --fast` skips the byte-identity check and
needs no install; `./scripts/gate.sh briefs` runs the brief linter alone.
A baseline is refreshed only on the owner's explicit decision, after a
recorded diff audit.

## Working with several agents

- At most four agents build at once, each with `-j 4`: the development
  machine has 15 GB of RAM.
- Each agent owns whole crates. Two agents never edit the same crate, and
  only the lead edits the root `Cargo.toml`, `Cargo.lock`, `docs/contracts.md`
  and `crates/mojave-convert`.
- Agents build only their own crates (`cargo test -p <crate>`). The lead
  runs the workspace gates once per wave.
- In a sandbox where `~/.cargo/registry` is read-only, set
  `CARGO_HOME=$PWD/target/cargo-home`.

## Where things stand

- `docs/contracts.md` is the reference for every stage and file layout,
  and `docs/running.md` for how to build and play a layer.
- Two render targets exist: tiles and wall strips (the default, used by
  the baselines) and painted backdrops (`render_target = "backdrop"`,
  contracts section 12). Town-map hubs (`hub = true`) build on the
  backdrop target.
- `crates/transpile` holds the script, dialogue, quest and package
  lowering and is under active development. `crates/ragdoll` holds death
  art.
- Layer files for different towns share one profile: a rule is general
  and data-driven, never keyed to one town's names or identifiers.
