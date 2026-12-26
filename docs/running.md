# Running mojave-foundry

Status, commands, slice keys and build notes. The overview is in the
[README](../README.md).

## Status

| Milestone | Scope | State |
|---|---|---|
| M0 | Workspace, policies, contracts | done |
| M1 | Extract to MIR: archives, plugins, static meshes, textures, report | done, verified on a real install of each game |
| M2 | Sprite foundry and Fallout 2 emission adapters | done, verified on a real install |
| M3 | Goodsprings exterior as a native Fallout 2 map | done; loads, draws and walks in the engine headless, exits work both ways; see the handoff for what it found |
| M4 | Skinned characters, faces, ragdoll deaths | first wave done: townsfolk stand and idle on the map, posed from the game's skeleton and animations; no faces, creatures or death art yet |
| Phase B | Items, loot, sides; layers of linked maps, interior storeys, exterior levels | done on Fallout 3 and New Vegas; the Super-Duper Mart, Megaton, Springvale and Goodsprings layers load, link both ways and cross their stairs in the engine; see handoff section 11 |
| M5 | Script transpiler and the Goodsprings quests | not started |

## Running

```
mojave-convert all --game-dir <Fallout 3 or New Vegas install> --f2 <Fallout 2 install> --out <directory outside git>
mojave-convert all --fo3 <Fallout 3 install> --f2 <Fallout 2 install> --out <dir>      # the same, game fixed
mojave-convert all --fnv <New Vegas install> --f2 <Fallout 2 install> --out <dir>      # as before
```

### Which game

One pipeline converts both games. `--game-dir` takes either install (or
its `Data` directory) and reads the game from the master plugin `Data`
holds (`Fallout3.esm` or `FalloutNV.esm`), confirmed by that plugin's
header version (0.94 for Fallout 3, 1.34 for New Vegas). `--game fo3|fnv`
names the game instead; `--fo3 <dir>` and `--fnv <dir>` are `--game-dir`
with the game fixed. Without `--slice` a run converts the game's built-in
slice: `goodsprings` for New Vegas, `springvale` for Fallout 3. A slice
file may say `game = "fo3"` or `"fnv"`; without it its game is the one
whose master its `plugins` list starts with. Any two of these that
disagree (a Fallout 3 install under `--fnv`, a New Vegas slice with
`--fo3`, `game = "fnv"` with `plugins = ["Fallout3.esm"]`, a master whose
header is the other game's) stop the run before extract with a message
naming both. The game is recorded in `mir/manifest.json` and `report.md`,
in `map-report.md` (its second line) and in `map-features.json` (`game`).
From Fallout 3 on it is part of the sprite and map stages' cache keys;
New Vegas keys are unchanged.

The map stage starts the slicer from a per-game pattern profile
(`mojave_convert::map::slicer_defaults`): New Vegas's is the slicer's
default (Mojave patterns, byte-identical), Fallout 3's drops the `nv`
name prefix, puts rubble and canyon pieces in relief, flattens litter and
puddles, keeps elevated highways and overpasses upright, and draws dead
trees and stumps as single sprites.

Stages are also subcommands of their own: `extract`, `sprites`,
`critters`, `map`, `gallery`. Every stage skips work whose inputs have not changed. Two
more subcommands read a run's output: `estimate` and `shots` (below), and
`contact` lays any PNG files out on one labelled page
(`mojave-convert contact --out page.png --columns 4 Label=a.png b.png`). Under
`--out`:

| Path | What |
|---|---|
| `mir/` | the intermediate directory, with `report.md` |
| `sprites/` | one palettized FRM per prop mesh |
| `critters/` | one sprite set per human appearance: stand, walk, placeholders |
| `gallery/` | contact sheets and a composite preview of the map |
| `mods/mojave/` | the mod layer: maps, art, prototypes, lists, `vault-mod.toml` |
| `map-report.md` | the interior (on an interior slice), art budget and lists, budget ladder, landmark pieces, ground, open hexes, walkability, entrance, components, passages, islands, exits |
| `map-features.json` | the map's largest landmarks and buildings (on an interior demo also the room and its people), for `shots --auto` |
| `map-placements.json` | the placement index the map stage writes beside `map-report.md` (not inside the layer): every placed critter, door, container, item and terminal with its map, elevation, hex, object id and PID as written, and the references of the maps' cells that were left off, each with the stage's reason; the map stage reuses its output only when this file is present; `sim` reads it |
| `cache/` | the map stage's keys (`map.key`, `maps/<stem>.key`) and, unless `--cache-dir` says otherwise, its render, ground and preview store |
| `timings.txt` | what each stage and step took, with cache counts; written by `extract`, `sprites`, `critters`, `map`, `all`, `estimate`, `gallery` and `sim`, each replacing the last (no times reach any converted file) |
| `sim-report.md` | the `sim` stage's counts and cache key (below) |
| `shots/` | engine screenshots, `index.json`, `contact.png` (from `shots`) |

`--timings` prints what each step took, with the cache counts (hits, misses,
damaged entries rebuilt, entries written); the same table is always written
to `<out>/timings.txt` (by the stage commands: `extract`, `sprites`,
`critters`, `map`, `all`, `estimate`, `gallery` and `sim`). `--cache-dir <dir>` moves the map stage's render,
ground and preview store (default `<out>/cache`), so that several `--out`
directories can share one; the stage keys stay in each `<out>/cache`.
Deleting the store is always safe, and nothing is ever evicted. A changed
slice key, declutter threshold, builder option or rebalance value redoes
only the renders and grounds it touches, plus the cheap steps after them
(pruning, cutting, the builder, the write); a run whose inputs have not
changed skips the stage as before. The design is in `docs/contracts.md`
section 2.

`--slice` takes a built-in name (`goodsprings`, `springvale`) or a TOML file; `--config`
takes a calibration TOML (`docs/contracts.md`, section 4); `--backend gpu`
renders through `wgpu` instead of the CPU reference path. `mojave-convert
probe` runs read-only checks of the parsers against real files, and `probe
walk` reports what a walker can reach on a built map. `probe esm <plugin>`
prints the plugin's game and every typed decoder's tally (both tables);
`--cells <text>` breaks the placed references of the cells whose editor id
contains the text down by the record type of their base:

```
mojave-convert probe esm "<Fallout 3>/Data/Fallout3.esm" --cells superdupermart
```

### Demonstration maps

`slices/` holds slice files (cell ranges and a map centre, no game data)
for four dense areas: `strip.toml`, `primm.toml`, `helios.toml` and
`nellis.toml`. What the second conversion of all four showed, with
numbers and the open defects, is in `docs/handoff-pass-1.md` section 9. They are meant for **standalone mode**:

```
mojave-convert all --standalone --slice slices/helios.toml --fnv <New Vegas> --f2 <Fallout 2> --out <dir>
```

`--standalone` (on `map` and `all`) makes the layer replace Fallout 2's
wall and floor-tile lists instead of extending them, so the map gets about
4,090 entries of each instead of about 2,400 walls and under 1,000 tiles
in a stock install. Stock
Fallout 2 maps draw the wrong walls and floors while such a layer is
mounted; use it for demonstrations only. A standalone run also leaves
every hex the game's navmesh lets an actor stand on open inside a
building's bounding footprint (a run without the flag does so only near
doors, to save wall entries), so porches, arcades and the ground between
close buildings stay walkable, and it takes in buildings that stand
outside the window but reach into it. Without the flag nothing changes.

Before the long run, `estimate` gives the art budget's pre-check in under a
second, after `extract`: per list the demand against the free entries, the
largest contributors, landmarks, and references by class. It renders
nothing.

```
mojave-convert estimate --standalone --slice slices/helios.toml --fnv <New Vegas> --f2 <Fallout 2> --out <dir>
```

`shots` has the engine itself take screenshots of a converted map,
headless, through its replay mode. It walks the player from the entry to
each viewpoint in hops of 15 steps (fewer when a hop would leave the
frame) along a route of the written map. By default it captures the
**classic** frame: the engine's enhanced view on a 640x480 surface at zoom
1.0, 640x380 pixels of map without the interface bar, from a camera that
stands still and is re-centred only when the next hop would leave its
inner box (`--margin`, 0.15 of each side). `--wide` adds the 1920x1080
widescreen view at the wide zoom; `--game-view` the 640x480 game view with
its interface, which the engine re-centres on the player at every step;
`--follow-camera` lets the camera follow the player (alone, it captures
the game view and the wide view, as `shots` did before); `--dest` writes
elsewhere. `walkthrough` records one walk (`--through HEX...`, or
`--scene`) as frames and an animated GIF.

```
mojave-convert shots --engine <vault-platform binary> --f2 <Fallout 2> --out <dir> --auto 4 --classic --wide
mojave-convert shots --engine <vault-platform binary> --f2 <Fallout 2> --out <dir> --at 20100 --at 18342
```

`--auto N` picks up to N viewpoints: the entry, then the reachable hexes
nearest the map's four largest landmarks, then its other largest
landmarks and buildings (`map-features.json`, written by the map stage),
at least 30 steps apart and each model once before any model twice. `--at` adds a hex of
your own; an unreachable one is replaced by the nearest reachable hex.
Output goes to `<dir>/shots/`: `<map>-NN-classic.png`, `<map>-NN-wide.png` and `<map>-NN-game.png` (the views asked for),
`index.json` (hex, view, file, and whether the player arrived, judged by
comparing frames since the engine reports no position), `contact.png`, and
the replay logs and engine logs in `work/`.

### Fallout 3 slices

`slices/fo3/` holds the Fallout 3 slices, each with `game = "fo3"` and
`plugins = ["Fallout3.esm"]`: `springvale.toml` (the built-in default),
`megaton.toml` (the town, in its own worldspace `MegatonWorld`),
`super-duper-mart-exterior.toml`, and two rooms, `super-duper-mart.toml`
and `megaton-saloon.toml` (Moriarty's Saloon, cut at 120). What their
first conversion showed is in `docs/handoff-pass-1.md` section 11. All five say `loot = true` and
`animations = "combat"` (items, loot, sides; people drawn with their
fights and the weapon they carry); the two rooms also say
`[declutter] profile = "readable"`, and the Super-Duper Mart
`footprints = true` (Moriarty's keeps them off: with them its bar closes
the way to the back). What the Phase B conversion of the two rooms showed
is at the end of handoff section 11.

```
mojave-convert all --standalone --fo3 <Fallout 3> --f2 <Fallout 2> --slice slices/fo3/super-duper-mart.toml --jobs 2 --out <dir>
```

Beside them, three layer files build several of these into one layer
("Layers" below): `super-duper-mart.layer.toml` (the car park and the
two-storey store), `megaton.layer.toml` (the town on three elevations,
Moriarty's, Craterside Supply, the clinic) and `springvale.layer.toml`
(the town and the bandit house); `slices/goodsprings-linked.layer.toml` is
New Vegas's (Goodsprings and the Prospector Saloon).

The decluttered saloon against the plain one (two runs, then one page of
their map previews and the same viewpoints in the engine):

```
mojave-convert all --standalone --slice slices/saloon.toml --fnv <New Vegas> --f2 <Fallout 2> --out <plain>
mojave-convert all --standalone --declutter readable --slice slices/saloon.toml --fnv <New Vegas> --f2 <Fallout 2> --out <readable>
mojave-convert before-after --before <plain> --after <readable> --out saloon-pairs.png
mojave-convert shots --engine <vault-platform> --f2 <Fallout 2> --out <readable> --at <hex> --at <hex> --classic
```

### Interior demo rooms

An interior slice builds one interior cell (of either game) as a standalone,
walkable demo map with its people standing in it: its own layer and its
own `--out`, one storey, doors drawn but leading nowhere, no interior
lighting, no creatures. `slices/` has four New Vegas rooms: `saloon.toml` (the Prospector
Saloon, built and checked), `vikki-vance.toml`, `ultra-luxe.toml` and
`tops.toml`; `slices/fo3/` two Fallout 3 ones. They always need `--standalone`:

```
mojave-convert all --standalone --slice slices/saloon.toml --jobs 3 --fnv <New Vegas> --f2 <Fallout 2> --out <dir>
mojave-convert shots --engine <vault-platform binary> --f2 <Fallout 2> --out <dir> --auto 8
mojave-convert probe walk <dir>/mods/mojave saloon.map --hop 15
```

The slice keeps `worldspace`, `x` and `y` (the exterior cells whose doors
lead to the room, so extract reaches it; `interior_depth` at least 1) and
adds:

| Key | Default | What |
|---|---|---|
| `interior` | (none: an exterior slice) | the cell's editor id |
| `floor_z` | the largest navmesh storey's floor | the floor height, room coordinates |
| `map_center` | that floor's navmesh centre | the window centre, room coordinates |
| `entrance` | the room's first teleport door (lowest form key) | `[x, y]` the player starts nearest |
| `place_disabled` | `false` | also place people the data starts disabled |
| `clamp_levels` | `false` | people off the floor level stand on the nearest walkable hex instead of being left out |
| `cut_height` | 210 | the ceiling cut above the floor (the saloon uses 150) |
| `floor_band` | `[-16, 32]` | heights above the floor baked into floor tiles |
| `hang_clearance` | 160 | a reference reaching over the cut whose lowest point is higher hangs and is left out |
| `walk_band` | `[-40, 100]` | heights around the floor whose navmesh is walkable |

`map-report.md` then opens with `## Interior` (the floor and storeys, the
cut, the floor bake, the doors not converted, and every person placed or
left out with the reason), and `map-features.json` names the room and
ranks its people, so `shots --auto` aims at the entrance, then at each
person (named people first), then at the largest walls; the automatic
viewpoints may lie 5 steps apart (`--spread`), and the wide view is
captured at zoom 0.75 (`--wide-zoom`). A person whose actor has fewer than
1 hit point is left out as dead in the data.

### Declutter and tone

A slice's `[declutter]` and `[tone]` tables drive the slicer's declutter
and readability pass (`map_slicer::DeclutterProfile`): protection of
interactive and quest-referenced things, clutter, pile and decal pruning,
overhang pruning and a lower shell cut indoors, the foreground cutaway,
class tones and outlines. It is off by default for both games, so every
existing slice keeps its bytes; `profile = "readable"` in the table, or
`--declutter readable` on `map`, `all` and `estimate` (which wins over the
slice), turns it on from the game's readable preset
(`mojave_convert::declutter::readable_for`; Fallout 3 adds its paper and
litter heaps and its shopping carts, wire meshes that read as scribbles,
to the clutter patterns). With it on, the references that
quests, scripts, conditions, links, enable parents and packages point at
(`mir::Records::referenced_refs`) are protected, and they, every
reference of a protected kind (items count even with `protect_items = false`) and every teleport door are handed to the
builder as interactive (`BuildOptions::interactive`: never a flat floor
piece). Every key below overrides one setting of the preset; any of them
with the pass off is an error.

| `[declutter]` key | Readable default | What |
|---|---|---|
| `profile` | `off` | `off` or `readable` |
| `protect_items` | `true` | `false` takes the item kinds (bottles, cans, glasses, ammunition, junk) off the protected kinds, so the clutter rules may drop small ones |
| `protected_kinds` | containers, doors, terminals, activators, items | replaces the list |
| `protect_referenced` | `true` | protect the quest and script references |
| `clutter`, `clutter_max_volume`, `clutter_max_hexes`, `clutter_max_height`, `clutter_patterns` | on, 15,000, 0.5, 36, papers and debris | the micro-clutter rule; `clutter_patterns` adds to the patterns |
| `density` | on | thinning of dense piles |
| `decals`, `decal_fade` | `fade`, 0.25 | `keep`, `drop` or `fade` at that opacity |
| `overhang`, `overhang_clearance` | on, 80 | beams, ducts and fixtures that high above the floor, indoors |
| `shell_cut`, `shell_cut_height` | on, 120 | the lower cut of room shells, indoors |
| `cutaway`, `kerb_height`, `cutaway_exteriors` | on, 35, `false` | the foreground cutaway; outdoors only when asked |
| `outline`, `outline_factor` | on, 0.45 | the dark outline of interactive sprites |
| `measure_baseline` | `true` | also measure the window without the pass |
| `prune_misc`, `prune_misc_max_value`, `prune_misc_max_weight` | on, 1, 1 | prune decorative miscellaneous items (`MISC`) worth at most that many caps and weighing at most that much; only in the readable profile |

A miscellaneous item is pruned as decorative (skip reason "decorative
item", counted in `## Declutter`) only when nothing marks it as part of the
game: it is unreferenced (`referenced_refs`), not persistent, has no editor
id and no linked reference, and its base has no script, and its base is
within both thresholds. Weapons, ammunition, aid, keys, armour, notes, books
and every `MISC` above the thresholds stay protected by kind;
`prune_misc = false` turns the rule off.

`[tone.floor]`, `[tone.props]` and `[tone.figures]` take `gain`, `gamma`,
`saturation` and `contrast` over the preset's curves. The slicer tones the
baked floor and overlays (floor) and every upright render (props); the
terrain outside does not take the floor tone yet, nor do the critter
sprites the figures tone. `map-report.md` gains `## Declutter` (the
profile and its source, pruned by rule, kept and pruned by kind, protected
by reason, the cutaway, the floor before and after) and `## Readability`
(`BuildReport::readability_summary`, written on every run).

### Loot, sides and the rebalance tables

`loot = true` in a slice, or `--loot on` (on `map`, `all`, `estimate`;
`--loot off` wins over the slice), gives the map real items: one item
prototype per weapon, armour, ammunition, aid item, key and other item
the window places, its containers hold or its people carry, each with its
record's name, a short generated description, a ground sprite and an
inventory icon; containers filled (leveled lists drawn once per
container), locked containers and doors, keys; and its people armed,
armoured and on a side. Off (the default for every slice that does not
say so), nothing changes. The Fallout 3 slices have it on.

```
mojave-convert all --standalone --fo3 <Fallout 3> --f2 <Fallout 2> --slice slices/fo3/super-duper-mart.toml --jobs 2 --out <dir>
mojave-convert map --standalone --loot on --rebalance my-tables.toml ...
```

The figures come from the rebalance tables: `rebalance/fo3.toml` and
`rebalance/fnv.toml`, full copies of the built-in defaults with a header
saying how to tune. A run reads `--rebalance <file>`, else
`rebalance/<game>.toml` beside the slice file or in a directory above it
(the working directory for a built-in slice), else the built-in tables;
a file only needs the keys it changes. Besides `emit`'s tables (damage,
action points, ranges, armour, ammunition, aid, fighters, weapon classes,
calibres, skills) the file has the converter's own:

| Table | What |
|---|---|
| `[convert.weapons]` | `by_animation`: a weapon record's animation type to its class; `energy_skill`; `[[convert.weapons.rules]]` refine by editor-id pattern, animation type and skill (knives, swords and axes are blades, spears, shotguns, SMGs, flamers; plasma, electric, pulse and explosive damage) |
| `[convert.hostility]` | `player_faction`, `hostile_aggression` (2), `enemy_aggression` (1), `hostile_patterns` (used only when an actor has no AI data), `friendly_patterns`, `hostile_team` (66), `hostile_packet` ("Merc Raider") and `hostile_packet_number` (136), `friendly_team` and `friendly_packet` (empty: the builder's defaults) |
| `[convert.loot]` | `level` (1: the player level leveled lists are drawn at), `max_carried` (12), `max_contents` (24) |
| `[[convert.levels]]` | none by default. The level an area's people and creatures are met at (contracts 14.59): `area` (its name in the world plan or a map's stem, `*` allowed; the first row that fits counts), `level` (1), `goods` (false: outfit, items and weapon stay at level 1), `zone_up_to` (0: the encounter zone does not count) |

A person is hostile when its AI data (after its templates) says very
aggressive or frenzied, unless one of its factions and the player's are
friends; or aggressive with a faction that is the player's enemy. Hostile
people share the hostile team and AI packet; the rest stay on the
builder's peaceful team. Fallout 2 critters attack the player only when
attacked (or scripted); in the engine's autoplay the bot attacks every
unscripted critter of another team.

`map-report.md` gains `## Loot` (item prototypes by kind, containers
filled, locks, keys, people with their side, the reason, packet, team,
weapon, armour and kit, and every item with its figures) and
`## Furniture`; `## Characters` gives each sprite set's files and bytes
and the `critters.lst` rows used. `gallery/items-NN.png` shows every
item's ground sprite with its inventory icon. `footprints = true` in a
slice blocks the hexes under furniture (tables, counters, shelves,
freezers) found by the slicer.

### Layers: several maps, storeys and levels

A **layer file** (`<name>.layer.toml`, given to `--slice`) builds several
slices into one layer and one `--out`: an exterior and the interiors its
doors lead to, the doors linked both ways (an exit grid on each side
arriving on a walkable hex beside the partner door), doors leading outside
the build keeping their stub maps, one art budget for the whole layer.

```toml
name = "super-duper-mart"     # the layer; the report's title
start = "sdmart"              # the start map's stem (default: the first map)
with_interiors = false        # also every interior the exterior's doors lead to
close_unreached = true        # default; false keeps every walkable component, reached or not
presence_copies = false       # default; true: a hidden copy of a named actor on each map its packages lead to

[all_maps]                    # slice keys laid over every map's slice
loot = true
wire = true
[all_maps.declutter]
profile = "readable"

[[maps]]
slice = "super-duper-mart-exterior.toml"   # relative to the layer file, or a built-in name
map = "sdmart"                              # any slice key: overrides the file's

[[maps]]
slice = "super-duper-mart.toml"
map = "sdmartin"
storeys = "auto"

[[maps]]
interior = "MegatonClinic"    # no slice file: the first exterior's keys, as an interior

[sim_options]                 # the sim stage's build options (transpile::ir::SimConfig)
team_factions = ["MegatonResidentFaction"]   # each listed faction: one team of all its members
```

`[sim_options]` (2026-11-26) sets the simulation stage's options in the
layer file: `team_factions` (faction editor ids; each forms one team of all
its members, checked in order before the default rule of the most-related
faction; default none), `quest_depth` (default 1), `sfall` and
`hello_barks` (the ambient lines as floating text, contracts 14.28;
default true). An unknown key or a wrong type is refused
when the layer file is read. The map stage writes the table to
`<out>/sim-options.toml` on every run (and removes that file when the
layer has none), where the `sim` stage reads it; the table is not part of
the map stage's key, so changing it rebuilds no map. Put it last in the
file, or before another table header: it runs to the next `[...]` line.
Slice files that are not layers have no `[sim_options]`.

`close_unreached` (on by default, in a layer file and on a one-map build;
`close_unreached = false` in the layer file, or in a slice for a one-map
build, turns it off) closes every walkable component that no walk from the
start map's entrance reaches through the layer's links (stepping on an exit
grid goes on from its arrival hex): the hexes become not walkable, no
entrance or arrival stands on them, and each is listed as "closed as
unreached". A component a person would stand on is kept: it is judged from
each critter's own source position before anything is closed, and an
isolated deck or island that holds a placed person stays walkable and is
listed as an "occupied perch" (size, a representative hex, who stands
there, for example "occupied perch: 49 hexes at hex H, holds Stockholm
(not reached from the start)"). A person is never dropped by closing: each
elevation says "critters lost to closing: none" (the build lists any it
would lose). The reach is reported either way. Link hexes keep their
keep-clear rule on a perch as anywhere else.

`presence_copies = true` is a layer file key, not a slice key (spec 7.6): a
named actor whose AI packages take it to another map of the layer gets one
hidden copy there, on the walkable hex nearest the package's location, marked
`presence_of` in the placement index (its reference is `<original>@<map stem>`).
A package location is understood when it is a reference, a cell of a map of the
layer, or the actor's linked reference. It is off by default, and it is part of
the layer's cache key. `enable_groups` also works inside a layer (as an
`[all_maps]` key or a map's own). All three change the written maps only when
set; with them off the output is byte for byte what it was.

The trigger volumes (a primitive on an activator) and the key items of locks
are written to `map-placements.json` (`docs/contracts.md` 11.2) whenever the
map stage runs: each trigger with its hex, shape and a covering hex radius, and
each lock with `key_pid` when the layer holds the key's prototype. That needs
a MIR of schema 3; an older extract directory is rebuilt by the next run.

Every map must be of one game, one plugin list and one worldspace: extract,
sprites and critters run once over their union (the union of the cell
ranges, the deepest `interior_depth`; above the minimal animation level the
critter stage renders only the people the maps place). Map stems must be
distinct (`map` names one; an exterior's stub maps take its first four
letters, so two exteriors need different heads). An interior of a layer
splits its storeys unless it says `storeys = "one"`, and needs no
`--standalone` of its own (the layer's lists are shared; the layers checked
in are run standalone). `--with-interiors` on `map`, `all` and `estimate`
turns an exterior slice into such a layer: every interior its doors (in the
window) lead to, each with the exterior's keys, `place_disabled = true`,
`storeys = "auto"` and a stem from its editor id (`MegatonClinic` in
`MegatonWorld` is `clinic`).

| Slice key | Default | What |
|---|---|---|
| `map` | the name's first eight characters | the map file stem |
| `storeys` | `one` (`auto` in a layer) | interior: every storey of the navmesh its own elevation (`map_builder::storeys::split_storeys`; navmesh floors within one band of a larger floor's height are one storey; the three largest storeys are kept), the stairs and ramps between them paired exit grids |
| `storey_floors` | the three largest | interior, with `storeys = "auto"`: which storeys (0 the lowest) become elevations 0, 1, 2, in order |
| `levels` | `one` | exterior: `auto` splits the navmesh into levels that never lie over one another (`map_builder::levels::split_levels`), up to three elevations, ramps between them paired exit grids |
| `entrance` | (none) | on an exterior too: the source point `[x, y]` the entrance is sought near (`BuildOptions::entrance_near`); with `levels = "auto"` and no `entrance`, the window's first door leading to another worldspace |
| `wire` | off | wire props (shopping carts) drawn solid (`map_slicer::WireRule`); the Fallout 3 readable preset then keeps its carts |
| `navmesh_coverage` | `tolerance` | `centre` or `share:F`; `share:0.5` is recommended indoors with footprints |
| `sight` | `any` | `visible`: `## Readability` counts a figure covered only when more than a quarter of its box is under art drawn after it |
| `entrance_sight` | `any` | the entrance rule's sight |
| `navmesh_only` | off | exterior: cells without a navmesh are not walkable when the window has one elsewhere (`BuildOptions::navmesh_only`); used for the ground outside Megaton's wall |
| `vertex_color_floor` | 0 | exterior: the darkest a land vertex colour may make the ground, 0 to 1 (`TerrainOptions::vertex_color_floor`) |
| `coverage_bridges` | on | with a strict `navmesh_coverage`, joins the islands it cuts out of one floor through hexes the tolerance rule covers, at most 8 per join (`BuildOptions::coverage_bridges`) |
| `close_unreached` | on | one-map builds (a layer takes the layer file's key): close the walkable components no walk from the entrance reaches, except those a person stands on (`BuildOptions::close_unreached`) |
| `enable_groups` | off | Pass 2 (spec 8.3): a reference of an enable-parent group (a parent, or a child) that starts disabled is placed with the hidden flag instead of being left off, so a script can show it later; members follow their group's initial state, not their own flag. A member the slicer would bake into the ground or skip stays off and is listed. Hidden objects block nothing and take no part in walkability or the reach. The report gains `## Enable groups`; the placement index lists every one (`hidden`, `group`) |
| `hostile_packet` | the rebalance table's | with `loot` on: the AI packet number hostile people take, a packet of the base `ai.txt` (another number stops the stage); the placement index marks the people it applied to as `hostile` |

These keys are read on a one-map run as well, each only when present; a
slice with `storeys = "auto"` or `levels = "auto"` is built as a layer of
one map. Two exceptions are on by default: `coverage_bridges` (it acts only
under a strict `navmesh_coverage`) and `close_unreached` (above), for both
games and for one-map builds too; `= false` in a slice (or a layer file for
`close_unreached`) restores the old bytes. Because of that default,
Goodsprings differs from the baselines recorded before 2026-11-24 wherever it
had a walkable island no walk from the entrance reaches; the Prospector
Saloon (one interior component) is unchanged unless the results below say
otherwise.

**Storeys.** One slicer run and one terrain run per storey: the slicer's
interior mode at the storey's floor, its ceiling cut never above the next
storey (10 units under it), the floor bake as that elevation's ground;
people go to the storey whose band holds their height (outside every
kept band they are "on another level", or clamped with `clamp_levels`); a
door's placement is kept on the storey nearest its height only.

**Levels.** Level 0 is the exterior run of a one-level map, with only
level 0's navmesh walkable, and it still draws the whole town (the decks
above stand over the ground as on one level). A level above has no
terrain: its references (those whose highest surface at or below their
origin is on it, `LevelSplit::reference_level`; doors by
`level_of_point`) are drawn on their own origin, and the references that
carry its walking surface (the smallest placed footprint holding each of
its navmesh triangles, two or more triangles) are baked flat as its floor
(`SlicerConfig::flat_references`). The rest of an upper level is blank.

**Budget.** Every map and elevation is estimated (`map_slicer::estimate`)
and given its share of the walls, scenery and items lists in proportion
(largest remainder); interiors are sliced first, then the levels above an
exterior's ground, its ground level last, each run passing on what it
leaves unused, so the ground level's budget ladder takes the squeeze. Floor
tiles are shared in proportion to each elevation's floor (the exterior's
ground level counts 10,000 squares), smallest first, with carry-over.
`estimate` on a layer prints the table.

**Output.** `map-report.md` opens with `## Layer`: the maps (number,
elevations, entrance, walkable hexes and people per elevation, links,
stubs), every link with its destination and whether it leads back, the
`verify_links` result, the stubs, the budget per map and elevation (demand,
share, use, tiles); then each map with its storeys or levels and per
elevation its reach, slicer, ground and open-hex sections. Features are in
`features/<stem>.json` per map and `map-features.json` for the start map;
previews `gallery/map-<stem>.png` and `map-<stem>-e<N>.png`. `shots
--map <file>` and `walkthrough --map <file>` read that map's features;
`probe walk <layer> <map> --elevation N` walks any elevation (from the
stairs' first arrival when it is not the entrance's). A `walkthrough
--through` hex that is an exit grid ends that leg on the grid: the walk
goes on from its arrival hex on the grid's map and elevation, the camera
re-centred.

```
mojave-convert all --standalone --fo3 <Fallout 3> --f2 <Fallout 2> --slice slices/fo3/super-duper-mart.layer.toml --jobs 4 --out <dir>
mojave-convert all --standalone --fo3 <Fallout 3> --f2 <Fallout 2> --slice slices/fo3/megaton.layer.toml --jobs 4 --out <dir>
mojave-convert all --standalone --fo3 <Fallout 3> --f2 <Fallout 2> --slice slices/fo3/springvale.layer.toml --jobs 4 --out <dir>
mojave-convert all --standalone --fnv <New Vegas> --f2 <Fallout 2> --slice slices/goodsprings-linked.layer.toml --jobs 4 --out <dir>
mojave-convert all --standalone --with-interiors --fo3 <Fallout 3> --f2 <Fallout 2> --slice slices/fo3/springvale.toml --out <dir>
scripts/layer-check.sh <vault-platform> <Fallout 2> <dir> 4000 <mojave-convert>
```

`scripts/layer-check.sh` loads every map headless, walks every elevation
(`probe walk`), and runs a 2,000-tick autoplay and a 4,000-tick
`--chaos-doors-c4` autoplay from the start map; the summary is
`<dir>/engine-check/summary.txt`.

Each elevation's section of the report carries, besides its components,
passages and islands left:

- `reached from the layer's start through links: R of N`: the walkable hexes
  a walk from the start map's entrance reaches (stepping on an exit grid
  continues from its arrival hex), of the elevation's planned walkable
  hexes, with the share;
- `island <size> hexes at <hex>: ...`: each walkable component other than
  the main one, saying whether the ground joins it to the main component
  ("the ground joins it to the main component", with `in the way:` the hexes
  that are not walkable on the shortest way and what keeps them so: a wall
  strip, scenery, a footprint, relief), or keeps it apart ("the ground keeps
  it apart", or "... under this coverage rule, the tolerance rule would join
  it"), whether it is "reached through links" or "NOT reached through
  links", and what it holds (grids, arrivals, critters);
- `closed as unreached: <size> hexes at <hex>, holding ...`, with
  `close_unreached`;
- `occupied perch: <size> hexes at hex <hex>, holds <names> (not reached
  from the start)`: an unreached component kept walkable because a person
  stands there; `critters lost to closing: none` (or the names) after it;
  a one-map build prints the same lines, with the reached count, under
  `## Reach`;
- `moved off link hexes: N`, a line of the map's `## Notes` (prefixed
  `elevation <e>: ` above elevation 0): the ground items and containers the
  builder moved off the exit grids of links (below).

**Ground loot and exit grids.** Links between elevations and maps are
walk-over exit grids, so a bot that collects items first steps onto a grid
lying under an item and is carried away. In a layer with links, no ground
item, no container that does not block its hex and no critter's standing hex
is on an exit grid hex of a link (a door's grids or a stair's), on a link's
arrival hex, or within one hex of a stair's grid hex
(`map_builder::clearance::STAIRS_KEEP_CLEAR_RADIUS`; a door keeps only its
grid hexes and arrival hexes, `DOOR_KEEP_CLEAR_RADIUS` 0, since door mats
legitimately have clutter nearby). An item placed there moves to the nearest
free walkable hex outside that set, in the same walkable component when it
has room, ties to the lowest hex; critters are placed clear of it. A
container that blocks its hex stays (it cannot stand on a grid, which is
walkable). A map without links is written as before. `verify_clearance`
checks the written maps and fails the build otherwise.

**Known limits.** Stairs are walk-over exit grids, not stair objects: a
walker steps onto the grid and the map reloads on the other elevation. A
building's far side is drawn under its roof, so a walker behind a tall
building is seen through the engine's see-through circle (not standing on
the roof). Upper exterior levels draw over black: an elevation above 0 has
floor only under its decks.

### Critter stage options

| Flag (on `critters`, `all`) | Slice key | Default | What |
|---|---|---|---|
| `--animations minimal\|combat\|full` | `animations` | `minimal` | a stand, a walk and stills (the first wave's bytes); combat adds every unarmed animation the source has and the armed set of the weapon carried; full adds pistol and rifle sets for everyone |
| `--deaths ragdoll\|game` | `deaths` | `ragdoll` | falls and corpses from the physics sampler, or the game's knock-downs |
| `--stride exact\|matched\|whole_hexes` | `stride` | `exact` | walk travel against the grid |
| `--figure-look default\|readable` | `figure_look` | `readable` with the readable declutter profile and an animation level above `minimal`, else `default` | the readable look: a dark 1-pixel rim and the figures tone; `[tone.figures]` is laid over it; `default` (or `--figure-look default`) turns it off |
| `--only <editor id>` | | all | render only these actors |

A figure look needs `combat` or `full`; the readable declutter profile turns
it on there unless the slice or the flag says `default`. The Fallout 3 slices say
`animations = "combat"`; the New Vegas ones keep `minimal`, so their
layers stay byte-identical. A combat set is about 3.5 to 4.6 MB and 21 to
24 animation files of six directions. `--rebalance` is on every
subcommand: it classifies the weapons the critter stage draws in hand.

### Engine checks of a fight

`replay-frames` films a recorded engine run (an autoplay bundle's
`inputs.jsonl`) by replaying growing prefixes of it, keeping the last
frame of each, and writes the frames, a contact page and a GIF; `before-after`
pairs two runs' map previews on one page.

```
E=target/engine-head/target/release/vault-platform
$E --autoplay-headless --game-profile fallout2 --master-dat $F2/master.dat --critter-dat $F2/critter.dat \
   --mod-list load_order.toml --preview-map maps/super-du.map --ticks 4000 --chaos-doors-c4 --autoplay-output engine-check/chaos
mojave-convert replay-frames --engine $E --f2 $F2 --out <dir> --log <dir>/engine-check/autoplay/inputs.jsonl --from 300 --every 30
mojave-convert before-after --before <dir without the pass> --after <dir with it> --out pairs.png
```

To play a converted map in a `vault-engine` build, as a real new game:

```
scripts/play.sh <vault-platform binary> <Fallout 2 install> <the --out directory> [map]
```

`play.sh` starts the engine's normal game flow (`--game`, the `fallout2`
profile, the enhanced preset, the converter's layer mounted over the install)
so the Fallout 2 new-game state is installed: the Pip-Boy shows the layer's
`quests.txt` and `holodisk.txt`, and the player's own script has its
local-variable slice. Plain `--preview-map` never installs that state, which
is why the old launch showed the Fallout 1 quest tables and three "LVAR ...
outside the script's slice" diagnostics at the start.

Controls, in order: any key skips each of the two start movies (the second is
the intro); on the main menu press `N` (New Game); on the character screen
Left and Right choose a premade character and `T` takes it; any key skips the
hand-off movie; the game then starts on `[map]` (a map of the layer, with or
without `.map`; default: the first map the layer registers). In play `Alt+F`
cycles the game speed and `Alt+V` the viewport. Saves go to
`<out>/saves`.

How the start map is chosen: the engine's own `StartingMap` key (the engine's
startup spec, a `[Misc]` key of a `ddraw.ini`), which it reads only under sfall
mode. The script therefore passes `--sfall` and writes a one-file layer,
`<out>/mods/play-start` (a manifest and that `ddraw.ini`), after the
converter's in `<out>/load_order.toml`. The converter's own layer is not
touched. Sfall mode is on for the session; the converter's programs use plain
Fallout 2 words only, and none of `0x8156..=0x8183` (the words sfall mode
replaces there, `inven_cmds` among them), so nothing in them depends on it.

`--preview` (anywhere after the out directory) gives the old launch: the map as
a plain preview, the player on it at once, no menus, no sfall mode and no
new-game state. `scripts/layer-check.sh` keeps using a short headless bot run
for each map load: the bot's session setup installs the new-game state as
well, which a replay does not.

### Sim

```
mojave-convert sim --out <dir>
```

Exit status: a build error (the lowering returns an error, or a step panics)
is written into `sim-report.md` under "Build errors" as before, and now also
printed to stderr as `build error: ...` lines, and the command exits non-zero
(`all` does the same when it runs the sim stage, after its other output).
`--report-only` follows the same rule. A run whose only problems are counted
fallbacks is a success. A failed run leaves no cache key, so the next run tries
again.

Options (2026-11-26): the stage builds with the layer file's
`[sim_options]` (from `<out>/sim-options.toml`, "Layers" above), and a
`--config <foundry.toml>` file's `[sim]` table is laid over it key by key:
a key that `[sim]` sets to a value other than its default wins, so
`[sim]\nquest_depth = 2` keeps the layer's `team_factions`. A `[sim]` key
set to its default value does not override the layer's. Both tables are
read straight into `transpile::ir::SimConfig`, so every field that type has
can be set in either; the options the build used are in the report's
`## Cache key` table (`sim options`).

`sim` reads an already-built `--out` directory: the MIR (`mir/`), the layer
(`mods/mojave`) and the placement index `map-placements.json`, which the map
stage writes beside `map-report.md` (not inside the layer). It needs no game
install, renders nothing, slices and builds no map, and changes no file of
the layer. It checks that the three belong together (the same game, every
indexed map registered in the layer's manifest), counts what the source has
for the placed references (scripts, packages, dialogue infos, topics and
quests, terminals and notes, and how many placed critters and objects have a
script, packages or dialogue), prints those counts and the stage cache key
(`sim-1:` and a hash of the game, slice, plugins, MIR rows, base files, the
map stage's key from `<out>/cache/map.key`, every map's bytes and the index), and writes `sim-report.md` beside
`map-report.md` (no time, host or path: a second run on the same output is
byte-identical). `--timings` prints what the stage took (the table is always written to
`<out>/timings.txt`). On the real Super-Duper Mart layer the stage reads the
index in about a quarter of a second warm. A directory without
`map-placements.json` is read from its built maps instead, with a warning
(no references, bases or enable parents). No scripts are compiled yet; this
is the scaffold of Pass 2 (`docs/simulation-layer-spec.md`). The cache key
names the transpiler revision (`sim::TRANSPILER_REVISION`, bumped with every
change of the transpiler's output), the `--config` `[sim]` table, the
layer's `sim-options.toml` and the options the build used. The interfaces
are in `docs/contracts.md` section 11.

**Readers** (2026-12-03, engine pin `c35b55c`, `TRANSPILER_REVISION`
`fix5`). Terminals, message boxes with buttons and notes open as the engine's
readers (contracts 11.9):
- **Terminal:** a green-screen terminal, one reader per terminal record. A
  locked one asks for a Science check (at the required skill it passes, 4
  attempts) unless the player holds its password note.
- **Message box:** a paper-style menu whose entries are the buttons; the
  script reads the choice with `GetButtonPressed`.
- **Note:** a document with "take a copy".

The layer gets `data/readers/<id>.toml`, `text/english/game/rdr_<id>.msg`
and a `[[readers]]` row per reader. `sim-report.md` has a `## Readers`
section: the counts by kind and every text that was shortened. While a
reader is open the world does not advance. The autoplay bot of the pinned
engine has no handling for an open reader.

### Storyline audit

```
mojave-convert audit-story --fo3 <Fallout 3 dir> --out out/audit/fo3
mojave-convert audit-story --fnv <New Vegas dir> --out out/audit/fnv
```

A whole-master audit of the storyline (contracts 11.8). It reads the
game's master plugin once and needs no Fallout 2 install. It classifies, with
the transpiler's own front end and its real lowering (probed on small
synthetic modules, without and with map facts):
- every script call: every script record and every embedded result script;
- every condition term.

The classes are supported, supported given facts, fallback, dropped and
unknown. The report also gives the creature skeletons, worldspaces, interior
clusters and engine-limit totals.

It writes `storyline-audit.md` (headline, the top blockers by calls and by
quests, condition blockers, the skeletons, worldspaces, clusters, limits
and every quest) and `storyline-audit.json` (everything, per quest and per
function). Keep `--out` outside git.

The output is byte-identical across runs and `--jobs` values. A whole game
takes a few seconds on four threads (3 to 4 s here; 2,577 and 3,449 distinct probes).

### Logic-only builds and storyline tests

```
mojave-convert all --logic-only --standalone --fo3 <Fallout 3> --f2 <Fallout 2> --slice slices/fo3/megaton-hub.layer.toml --out out/<dir>
mojave-convert test-story --layer slices/fo3/megaton-hub.layer.toml --scenario scripts/story/fo3_ms11_disarm.json \
  --engine <vault-platform> --fo3 <Fallout 3> --f2 <Fallout 2> --out out/<dir> --standalone
mojave-convert test-story ... --out out/<other dir> --built out/<a rendered build>
```

`--logic-only` (on `map` and `all`, layer files only) builds every placed
person, item, door, container, terminal, exit, ladder and trigger of the
layer, and with `sim = true` every program, reader and script row, on a
blank floor with one placeholder picture per art list and one placeholder
figure for every person: nothing is rendered, sliced into art or painted.
The maps are planned as a rendered build plans them, so objects stand on the
same hexes; the walls do not block, so an arrival hex beside a door can
differ (contracts 13.1 lists what differs). A logic-only build is marked
(`logic-only.txt`, "(logic-only)" in the layer's name, its own cache keys)
and never mixes with a rendered build of the same `--out`. Times here
(Megaton, 15 maps; Rivet City, 11 maps): a new `--out` 20 s and 29 s (the
extract 8 s and 13 s of it); the map and simulation stages forced again 10 s
and 13 s; nothing changed 1.7 s and 1.5 s.

`test-story` builds the layer logic-only into `--out` (or reads the build
given with `--built`, untouched), runs the simulation stage again (unless
`--keep-sim`), writes `story-index.json` (every map, global, quest state
global and stage list, placed reference, item PID, exit grid, town map
entrance and reader of the build), plays the scenario in one headless
replay of a new game, and prints a checklist, one row per step:

```
step                                 kind                  result  detail
 9 MS11 at stage 30, its done bit set assert_quest_stage    PASS    MS11 stage 30 (GVAR 794), wanted == 30; stage 30 done bit set ...
```

It exits non-zero when a check fails. Evidence goes to
`<out>/story/<scenario>/` (the engine's log, the probe values in
`evidence.json`, the input log, the last frame). Steps drive the engine's
own autoplay agent actions (walk, use, talk, look, a dialogue option, a
reader entry, Esc, a town map entrance), debug setup (teleports, items,
globals, quest stages) and keys; a generated scripting layer reads the
state at each checkpoint (the map, globals, carried items, skills) and sets
skills (contracts 13.3 to 13.6). Scenarios in `scripts/story/` carry form
ids, editor ids, labels and numbers only. A run takes 1.5 to 3.5 s; the
three Fallout 3 scenarios there pass on logic-only builds, and the first
two on the rendered `out/wave-n1/megaton-hub`. Not available headless in the
pinned engine: message-window text, the outcome of an agent action, debug
transitions to map numbers of 65 and above (use `exit` or `town_entrance`),
stable object ids (the runner predicts them) (contracts 13.7).

Three steps check what a player meets rather than what a script reaches.
`assert_visible` passes only when the target (an original or a presence
copy of it) is on the player's map and elevation with its hidden flag
clear, which the probe reads from the engine's object record (sfall's
object words; every run uses `--sfall`): the agent can talk to a hidden
copy, a player cannot click it. `assert_area_known` reads whether a world
map area is known (`ShowMap`, `mark_area_known`). `travel_area` leaves the
map by an exit grid to the world map or the town map (clicking its
Town/World button), orders the world map's travel to the area, enters it
and takes the town map entrance, and passes when the player then stands
in the area (on the entrance's map). Areas are numbers or names of the
layer's `data/city.txt`, and with a whole-world build's `world-areas.json`
marker editor ids and form keys. On the Megaton hub,
`scripts/story/fo3_megaton_world_map.json` travels to an interior's
entrance and back in 1.7 s; in Rivet City, the `assert_visible` step of
`fo3_rivet_science_and_bannon.json` checks that the character's presence
copy in the lab has shown itself. `--built` reads a build as it is: after a
change to the lowering, run `mojave-convert sim` on it first.

### Whole-world layers

```
mojave-convert world --fo3 <Fallout 3> --f2 <Fallout 2> --world slices/world/fo3.toml \
  --out out/<dir> --logic-only --standalone --jobs 4
mojave-convert world --fnv <New Vegas> --f2 <Fallout 2> --world slices/world/fnv.toml \
  --out out/<dir> --logic-only --standalone --jobs 4
mojave-convert world ... --areas Megaton --areas "Rivet City" --areas Vault101Marker   # a subset
mojave-convert world ... --plan-only                                                  # the plan, no build
```

`world` partitions the whole world of the game into one layer, with no
hand-written layer file (contracts 14): one `[Area NN]` per map marker of
the world map's worldspace and per enclosed worldspace (test and
development worldspaces skipped), one exterior map per marker window (never
one per wilderness cell; a marker standing in another's window shares its
map but keeps its own area, entered on that map at the marker), a town-map
exit beside every exterior map's entrance (the way to the world map),
a world map with every random encounter off (a journey ends where it was
ordered),
one map per interior cell (an interior with no door out is still
registered, so that a script's `MoveTo` resolves), each area on the world
map at its true place, `ShowMap` of a marker marking its own area. An area
is a **hub** (town map first: every free interior an entrance) or **open**
(its exterior map, interiors linked by their doors), from the navmesh: the
share of its window's walk with a second walk level over it, and the
interiors at its doors. The world file (`slices/world/<game>.toml`) names
only what the data cannot: the main worldspace, the skipped worldspaces,
the start and the areas known then, and overrides (a hand-tuned layer
file's maps, stems and turn for an area, or its kind).

It writes into `--out`: `world.layer.toml` (the generated layer file, which
`all --slice` also builds), `world-plan.json` (the partition),
`world-areas.json` (every area: number, name, markers, kind, maps,
entrances with the built map, elevation and hex, world and map position;
what `test-story`'s `travel_area` and `assert_area_known` steps resolve
names against) and `world-report.md` (the counts, the limits and the
headroom, the world map, every area with its measurements, every map, and
everything left out: references outside every window by worldspace with the
quest references, named people and doors among them, skipped worldspaces,
merged markers, interiors not built, interiors without a town-map
entrance). Then, unless `--plan-only`, it builds the layer as `all` does
with the same flags, and adds the built counts (maps and stubs, scripts,
prototypes, globals, placed objects, areas and entrances) to the report.

A map the map stage cannot build (a storey or level with no walkable hex
is left out by the plan itself; a builder error that names a map, such as
"no walkable hex is left for the entrance", a failed clearance check, or an
entry hex outside the engine's view border, which the engine refuses) is
built again on one elevation (an interior's entrance mid-floor), and when
that fails too left out of the plan, the layer built again each time, at
most 40 times. Both lists are kept in `<out>/world-excluded.json` with
the errors (a later run of the same `--out` starts from them; delete the
file to try again) and listed in the report. Every check names every map
it refuses at once, so one retry takes them all. Since wave N+3B
(2026-12-04: storeys keep their doors, landings join their floor, door
grids never overlap, entrances and arrivals inside the view border, items
in a full room share a hex) both worlds build in one attempt with nothing
flattened or left out; `world-report.md`'s `## Built layer` lists every link
still written one way with why (a partner door the source starts disabled,
one with no walkable ground beside it). Times: see the wave's report.

World layers also place every usable reference as an object (activators,
scripted or script-named references, terminals, containers) whatever the
declutter table says, leave nobody off for want of room, give a scripted
door a hex to stand on, write per-hex source cells of each exterior into
`map-sim.json`, and add `mfworld.int`, a global script that makes the areas
around an exterior map known when the player arrives there
(`discovery_radius` in the world file, default 16384 units):
`scripts/story/fo3_world_discovery.json` leaves Vault 101 and travels to
Megaton, which no script marks on that path.

`--areas <filter>` (repeatable; an area's name, a marker's editor id or
form key, a worldspace's editor id; `*` and `?`) builds only the matching
areas: a door into an area left out becomes a stub map, never a dangling
map number. Its map numbers are its own (a subset is numbered from 151 as
the whole world is).

### Optional seamless overland layer (`mojave-convert overland`, 2026-12-16)

To add a contiguous `SPEC-025` seamless walking grid stacked above an
existing build, without changing `mods/mojave`:

```
mojave-convert overland --fnv <dir> --f2 <dir> --world-out <out> \
  --out <out>/mods/fnv-overland --around Goodsprings --grid 2x2 \
  --update-load-order
```

Use `--fo3 <dir>` for Fallout 3, `--grid <COLSxROWS>` (for example `4x4`)
to size the tile lattice, and `--logic-only` to leave out the Target B
ground backdrops. `--update-load-order` appends `mods/<game>-overland` to
`<world-out>/load_order.toml` after `mods/mojave` and any
`mods/<game>-hd-worldmap` layer. Contracts 14.8 has the rules.

### The source game's own weapon sounds (`mojave-convert source-sounds`)

```
mojave-convert source-sounds --game-dir <dir> --out <out>
```

writes `<out>/mods/mojave-source-sounds` from the installed game's own files
and lists it, switched off, in `<out>/load_order.toml`; `install` does the
same. Off, weapons sound like Fallout 2's; on (in the launcher's layer list, or
`enabled = true`), like the source's. Saves work with either. Contracts 14.198
has the rules.

## Building

```
cargo test --workspace
```

`vault-formats` is a git dependency pinned by revision. The pin is now
`0e86c7d` (Engine Wave 2B-9; before it `f4ca1e8`, Engine Wave 2B-8, and
`4fd9999`, Engine Waves 2B-7a and 2B-7b, 2026-12-20: sleeping critters,
map update, injury heal, quest logs, markers, `fight` at scale; before it
`132c0b0`, Engine Wave 2B-6: mod voices, positioned sounds,
the karma word, replay save and load; before it `49cf3d0`, Engine Wave
2B-5a: the `fight` command attacks only critters hostile to the player;
before it `3b6bc25`, the replay
`fight` command, which hands combat to the autoplay tactician, and
`9f44336`, the character editor word; `.cargo/config.toml.example`
names it). The commit is on GitHub, so a build with access to the engine's
repository resolves it. The scripts' engine is an export of that commit,
built with `--release` and copied to `out/wave-n3b/engine/vault-platform`.
To resolve it from a local `vault-engine` checkout instead
of the network, copy `.cargo/config.toml.example` to `.cargo/config.toml` and
set the path.

## Layout

| Crate | Role |
|---|---|
| `fnv-bsa` | BSA version 104 archive reader |
| `fnv-esm` | Plugin record walker and typed extraction |
| `nif` | Static mesh parser and glTF binary export |
| `dds` | Texture decoder |
| `mir` | The intermediate representation directory |
| `foundry-render` | Oblique parallel sprite renderer |
| `quantize` | Palette quantizer |
| `emit` | Fallout 2 file writers and the mod layer |
| `foundry-gallery` | Contact sheets |
| `map-terrain`, `map-slicer`, `map-builder` | The map pipeline |
| `mojave-convert` | The command line |
| `ragdoll`, `transpile` | Placeholders for M4 and M5 |

Shared interfaces are in `docs/contracts.md`. Requests to `vault-engine` are
in `docs/vault-engine-briefs/`.

## Gate

`scripts/gate.sh` runs the local gate in order and stops at the first failure:
`cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`, the clean-room
brief linter, and then byte-identity checks of the Goodsprings and Prospector
Saloon conversions against local baselines (`out/baseline-goodsprings-3.sha`,
`out/baseline-saloon.sha`; the file counts must match too). Give the installs
with `FNV_DIR` and `F2_DIR` (or `--fnv` and `--f2`); `GATE_BASELINES`,
`GATE_SCRATCH`, `GATE_BIN` and `GATE_JOBS` override the defaults. Without the
installs or baselines the last step prints a SKIP line and the gate still
passes, unless `GATE_REQUIRE_REAL=1`; `--fast` skips it on purpose.
`scripts/gate.sh briefs` runs only the brief linter, and
`scripts/gate.sh briefs --self-test` checks the linter itself.

## Readability dials

`[readability]` in a slice file, at the top level of a layer file, in
`[all_maps]` or a `[[maps]]` entry, or `--readability KEY=VALUE` on `map`,
`all` and `estimate` (the flag wins, key by key). Every key defaults to
today's map, byte for byte; a changed key is part of the map stage's cache
key, so a warm output directory rebuilds what it must.

| Key | Default | What |
|---|---|---|
| `world_yaw_deg` | 0 | Turns the world clockwise, seen from above, about the window's centre (an interior's `map_center`) before anything else. Quarter turns are exact. |
| `units_per_hex` | 70 | Source units per hex along the ground. A smaller value spreads the map out; figures and items keep their size. |
| `wall_z_scale` | 1 | Draws walls and building shells lower about their feet. Landmarks, doors, items and figures keep their height. |
| `fit_view_border` | false | Exterior: moves the window so the navmesh extent is centred in the engine's view border, and reports any overflow. |
| `lower_level_dim` | 0 | On a level or storey above the ground, the elevation below is shown as floor context at this brightness (0.35 is 35 %). Floor tiles only: never walkable, never an object. |
| `lower_level_desaturate` | 0 | 0 to 1: colour taken out of that context. |
| `lower_level_reach` | 12 | Context only within this many hexes of the elevation's walkable hexes. |
| `lower_level_tiles` | 256 | Most tiles one elevation's context may take. |
| `ground_calm` | 0 | 0 to 1: calms the floor and terrain tone against walls and props. Needs the readable declutter pass. |
| `foreground_kerb_narrow`, `narrow_width_hexes` | none, 3 | Camera-facing wall strips beside a walkway at most that wide are cut to this kerb, outdoors too. Needs the readable pass. |
| `mark_links`, `link_cue_strength` | false, 0.45 | Floor cues under door and stair links: amber frames for doors, grey treads for stairs. |

The engine's camera can only centre on the middle of the map: mirrored
columns 44 to 154 and rows 45 to 154 of the 200 by 200 hex grid. Ground
outside it can be walked but not centred on, and an entrance there fails
the load. `map-report.md` lists, under `## Readability dials`, what a
spread clipped and how many walkable hexes lie outside that border, and
under `## FID budget` the tiles, walls and scenery each map and elevation
uses against 4,096. With any dial set, a stair into a dead-end pocket (at
most 60 walkable hexes, no other stair or door) is dropped and listed.

`scripts/readability-ab.sh` builds the variants of `scripts/ab/variants.conf`
from warm output directories into `out/readability-ab/`, runs the engine
checks, takes the same viewpoints in each (named by reference, not hex)
and writes the contact sheets and `summary.md`.

## Target B and districts

`render_target = "backdrop"` (in a slice file, at the top of a layer file,
in `[all_maps]` or a `[[maps]]` entry, or `--render-target backdrop` on
`map`, `all` and `estimate`) paints each elevation's ground, walls and
props into one image with a hex depth and a fade bit per pixel, shipped as
`maps/<map>.bkd` and `maps/<map>/e<E>/<CX>_<CY>.bkc` (`docs/contracts.md`
section 12). Doors, containers, items, terminals, critters and the
references a quest or script names stay map objects. The `[backdrop]`
table (or the repeatable `--backdrop KEY=VALUE`) sets:

| Key | Default | What |
|---|---|---|
| `chunk_size` | 256 | Side of one `.bkc` chunk in pixels: 64, 128, 256 or 512. |
| `ceiling_cut_z` | 180 | Geometry more than this many source units above its ground (indoors the storey floor; on an exterior level above the ground the reference's own origin) is clipped away: decks, stilts, beams and roofs vanish and walls get a straight top. `0` or `"off"`: no cut outdoors. |
| `fade`, `fade_kerb_z` | true, 60 | Upright pixels taller than the kerb that could hide a walker carry the fade bit: the engine dissolves them around the player. |
| `lower_level_dim`, `lower_level_desaturate` | 0.55, 0.25 | An elevation above another shows the finished elevation below, dimmed and greyed, where it paints nothing itself. 0 turns the context off. |
| `ambient_lift`, `shadow_floor`, `floor_calm` | 0.35, 0.2, 0.15 | Legibility lighting of the painted image (`foundry_render::Lighting`). |
| `clean_descriptions` | true | Prototype names and descriptions are the source's display names, never a model path. |
| `extended_art` | true | Accepted and keyed, not yet acted on: the Target B art lists are small (interactive objects only), so no list has had to spill past 4,096. |
| `under_floor` | true | Something under every faded pixel, so that a wall the engine dissolves around the player shows the floor behind it, not black: with `underfloor_plane` the backdrop's own under-floor plane, else real floor tiles (and one square around) cut from the ground image and the slicer's floor-only plane from what the layer's tile list has left (`map-report.md`: `fade floor` and `under-floor tiles` lines). |
| `local_floor_cut` | true | The ceiling cut is measured from the walkable surface under each fragment (a floor field of the elevation's navmesh triangles, 64-unit cells), not from one storey height: decks, stilts and undersides over a walkway go, a raised floor keeps its walls. |
| `lower_level_ceiling`, `lower_level_contrast`, `lower_level_cool` | 1, 0, 0 (interiors 0.5, 0.1, 0.3) | More tone for the lower-level context: a ceiling on its lightness (above 0 to 1, 1 off), contrast taken out (0 to 1), a cool shift (0 to 1). An interior's `lower_level_desaturate` defaults to 0.35. |
| `floor_mode` | `"navmesh_flat"` | Every painted vertex lowered by the elevation's floor reference (a smooth field of its walkable navmesh, the terrain far from it on an exterior's ground level) before the projection: ramps, craters and angled walkways lie flat on the hex plane under the walkers' feet; doors and containers stand on it. Paint more than 48 units under the plane is dropped. `"as_built"`: as before. |
| `[backdrop.floorplate]` `edge_strength`, `edge_width_px`, `threshold_strength` | 0.32, 6, 0.22 | The contact-shadow kerb along the edge of the walkable hexes and the sill frame on door hexes and kept landings, on the painted floor and the ground alike. 0 turns each off. |
| `structure_filter`, `doorway_z`, `stilt_min_slenderness`, `stilt_max_base_area` | true, 220, 3, 22500 | Decks overhead and their stilts and braces are left out whole (a footing stump stays where a stilt stands in a hole of the walkable ground); walls, facades, counters and lamp posts stay. |
| `under_floor_tile_cap` | 3000 | The layer's most under-floor tiles (never more than the tile list has free less 64 and the Target A ground tiles), split over the painted elevations by their fade pixels. |
| `underfloor_plane` | true | Ship the under-floor plane (the slicer's floor-only plane over the ground image) as plane bit 3 of the backdrop files, under every faded pixel; the engine reads it since Engine Wave 2A.5. No fallback floor tile is cut then; `false` cuts them as before. `map-report.md` says `written as plane bit 3` per painted elevation. |

`[routes]` (either target; `--routes KEY=VALUE`), on by default under the
backdrop target and off under the tile target:

| Key | Default | What |
|---|---|---|
| `coherent_routes` | true under `backdrop`, else false | Plan one network of routes before slicing: the entrance joined to every named person, teleport door, terminal, primary container and quest object by the cheapest paths, reusing a few ramps (the canonical crossings); the other ramps between the same levels lose their exit grids, small dead-end pockets that hold nothing are closed, and everything reachable before stays reachable (the build checks it). |
| `widen_hexes` | 1 | Rings of hexes around a route's centre line (0 to 3). |
| `max_crossings`, `min_crossing_spacing_hexes` | 8, 12 | The most canonical ramps, and the fewest hexes between two of them. |
| `prune_dead_ends`, `dead_end_max_hexes`, `dead_end_neck_hexes` | true, 24, 2 | Closing pockets: at most this many hexes behind a neck at most this wide. |
| `route_floor_lift`, `off_route_calm` | 0.10, 0.05 | Target B: the worn-path lift of corridor floor and the calm of floor away from it (0 to 0.3), on the painted floor and the ground image alike. |
| `clearance_cut_z` | 150 | Target B: a stricter ceiling cut over corridor hexes (`0` or `"off"`: none). |

`map-report.md` lists, under each map, the plan (destinations and whether
each is connected, every stair as canonical or collapsed and why, pockets)
and what the build made of it (stairs dropped and kept, the builder's own
reach from the start).

What changes under the target: every floor square is the blank tile and no
tile library is shipped; each painted wall hex gets one invisible wall
blocker (one shared art entry and prototype), which the backdrop's
suppression hides; indoors, an upper storey drops the geometry of the
storey below (it is that storey's context instead). `map-report.md` gains a
`## Target B` section per painted map: the settings, what each elevation
painted, the share of walkable hexes inside the camera box, the wall
blockers, the backdrop file and its chunks (present of total, raw and
written bytes). The gallery's `map-<stem>.png` previews draw the backdrop
as the engine does (floor, then per hex its objects and the upright pixels
standing on it). With no Target B key set, every output byte and cache key
is what it was.

**The backdrop profile.** The table's defaults above are one profile: a
Target B layer file needs only its name, start map, maps (a slice or an
interior id, and a stem), the world's turn (`[readability] world_yaw_deg`),
`sim`, `render_target = "backdrop"`, the shared `[all_maps]` block and
optional `[sim_options]` (`slices/fo3/megaton-b.layer.toml`,
`super-duper-mart-b.layer.toml` and `rivet-city-b.layer.toml` differ only in
names, cells and turn). Under the target an interior also takes
`footprints = true`, `navmesh_coverage = "share:0.5"`, `cut_height = 150`
and 56 units per hex, an exterior `levels = "auto"`, both
`fit_view_border = true`; a key the entry sets wins. `map-report.md`
prints every map's effective settings under `## Target B`.

**Per-map spacing.** An exterior whose `units_per_hex` nothing sets is
fitted to its focus area: the layer's destinations on it (teleport doors
into the layer's other maps, named people, terminals, quest objects, the
doors first and the others nearest them while the area still fits at 76
units per hex) and the coherent routes between them, 280 units around each. Its spacing is the
smallest at or above 56 units per hex at which that area fits the engine's
camera box (the view border), at most 76; the window is centred on it; and
walkable ground outside the camera box is closed (not walkable, still
painted; the count is in the map's notes). The `focus fit` lines under the
map's storey and level split say what was found. Interiors are at 56. The
sim converts package radii at each map's own spacing (`units_per_hex_maps`
in `<out>/sim-options.toml`); `GetDistance` still uses the start map's.

**Default entrance.** With no `entrance` key the start map's entrance is a
hex of the largest walkable component of its lowest elevation that holds a
door, a person or a terminal, the one nearest the focus area's centre: never
a perch.

**The under-floor plane (switched on 2026-11-30).** The pin is Engine Wave
2A.5 (`a6d8d5c`), which reads plane bit 3; the switch's seven steps are done:
the pin moved (`Cargo.toml`, `Cargo.lock`, `.cargo/config.toml`); the
scripts' engine was `target/engine-wave2a5/target/release/vault-platform`
(`scripts/target-b.sh`, `scripts/tb/*.py`; point `gate.env`'s `ENGINE` at it
too; since 2026-12-02 the pin is `c35b55c`, Engine Wave 2B-2b (the
terminal and document reader), and the scripts' engine
`target/engine-wave2b2/target/release/vault-platform`, built from the source
export `target/engine-wave2b2/src`; before it `92c24dc`, Engine Wave 2B.1); `map_builder::verify_layer`, `emit::backdrop` and `probe picks` read
every file with the engine's own parser; `underfloor_plane` is the profile's
default; the fallback floor tiles are cut only with `underfloor_plane =
false`; the layers write `written as plane bit 3`; `target_b::key_text` is
`target-b-7` (with the slope dressing rule and the hub options). Picking: since Wave 2A.5 a faded pixel no longer stops a click
while it is faded around the player; the pick clearance (which lowers an
object's own shelf or wall standing level with or behind it, pixels that
cover it from any distance) stays (`docs/contracts.md` 12.4).

**Interaction.** On a painted map every door, container, terminal, item,
scripted activator and person stays a map object; terminals and scripted
activators get the use flag and people the talk flag, no wall blocker
stands on an object's hex, wall hexes are opened so that each object has a
walkable approach, and painted pixels that would wrongly cover an object
in the engine's pick test (its own shelf or wall) are lowered
(`docs/contracts.md` 12.4, "Interaction"). `map-report.md` lists what is
left under `interaction check` and the stage warns with the count. Of all
this, only the use and talk flags are given on the tile target as well.

**Clicking through it.** `scripts/tb/interact.py SCENARIO.json` replays a
scripted session headless in the Wave 2A engine with real clicks and keys
(pointer moves, button presses, the action menu, the Skilldex, dialogue
digits) and prints PASS or FAIL per step; it exits 1 on a failure. The
scenarios in `scripts/tb/scenarios/` (`megaton.json`: Lucas Simms, the
bomb quest started from his menu; `moriarty.json`: the branch with Colin
Moriarty's 30% Speech lie; `crater.json`: Moira Brown; `mart.json`: both
Mart terminals, a locked door and a container; `protectron.json`: the
Protectron woken from its terminal, its talk and ID check) name their
build directory; `--layer DIR`
points one at another build, `--out DIR` (default
`out/tb-interact/<scenario>`) holds the log, the engine's stderr and a
frame per step. It needs `F2_DIR` (gate.env) and
`target/release/mojave-convert` (for `probe picks` and `probe walk`). The
steps that are not clicks are marked so in the script and in its output:
a debug teleport to put the camera where the harness knows it is
(`recentre`, after which the harness presses the engine's elevation-view
keys, PageUp or PageDown, once per level between the view's elevation and
the player's, so a frame of an upper storey shows that storey), a debug
pause while a walking person is aimed at, putting a
map's hostiles down (`calm`, `"except": [REF]` leaves some standing) and
setting a quest global (`set_global`).

**Districts.** In a layer file, a `[[maps]]` entry of an exterior may split
its source into two to eight maps:

```toml
[[maps]]
slice = "megaton.toml"
map = "megaton"
split = "auto:2"              # or a polygon per district
district_margin_hexes = 8

[[maps.districts]]
map = "megaton"               # the first may keep the parent's stem
[[maps.districts]]
map = "megaton2"
# polygon = [[x, y], ...]     # source units, before world_yaw_deg
# entrance = [x, y]           # where this district's entrance is sought
```

The map stage plans the whole source once (its walkable ground per
elevation, its levels and stairs), finds the cuts (`map_builder::districts::plan_split`)
and builds one map per district with its own fitted window, the whole
source's levels (elevation `e` is the same surface on every district) and
the whole source's stairs moved to the district owning each landing. A
walkable hex belongs to one district; the margin past it is painted as
context and not walkable; where walkable ground crosses a cut, both sides
get exit grids into the other map. The slice's `entrance` goes to the
district owning it. People are placed by the district owning their
position, and the placement index lists every unplaced reference, marker
and trigger of the source on its owning district only; each district's
`MapEntry` carries `district = { split, index, of }`. A district needs a
layer file: a slice file with districts on the one-map path is refused.

**Creatures.** On a painted map every creature with a rendered sprite set
is placed as a fighting critter (its own figures, the layer's peaceful AI
packet and team until a script changes them). A creature whose set could
not be rendered, or that is a carcass in the data (no health), is listed
under "people and creatures left out" and the build goes on.

**Sim.** A layer whose start map is spread to `units_per_hex` other than 70
gets that value in `<out>/sim-options.toml` (`[sim_options] units_per_hex`
wins when it sets it), and a layer of the backdrop target every map's own
spacing in `units_per_hex_maps` (stem to units): the transpiler converts a
package's radius on a map at that map's spacing
(`transpile::ir::SimConfig::units_per_hex_on`) and `GetDistance` at the
start map's (`SimConfig::units_per_hex`, default 70).

**The comparison.** `scripts/target-b.sh` builds the variants of
`scripts/tb/variants.conf` (Target A and B of the Super-Duper Mart and of
Megaton, one map and two districts) from warm Target A output directories
into `out/target-b/`, checks each in the Wave 2A engine
(`scripts/layer-check.sh`), takes the viewpoint frames, replays a scripted
walk on both render paths for the frame-time table and writes
`target-b-megaton.png`, `target-b-mart.png` and `summary.md`. Build the
converter with `cargo build --release -p mojave-convert` and pass it as
`AB_BIN=target/release/mojave-convert`.

## Town-map hubs

`hub = true` at the top of a layer file (default false) builds its first map,
an exterior of stacked levels, as a town-map hub, the way a Fallout 2 town is
laid out: each level that holds something to do (a named person, a quest or
script object, a door into an interior the layer builds, the way out) is its
own single-elevation map, a **pocket**; the layer's interiors are entered from
them; and the engine's town map joins them. `docs/contracts.md` 12.6 has the
rules. Nothing names a town: the same file shape works for any exterior with
levels, and `slices/fo3/megaton-hub.layer.toml` and `rivet-city-hub.layer.toml`
differ only in names, maps and the world's turn.

```toml
name = "megaton-hub"
start = "megaton"
presence_copies = true      # people whose routine leads to another pocket
sim = true
hub = true
render_target = "backdrop"

[readability]
world_yaw_deg = 90

[[maps]]
slice = "megaton.toml"      # the exterior (levels = "auto" from the profile)
map = "megaton"
[[maps]]
interior = "MegatonCratersideSupply"
map = "crater"
```

Build it as any layer (`mojave-convert all --standalone --fo3 .. --f2 ..
--slice slices/fo3/megaton-hub.layer.toml --out out/<dir>`). The layer gets:

- one map per pocket (`megaton`, `megaton1`, ...; the start map is the
  pocket of the level holding the way out, else of the most open level),
  each with its own window and spacing; the level below shows dimmed under
  an upper pocket; ramps and decks that lead to a level the map does not
  hold are not painted;
- exits painted on the floor as red-brown hex patches: a former ramp to
  another pocket and every door out of an interior into the town open the
  town map; the way out of the town (its gate) does too; doors into the
  interiors lead into them as before;
- slope dressing left out: on every painted exterior with flattened floors
  (hub or not), small statics lying on the sloped terrain (ground plates,
  planks, pipe runs) that nothing scripted touches are not painted, since
  flattened they read as loose slats and stubs; a short run touching a
  scripted or quest reference stays (`map-report.md`: `slope dressing`
  lines; `docs/contracts.md` 12.6);
- ladders (a pair of exit grids on one map) up to a walkway the pocket's
  entrance cannot otherwise reach, when it holds a person, a quest object or
  a door; a person on a walkway no ladder reaches stands on the pocket below,
  under it;
- `data/city.txt`: the base game's areas switched off, the town as one area
  known at a new game, its town picture (`art/intrface/twn<code>.frm`,
  rendered from the town's own models from above in daylight, the buildings
  that hold an interior outlined) and one entrance per pocket and interior,
  labelled with the map's `lookup_name` (`"<Town> Entrance"` for the pocket
  entered through the gate, `"<Town> Upper"` and so on, an interior's own
  name);
- `hub-report.md` (also at the end of `map-report.md`): the pockets and the
  levels left out, every exit, the entrances with their label widths, the
  reachability of every person and quest or script object from its pocket's
  entrance, the ladders, and the town picture's numbers;
  `gallery/townmap-<stem>.png` and `-3x.png` (the markers drawn on it).

**Hub options** (`[hub_options]` table of the layer file):

| Key | Default | What |
|---|---|---|
| `upper_levels` | `"auto"` | Per hub: `"relocate"` when the ground level holds the way out and little of it lies under another level's walk (at most 30 % of its walkable samples), else `"pockets"`; `hub-report.md` says which and why (Megaton relocates; Rivet City, with no door out of the town and its walkway under the hull, keeps pockets and starts on the flight deck). `"relocate"`: the ground pocket alone: the town map leads to it and straight into each interior; the upper levels' people and scripted or quest objects stand on the ground pocket (`hub-report.md` lists them and the upper doors not built). `"pockets"`: one pocket per active level. |
| `below_deck` | `"picture"` | With `"pockets"`: an upper pocket shows the world beneath its deck as one dimmed, uncut picture with the deck's drop shadow; `"none"`: the level below as before. |

On the ground pocket buildings keep their roofs (no ceiling cut outdoors);
on every pocket a piece standing over the walk, like a shack on stilts or a
deck, goes whole with the poles and lanterns that only held it up or hung
from it, while the structure holding the way out (the gate) stays whole;
upright structures keep their true shape where the flattened floor bends;
every pixel that would show no land is filled with mirrored land, its seam
feathered (`map-report.md`: `flat fill inside the camera box: 0 pixels`);
a door's exit patch lies only in front of the door leaf, off the walk past
it.

A hub layer's `vault-mod.toml` asks for the cursor X-ray (`[enhanced]
roof_peek = "cursor_xray"`) and no camera follow (`camera_follow = "off"`):
with the Enhanced preset in the unlocked view, the painted front of a
building dissolves around the pointer, so a person behind it can be clicked
from afar.

For an A/B build of one hub layer, `MF_HUB_EXTERIOR=full` (or
`vignette`, `none`, `auto`) overrides the file's `[hub_options] exterior`
(hub v2: `auto` makes a cramped town of stacked walkways, Megaton, a
town-map-first hub with one flat plaza vignette, and keeps the full exterior
for a town of flat decks, Rivet City; `hub-report.md` prints the decision
and its numbers), `MF_HUB_UPPER_LEVELS=pockets` (or `relocate`, `auto`)
overrides the file's `upper_levels`, both without editing it;
`MF_HUB_ARRIVAL_CUTAWAY=off` builds without the arrival cutaway.

**Playing.** A hub needs a real new game (the town map and the world map
exist only there; `--preview` sessions have no world state):

```sh
scripts/play.sh target/engine-wave2b1/target/release/vault-platform "$HOME/games/fallout2" out/<dir> megaton --viewport unlocked_widescreen --zoom 0.75
```

The game starts at the start map's entrance (by the gate). Walk onto a
red-brown patch to open the town map; pick a marker (its label shows under
the pointer); the side panel lists the town alone; the Town/World button
opens the world map, where the town is the only place.

**Scripted runs.** `python3 -I scripts/tb/hub.py SCENARIO.json [--layer
DIR] [--out DIR] [--jobs N]` replays a new-game session headless with real
clicks and keys and saves a frame per named step (`scripts/tb/scenarios/
megaton-hub.json`: gate exit, world map, town map, Lucas Simms, the upper
pocket, Moriarty's, Craterside, the clinic, save, load and rest;
`megaton-hub-reach.json`: walks to the gate guard and the three leaking
pipes; `rivet-city-hub.json`; `*-wide.json`: frames in the unlocked
widescreen view). Its docstring lists the steps; the ones that are not real
input (a debug teleport to put the camera where the harness knows it is, a
person moved back to its written place, a debug pause while aiming) are
marked so in its output. A `talk` step stops the run with an error when
its click cannot reach the person (out of view, or mostly covered by painted
geometry with the player farther than `TALK_NEAR_STEPS`, 5): a person behind
a whole building is picked only through the fade around a near player, and a
missed click would let the next Escape open the quit dialog. Walk near
first (`walk_near`), as `megaton-hub.json` does for Lucas Simms.
