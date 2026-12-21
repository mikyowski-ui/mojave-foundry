# Owner briefs for `vault-engine`

Requests for production writers in `vault-engine`, written in generic
Fallout 1 and 2 engine terms. Each one is derived only from `vault-engine`'s
own source and approved specifications at the pinned revision (`3adeac9`),
cites the module and specification sections it rests on, and tags each
requirement `[Must-match]`, `[May-improve]` or `[Safe rule]`.

| Brief | Asks for |
| --- | --- |
| [frm-writer.md](frm-writer.md) | An FRM writer in `vault-formats` that `FrmArchive::parse` reads back frame for frame, with adjacent sequence sharing |
| [lst-writer.md](lst-writer.md) | An LST writer and appending editor in `vault-formats`, one position per line for every list kind, with the 4,096-entry art index limit |
| [msg-writer.md](msg-writer.md) | A MSG writer in `vault-formats` that refuses text the brace format cannot carry, and appends to an existing file |
| [gam-writer.md](gam-writer.md) | A GAM writer in `vault-formats` for map and campaign variable initializers |
| [int-assembler.md](int-assembler.md) | A small `.INT` assembler and source listing in `vault-vm`, round-tripped through `IntProgram::parse_in`, with open questions |
| [prerendered-backdrop-cutaway.md](prerendered-backdrop-cutaway.md) | Optional per-map, per-elevation backdrop images in `vault-render` and `vault-formats` with a 16-bit hex-order depth plane and a foreground fade plane, drawn identically on both render paths (at `4d5183a`) |
| [extended-art-namespaces.md](extended-art-namespaces.md) | An explicit error for art indexes past 4,095, an extended art identifier that keeps every existing one's meaning, and additive `[[art]]`, `[[protos]]` and tile-remap rows in `vault-mod.toml` (at `4d5183a`) |
| [terminal-and-note-modal.md](terminal-and-note-modal.md) | A data-driven document and terminal reader in `vault_core::ui`, opened by new mod script words, with skill locks, passwords, `.msg` text and logged-input replay (at `4d5183a`) |
| [ogg-audio-streaming.md](ogg-audio-streaming.md) | Ogg Vorbis playback for mod layers' music, speech and effects, with a portable decoder in `vault-formats` and streaming in `vault-platform`, base data unaffected (at `4d5183a`) |
| [manifest-script-dialogue-msg.md](manifest-script-dialogue-msg.md) | Dialogue message files (`dialog/<name>.msg`) for script rows a `[[scripts]]` manifest table registers, resolved through the same registry that finds the program, in every layer order, with `Error` text for a missing file (at `4d5183a`) |
| [backdrop-click-picking.md](backdrop-click-picking.md) | A backdrop pixel the refresh draws dissolved through the player's see-through mask (or the cursor peek) no longer stops the pick, so an object seen through a painted wall in front of the player can be clicked (at `a84701f`) |
| [backdrop-underfloor-plane.md](backdrop-underfloor-plane.md) | An optional under-floor colour plane (plane bit 3, version 1) in backdrop chunks, drawn in the floor pass under every object, so a wall faded through the player's mask or dissolved by the cursor peek shows the intended floor instead of blank floor squares, with no floor tiles needed (at `a84701f`) |
| [critter-sleep.md](critter-sleep.md) | A saved sleeping state for non-player critters, set and read by two new mod script words: lying pose, lying on furniture, no perception, waking rules, to-hit and steal bonuses, talk left to the script, replay checks (at `132c0b0`) |
| [mod-script-gaps-2b7.md](mod-script-gaps-2b7.md) | Five mod-scripting gaps: run the map-update scripts now, heal a crippled limb, a per-quest Pip-Boy log, objective markers on the town and world maps, and the scale of large `fight` battles (at `132c0b0`) |
| [mod-audio-chains-and-mp3.md](mod-audio-chains-and-mp3.md) | Chained Ogg Vorbis files (several clips as one sound) and MP3 beside an `.acm` name, pure Rust for `wasm32`; audio inside videos not asked (at `4fd9999`) |

Landed in the engine and removed from this folder: the camera follow
setting and the elevation-change fix for carried objects (the engine's
Wave 1, revision `2e632c2`).

Until a writer lands upstream, this repository's own adapter in
`crates/emit` (behind the `FormatWriters` trait) produces the same bytes;
the synthetic FRM, LST, MSG and GAM vectors in the briefs are checked
against it by a brief-vector test in that crate.
