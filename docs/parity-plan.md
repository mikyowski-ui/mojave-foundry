# Full parity plan: Fallout 3 and New Vegas on the converted engine

Status: **revision 2.1, approved by the owner** (2026-12-20; 2.1 records engine `132c0b0` in §7 and P8). Written by Lane A
from the state at commit `4f147e0`.
- **Revision 2** applies the owner's answers to revision 1: DLC is in
  scope at the same parity level, barks are included as Fallout 2 floating
  text, all endings are included (cheapest branch first), and voice comes
  from the engine's `.ogg` modding support.
- When approved, this file is the work list. Each checkpoint is recorded
  in §8 when it passes.

## 1. What "full parity" means here

"Parity" is measured, not asserted. A game is at parity when everything a
player can do in the source game can be done in the converted game by
playing. That covers the base game and every DLC the install holds.
"Playing" means a played run: a scenario with `"no_shortcuts": true`
(docs/beta.md §2).
(up to 2026-12-23 these runs hid teleports to exits and their enemies fled:
see the correction in `docs/beta.md`)

The **parity scoreboard** (§3) gives one percentage per game per
dimension, with base and DLC shown apart and together. The goal is **99%
on every dimension, for the base game and for each DLC alike**.

Things that are different by design are not parity gaps. They are listed
once and accepted (§9):
- the engine is a Fallout 1/2-style turn-based, hex-map engine;
- the art is 2D sprites, not 3D;
- real-time combat becomes turn-based combat;
- worldspaces are cut into map windows.

### 1.1 Content in scope

The DLC files below are the ones the local installs hold.

| | Base | Story DLC | Item packs |
|---|---|---|---|
| New Vegas | `FalloutNV.esm` | `DeadMoney.esm`, `HonestHearts.esm`, `OldWorldBlues.esm`, `LonesomeRoad.esm` | `GunRunnersArsenal.esm`, `CaravanPack.esm`, `ClassicPack.esm`, `MercenaryPack.esm`, `TribalPack.esm` |
| Fallout 3 | `Fallout3.esm` | `Anchorage.esm`, `ThePitt.esm`, `BrokenSteel.esm`, `PointLookout.esm`, `Zeta.esm` | none |

- **Every ending, every branch.** All four New Vegas endings, each with its slides. That includes the slides the DLC adds, and Lonesome Road's.
- **Fallout 3's ending variants.** Who enters the Purifier, and Broken
  Steel's continuation of the main quest past the Purifier.

## 2. Where we stand (baseline at `4f147e0`, base masters only)

| | New Vegas | Fallout 3 |
|---|---|---|
| Played run | v9: Doc Mitchell's house to Benny's flight from the Tops, 130/130 checks, 0 shortcuts | v3: birth to CG02 stage 40 (the birthday party), 24/24 checks |
| Scenarios with shortcuts (all but the played runs) | 8 files, 135 shortcuts in 770 steps | 15 files, 177 shortcuts in 817 steps |
| Shortcut kinds | `set_global` 52, `teleport` 46, `set_quest_stage` 17, `set_area_known` 8 | `set_global` 52, `set_quest_stage` 41, `teleport` 36, `kill` 22 |
| Player-visible quests, base (named, with objectives) | 125 | 33 |
| Quests with any scenario | main quest and opening only (about 29) | main quest and opening only (about 16) |
| Programs; build errors | 4,804; 0 | 3,487; 0 |
| Lowering fallbacks: scripts, dialogue, packages, state | 10,268; 1,685; 1,352; 2,724 | 22,368; 11,375; 975; 682 |
| Bark lines not lowered (owner decision 14, now reversed) | 115,145 | 111,967 |
| Gameplay placements reached from a map entrance (map review, layer 16) | 721 | 612 |
| Unreached: sealed / stairs from an island / unlinked level | 53 / 2 / 1 | 52 / 77 (69 on `rockcree`) / 12 |
| DLC loaded | none | none |
| Script refusals in all 25 scenarios | 0 | 0 |

**Known open gaps** (docs/beta.md §5):
- **Karma display (gap K):** engine.
- **Fallout 3 ending subtitles.**
- **Sarah in MQ11:** a scenario placeholder.
- **The Vault 87 capture trigger.**
- **22 Fallout 3 fights stood in by `kill`:** the creatures have no rigged art.
- **The test agent cannot barter or loot.**
- **Failed skill-check labels (gap G).**
- **`MoveTo` to a map the layer does not build (gap M).**

## 3. P0: the parity scoreboard (first, small)

Every later milestone is checked against numbers, so they must exist
first.

- **P0.1 `mojave-convert parity <world>`.**
  - It writes `parity-report.md` and a JSON copy beside `sim-report.md`.
  - Every dimension is reported per content file: the base master and each
    DLC.
  - Dimensions:
    1. **Main quest played:** main-quest stages that a played run reaches.
       Each DLC's own main quest counts as a main quest.
    2. **Quests completable:** player-visible quests whose completing stage
       some scenario reaches, split into played and with shortcuts.
    3. **Endings:** the ending slides or variants that played runs show,
       against those in the data.
    4. **Shortcut burn-down:** shortcuts left in all scenarios, by kind.
    5. **Lowering coverage:** compiled / (compiled + fallback + dropped) per
       section, barks included.
    6. **Dialogue and barks:** INFOs and barks reachable and lowered,
       against those the source can show.
    7. **Voice:** response lines with a voice file that the layer plays,
       against the lines that have one in the source.
    8. **Reachability:** gameplay placements reached from an entrance (the
       map review's measure, made a tool).
    9. **Combat staging:** fights run by `fight`, against those stood in by
       `kill`.
    10. **Stability:** autoplay bot hours without a crash or a stuck loop
        (B2.6).
    11. **Load budget:** the largest procedure per program, against the
        engine's load-time step budget. This is the warning sign behind
        this wave's refusal.
- **P0.2 Story-run stage log.** `test-story` writes the quest stages,
  objectives and ending slides seen at each probe (`stages.json` in the
  evidence), so the scoreboard can tell what was played.
- **P0.3 Baseline recorded** in §8 for both worlds, base only.

**Checkpoint P0:**
- the report builds for both worlds;
- its numbers match §2;
- unit tests cover each dimension on a synthetic world;
- the gate passes.

## 4. P1: DLC load order (early: everything after builds on it)

A DLC master both adds records and overrides the base game's. For
example, Broken Steel changes how Fallout 3's main quest ends, and the New
Vegas DLC add ending slides. If the DLC came last, the played runs, the
fixes and the side-quest work would be done twice. So DLC loading lands
first.

- **P1.1 Masters and overrides.**
  - Read the masters in load order: the base master, then each DLC in the
    install's order.
  - The last override wins.
  - Form ids are resolved through each file's own master list.
  - Records keep their `file:form` key (`deadmoney.esm:…`).
  - Proof: synthetic two-master fixtures, an override and a new record.
- **P1.2 Worldspaces and maps.** Build each DLC's worldspaces and
  interiors as maps, with exits, world-map areas and the travel into each
  DLC that its quests start.
- **P1.3 Items and leveled lists.**
  - The item packs' and Gun Runners' Arsenal's weapons, ammo and mods.
  - The DLC's leveled-list additions.
  - Watch the item-table growth against the load budget (dimension 11).
- **P1.4 Full-load worlds.**
  - `rebuild-worlds.sh` builds both worlds with every installed master by
    default.
  - The Goodsprings and Saloon byte-identity baselines stay base-only
    builds, by an explicit slice setting. They do not move.
- **P1.5 Re-verify.** *Done 2026-12-22 (contracts 14.19): 25 of 25 with every
  DLC loaded.*
  - All scenarios pass on the full-load worlds.
  - A scenario that a DLC override changes on purpose, such as Broken
    Steel's main-quest end, is updated with the reason.
  - Scoreboard recorded with the DLC counts.

**Checkpoint P1:**
- both worlds build with every installed master and 0 build errors;
- every scenario passes;
- each DLC's maps are reachable by its own travel;
- the scoreboard lists the DLC quests;
- byte identity unchanged.

## 5. Three lanes that start now

The lanes touch no common files. Subagents take the Fallout 3 map lane and
the DLC loading lane (P1). The lead (Lane A) takes the New Vegas lane and
does the integration and the gates. Lane NV works on the base build until
P1 lands, then moves to the full-load world.

### Lane NV: New Vegas main quest played to the cheapest ending (B1.1)

Files: `scripts/story/fnv_beta_played_opening.json` and the converter
fixes each gap needs. These fixes are general rules, recorded in
contracts.

- **NV1.1 Audit.**
  - Sort the 40 shortcuts of `fnv_branch_ncr_and_legion` and the 68 of the
    House and Yes Man files into three groups:
    - walking only: a teleport that walks can replace;
    - a missing system: a global or stage stands in for behaviour the
      build lacks;
    - needs a skill or item route.
  - The branch with the least "missing system" work goes first (owner:
    cheapest first). The other three follow in P5.
- **NV1.1 result (2026-12-20, `out/lane-nv/nv1.1-audit.md`, not in git).**
  - **Counts:** 108 shortcuts in the five branch files: 67 walking, 38 a
    missing system, 3 a skill or item. `give_item` and `set_skill` count as
    shortcuts.
  - **Cheapest branch: Yes Man.** It needs 2 missing systems: the Fort and
    Side Bets. Science 75 is also needed for the Lucky 38 terminals. House
    and NCR need 7 systems each.
  - **No Legion scenario exists.** The NCR file covers NCR only, so P5
    writes the Legion run from nothing.
  - **The next part is the Fort on every branch.** The branch files assume
    Benny died at the Tops. In the played run he flees, so the Platinum
    Chip comes through Cottonwood Cove, Caesar and Benny. The Fort is
    behind 12 shortcuts.
  - **`exit` steps hide a teleport** beside the exit grid. They are not
    counted as shortcuts yet. P0's dimension 4 counts them, and the played
    runs use walking instead.
  - **Fights for the engine list (§7):** the Dam battles (about 300 a
    side), the Brotherhood bunker (46 and 5 turrets) and the Omertas in
    Gomorrah. They are sent once a played run reaches them.
- **NV1.2 to NV1.n.** Extend the played run one part at a time, one
  version per part:
  1. after Benny's flight: Cottonwood Cove, the Fort, Caesar, Benny and
     the Platinum Chip;
  2. the Yes Man branch: the Lucky 38 and Side Bets;
  3. the Hoover Dam approach;
  4. the final battle;
  5. the ending slideshow.

  Each version records a §8 row and a docs/beta.md §6 row.
- **NV1.x Linked-ref enables (transpile, lead).**
  - The Dam troops appear in waves. An activator walks a `GetLinkedRef`
    chain through ref variables and calls `.Enable` on each ref.
  - The transpiler does not follow that path yet. Until it does, linked-ref
    targets stay shown, exempt from the initially-disabled hidden rule
    (layer-18).
  - The rule: lower the chain to a group per chain. Then drop the
    exemption.
  - Also: `VERT5NopahFireGeckoScript`, which has no placed owner (7 fire
    geckos on `slsulf02` stay hidden).
- **NV1.x Fights.**
  - The Dam battles are large. The `fight` step must win them.
  - Where it can't, the need is added to the engine worker's list (§7) and
    the run waits for their result. No shortcut is added.

**Checkpoint NV1:** one played New Vegas run from a new game to the
endgame slideshow, with 0 shortcuts and 0 refusals, and all scenarios and
the gate passing. This is B1.1, B1.2 and B1.3.

### Lane FO3-map: unreachable levels and pockets (subagent)

Files: `crates/map-builder/**`, plus the door and hub linking in
`crates/mojave-convert/src/layer.rs` (the linking part only, coordinated
with the lead and Lane DLC).

- **F1.1 The Vault 101 stairwell.**
  - The stairwell door's exit grids lead into a closed 3-hex pocket.
  - The real stairs up stand in an isolated 6-hex pocket.

  Find the general cause and fix it. Proof: Jonas (reactor level, hex
  30495) can be reached on foot.

  **Done 2026-12-22 (contracts 14.17).** The cell is split per wing: the
  birthday diner and the reactor level form their own map at 75 units per
  hex (the whole cell needed 127). `fo3_beta_played_opening` plays the
  party with every guest visible and walks to Jonas: CG02 stage 42.
- **F1.2 The same class in both worlds:**
  - 77 Fallout 3 "stairs from a cut-off island" (69 on `rockcree`);
  - the sealed regions (52 Fallout 3, 53 New Vegas);
  - unlinked levels (12 / 1).

  Each is fixed by a rule, or listed with its reason (by design, a jump
  or a ladder, or not placed).
- **F1.3 Map windows too small for their source** (`vhd`; 92 New Vegas
  and 88 Fallout 3 maps have doors outside the view). Plan a district
  split or a window refit; this is design work and needs owner review.

**Checkpoint F1:**
- Fallout 3's reached placements rise and nothing reachable becomes
  unreachable.
- `fo3_beta_played_opening` reaches CG02 stage 42 (Jonas).
- Goodsprings and the Saloon stay byte-identical. If the golden pins
  must move, the lane stops and asks the owner.

### Lane DLC: P1 (subagent)

Files: the record reader and the load-order handling in
`crates/mojave-convert` (the ESM reader and the records build), the
config (`config.rs`), `out/collab/tools/rebuild-worlds.sh`, and the new
fixtures. The world build in `layer.rs` is shared with Lane FO3-map: the
lead splits that file's edits by function before the lanes start.

## 6. Milestones after the lanes

### P2: barks as Fallout 2 floating text (owner decision 14 reversed)

The source's ambient lines become the engine's floating text over the
speaker (`float_msg`), as Fallout 2 shows its own:
- hellos;
- idle chatter;
- combat taunts and hits;
- greetings said as the player passes;
- the actor-to-actor lines from conversation packages.

- **P2.1 Lowering.**
  - Bark INFOs are lowered like dialogue: conditions rewritten for the
    sayer, quest priority and running quest (§11.17's line choice), and
    each response's text.
  - They are chosen by the source's triggers: the hello distance, combat
    events and idle timers. A bark goes no more often than the source's
    own timers allow.
  - About 115,000 (New Vegas) and 112,000 (Fallout 3) bark INFOs before
    folding. A speaker's barks are shared through message files and
    shared procedures, not inlined, to stay inside the load budget
    (dimension 11).
- **P2.2 Voice hook.** Each bark keeps its voice file reference, so P8
  plays it with the text.

**Checkpoint P2:**
- barks show in a played run (Goodsprings and Megaton: hellos, idle lines
  and combat taunts);
- 0 refusals;
- the largest procedures stay inside the budget;
- lowering coverage counts barks as compiled;
- the DLC's barks are included.

### P3: Fallout 3 main quest played (B2.1)

Same method as Lane NV, following the Fallout 3 act scenarios on the
full-load world.
1. **F3.1** Vault 101 to the escape: CG02 to CG04, out of the vault.
2. **F3.2** Megaton and Galaxy News Radio (act 1).
3. **F3.3** Rivet City to Project Purity (act 2).
4. **F3.4** Vault 87 to the Purifier (act 3). This closes the MQ11
   placeholder and the Vault 87 capture trigger.
5. **F3.5** Broken Steel's continuation, through its last quest.

- **F3.x Combat staging.** Rig the creatures behind the 22 `kill` steps
  (Lane B's creature-rig work), so `fight` can run them.

**Checkpoint P3:** one played Fallout 3 run from birth through Broken
Steel's end, with 0 shortcuts, and the ending stills and subtitles shown.

### P4: test-agent abilities a player has

The story steps a played run still lacks:
- **`barter`:** buy and sell at a vendor through the engine's barter
  screen.
- **`loot`:** take from a container or a body.
- **`use_item`:** eat, drink, read, chems.
- **`equip`** by a played inventory click, unlike the shortcut
  `equip_item`.
- **`pick_lock`, `hack`:** terminals and doors by skill.
- **`sneak`, `steal`:** if a quest route needs them.

Each is a `click`-style sequence of input records, never a state write.
This also opens other routes to caps, and every quest that needs money or
items.

**Checkpoint P4:** each new step has a unit test and is used in at least
one played run.

### P5: every ending, both games

- **P5.1 New Vegas, the other three branches**, played to their endings.
  Without save loading, each is one scenario from a new game that shares
  the parts up to the branch point.
  - **Order:** cheapest first by the NV1.1 audit.
  - **Each ending's slides:** the ones the run earned, including those
    from the DLC and Lonesome Road.
- **P5.2 Fallout 3 ending variants:** who enters the Purifier, with and
  without Broken Steel's continuation, and the karma-dependent stills.

**Checkpoint P5:** dimension 3 (endings) at 99%, every branch played.

### P6: DLC story played (same bar as the base game)

Each story DLC's main quest is played to its end. Its side quests count in
P7 like the base game's.
- **New Vegas:**
  - **Dead Money:** Sierra Madre; the collar and speaker hazards.
  - **Honest Hearts:** Zion.
  - **Old World Blues:** Big MT.
  - **Lonesome Road:** the Divide. Its ending feeds the main ending
    slides.
- **Fallout 3:**
  - **Operation Anchorage:** the simulation's fixed loadout.
  - **The Pitt.**
  - **Point Lookout.**
  - **Mothership Zeta.**
  - **Broken Steel** is in P3.
- **Item packs:** each item is obtainable and usable in play: weapons,
  mods, ammo and recipes.

**Checkpoint P6:** each story DLC played from its start trigger to its
end, with 0 shortcuts. Checked per DLC: D6.1 to D6.8.

### P7: side quests, base and DLC (B2.3)

**Order:**
1. Every quest that a main-quest route touches.
2. The quests with the most dialogue:
   - New Vegas: Freeside, Novac, Primm and Goodsprings;
   - Fallout 3: Megaton, Rivet City and Paradise Falls.
3. Each DLC's side quests.
4. The rest.

For each quest, first a scenario with shortcuts (fast, proves the
quest's logic lowers), then turn it into a played part.

**Checkpoints** (share of player-visible quests, base and each DLC alike):
- **P7.1:** 25% completable;
- **P7.2:** 50% completable;
- **P7.3:** 90% completable, 50% played;
- **P7.4:** 99% completable, 90% played;
- **P7.5:** 99% played.

### P8: voice and narration (engine `.ogg`)

The engine plays `.ogg` for mods (engine `132c0b0`). The source games'
voice files are already Ogg Vorbis, so **no audio converter is needed**:
nothing is transcoded. The converter still needs a small voice step:
- **P8.1 Voice mapping.** For each response line and bark, find its voice
  file by the source's naming (voice type, quest, topic, INFO and
  response number). Copy it from the install's voice archive into the
  layer as is: layer output only, never git. Write the reference the
  engine's mod speech hook reads.
- **P8.2 Lip sync: not needed.** Engine `132c0b0` plays speech for a
  speaker with no talking head, with no mouth and no `.lip`, and no
  converted NPC has a talking head. The source `.lip` files are not
  converted.
- **Wiring (engine `132c0b0`):** a dialogue line's voice file goes in the
  `.msg` line's sound field as `fnv/<name>` or `fo3/<name>` (read from layers
  only, as `sound/speech/<name>.ogg`); a bark is `float_msg` for the text plus
  `mod_speak(object, sound)`.
- **P8.3 Ending narration** (both games, the DLC slides included).
- **P8.4 Radio stations** (Galaxy News Radio, Radio New Vegas): their
  playlists as engine music with the DJ lines.

**Checkpoint P8:**
- a played run's dialogue and barks play their voice lines;
- the ending slides are narrated;
- dimension 7 (voice) at 99%;
- 0 missing-file diagnostics.

### P9: lowering coverage burn-down

Work down the sim report's fallback reasons, largest first. Each fix is
a general rule with a contracts entry and a unit test. The first targets
come from today's reports:
1. **References stored in a variable with no slot** (3,730 New Vegas,
   4,666 Fallout 3). They are stored as none today.
2. **Script blocks not lowered** (7,171 / 4,499): by block type.
3. **`GetIsID` of a base with no PID** (324 / 11,179 in dialogue, 2,797 in
   Fallout 3 scripts).
4. **`GetStageDone` with a non-literal argument** (Fallout 3, 2,392).
5. **`MoveTo` to a target known only at run time** (651) or on an unbuilt
   map (gap M, 1,607 in Fallout 3). P1.2 builds more maps.
6. **Package gaps:**
   - a location not placed (378);
   - sandboxes with no walkable hex (207 / 477);
   - `UseWeapon` with no runner (110).
7. **Failed skill checks shown as selectable "25/50" (gap G).**

The engine-side items are answered (§7): `PlaySound3D` and the karma
write are new words in engine `132c0b0`, lowered here once it is pinned;
`PlayGroup` lowers to the existing animation words; `pms` and `IgnoreCrime`
stay dropped with a report.

**Checkpoints:** lowering coverage at 90%, then 97%, then 99% per section
(dimension 5), with every remaining fallback reason listed and accepted.

### P10: companions (B2.4)

Companions follow, wait, fight, talk and level as in the source:
- the New Vegas companion wheel, and the DLC companions where the DLC has
  them;
- the Fallout 3 followers.

The target is the engine's party system (the Fallout 2 party), mapped by
the converter.

**Checkpoint:** each companion is recruited, follows across maps, fights
and is dismissed in a played scenario.

### P11: stability, install and people (B1.7, B2.6, B2.7)

- **P11.1** Autoplay bot soak: several hours per world, 0 crashes and 0
  stuck loops; bugs found become converter fixes or engine-list items.
- **P11.2** A tester installs with one command (`docs/running.md`).
- **P11.3** The owner plays the first hour of each game and logs what
  blocks play (B1.7). The list becomes work items.

### P12: parity sign-off

- Every scoreboard dimension is at 99%, for the base game and each DLC,
  on both worlds.
- §9 lists every accepted difference.
- The gate and every scenario pass on one commit, recorded in §8.

## 7. Engine work: the engine worker's list

The engine worker does all engine work and brings the results back. This
repository never edits vault-engine. Lane A keeps the list of needs below
for the engine worker. When a result arrives, Lane A:
1. re-pins the converter to it (with the owner's go-ahead);
2. lowers what it unlocks;
3. runs every scenario and the gate.

Engine Wave 2B-6 (vault-engine `132c0b0`, 2026-12-20) answered the first
list. The owner approved the re-pin on 2026-12-20: the converter is pinned
to `132c0b0`, and `emit`'s word table has the words `0x830C` to `0x830E`.
Engine Waves 2B-7a and 2B-7b (`4fd9999`) answered the second list; the
owner approved that re-pin the same day: the pin is `4fd9999`, and the
word table has `0x830F` to `0x8314`.

| Need | For | Status |
|---|---|---|
| `.ogg` voice for speakers with no talking head; voiced barks (`mod_speak`, `0x830C`) | P8, P2 | **done** in `132c0b0` (gap V) |
| Karma write (`mod_add_karma`, `0x830E`) | P9, the endings | **done** in `132c0b0` (gap K); replaces the shadow global `G_KARMA` |
| `PlaySound3D` (`mod_play_sfx_at`, `0x830D`) | P9 | **done** in `132c0b0` |
| `PlayGroup`, `pms`, `IgnoreCrime` | P9 | no engine change: lower `PlayGroup` to the animation words where it has a gameplay effect; `pms` and `IgnoreCrime` stay dropped with a report |
| `test-story` save and load (branch points) | P5, P7 | **done** in `132c0b0` (SPEC-021 Revision 7 §3.14) |
| Narration made of several clips (chained Ogg) and MP3 music and radio songs | P8.3, P8.4 | **done** in engine `f4ca1e8` (Wave 2B-8, SPEC-010 Revision 4, pinned): the converter chains same-format clips byte for byte and copies `.mp3` beside the `.acm` name; still copy-only (no ffmpeg); contracts 14.13 |
| Narration inside ending videos | P8.3 | accepted difference until the owner says otherwise: those slides stay unnarrated |
| Apply enable and group changes on the current map now (gap U) | P3 (CG02's guests), every quest that enables NPCs mid-map | **done** in engine `4fd9999` (Wave 2B-7b, pinned) and lowered here with F1.1 (contracts 14.15) |
| Heal a crippled limb from a script | P7, P9 (doctors, Stimpaks by script) | **done** in engine `4fd9999` (Wave 2B-7b, pinned): Fallout 2 has no word for it, so a restore is a reported fallback today |
| Per-quest stage text in the Pip-Boy (gap J) | dimension 3 (quests), P7 | **done** in engine `4fd9999` (Wave 2B-7b, pinned): only objectives show today |
| Objective markers on the maps (gap O) | P7, P11 playtest | **done** in engine `4fd9999` (Wave 2B-7b, pinned): targets are kept but not shown |
| `fight` that wins large battles (Hoover Dam, the Purifier, the Pitt) | NV1, P3, P6 | **done** in engine `4fd9999`: instant playback while `fight` runs (150 critters in about 80 ticks), a stricter `won`, no ally-fire cascade; one `fight` per map. Scenarios with `fight` are re-run at the re-pin |
| A critter leaving its map (gap P) | P10, followers | after P10's audit, with the companion commands |
| Critters sleeping (gap F, sleep only) | P9, perks that act on sleeping critters | **done** in engine `0d91114` (Wave 2B-7a, pinned): `mod_set_sleeping` `0x830F`, `mod_is_sleeping` `0x8310` |
| Greyed failed skill options (gap G) | P9 | accepted difference (owner, 2026-12-20): shown with a "25/50" label, selectable |
| Eating and sitting at furniture (gap F, the rest) | P9 | accepted difference: the critter stands at its place |

## 8. How the work runs

- **Order:**
  1. P0.
  2. Lane NV, Lane FO3-map and Lane DLC (P1) in parallel.
  3. P2 (barks) and P3 (Fallout 3 main quest) after P1. P4 comes in as soon
     as a route needs it.
  4. Then P5, P6 and P7 alongside P9.
  5. P8 and P10 when the engine results arrive.
  6. P11 and P12 last.
- **Subagents:** at most 6. Each has a disjoint list of files, and none
  creates a `target/agent-*` directory. The lead runs the gates and
  integrates the contracts and beta text.
- **Every checkpoint:**
  1. Run all scenarios: `out/collab/tools/run-scenarios.sh`.
  2. Run the gate with `GATE_REQUIRE_REAL=1`. It includes the Goodsprings
     and Saloon byte identity.
  3. Rebuild both worlds when the layer or the transpiler changes.
  4. Write the §10 row and a local commit (the owner asks for the commit),
     staged by name, with no push.
- **Rules kept:**
  - no edits to vault-engine;
  - the clean-room wall;
  - rules from the data, no quest, map or form ids in code;
  - baselines are never refreshed without the owner;
  - no game assets, voice files or converted output in git.

## 9. Scope and accepted differences

**Owner decisions (2026-12-20):**
- **DLC:** in scope, same parity level as the base game: every installed
  story DLC and item pack.
- **Barks:** included, as Fallout 2 floating text. This reverses owner
  decision 14.
- **Endings:** all branches and variants; the cheapest New Vegas branch
  first.
- **Voice:** through the engine's `.ogg` modding support. No audio
  converter; the converter only maps and copies voice files (no lip
  timing: §P8).
- **Engine work:** done by the engine worker, who brings the results back.
- **Plan and re-pin:** revision 2.1 approved, and the converter re-pinned to
  engine `132c0b0`.
- **Greyed skill options (gap G):** accepted as a "25/50" label.
- **Sleeping critters (gap F):** needed, because perks act on them; handed
  to the engine worker. Eating and sitting stay standing.

**Proposed defaults (owner to confirm):**
- **Hardcore mode, crafting and workbenches (New Vegas):** in scope, after
  P7.
- **Real-time combat and VATS-only differences:** accepted as turn-based.
- **3D-only effects:** accepted, provided their gameplay effect is kept.
  This covers camera work, cinematics and animation-only `PlayGroup`.

## 10. Checkpoint log

| Date | Checkpoint | Commit | Evidence | Scoreboard |
|---|---|---|---|---|
| 2026-12-20 | Baseline (base masters only) | `4f147e0` | gate PASS (1,747 tests), 25/25 scenarios | §2 |
| 2026-12-20 | Re-pin to engine `132c0b0` (owner go-ahead) | uncommitted | gate PASS on HEAD plus the re-pin alone (1,747 tests, Goodsprings 6,866 and Saloon 1,117 files identical); 25/25 committed scenarios pass on rebuilt worlds | unchanged |
| 2026-12-20 | Re-pin to engine `4fd9999` (owner go-ahead) | uncommitted | gate PASS on HEAD plus the re-pin alone (1,747 tests, Goodsprings 6,866 and Saloon 1,117 files identical); 25/25 scenarios pass with the 2B-7 engine on the layer-17 worlds | unchanged |
| 2026-12-21 | Parity wave 1: P0, P1.1 and P1.4 in code (base-only default), lanes FO3-map and DLC, transpiler fix16, `layer-19` | `9a0403c` | gate PASS (1,795 tests, Goodsprings 6,866 and Saloon 1,117 files identical); 25/25 scenarios on rebuilt worlds with engine `4fd9999` (`out/wave-n3b/lead/n9c`); full-load worlds build with 0 errors (FO3 739 maps, FNV 705), every base map keeps its stem; three scenario checks corrected to the source (the Primm deserters spawn two days after the new sheriff; Captain Graham waits in the observation deck), each with its reason in the step | reached placements FO3 612 → 614, NV 721 → 731 of the dimension-8 sample; dimension 4: NV 135 of 769 steps, FO3 177 of 817 |
| 2026-12-21 | Lane B's five patches (P1.2 world-map skips and markers, F3.x DLC rigs, P8 copy-only voice, F1.2's rest, sandbox flag names) on top of `9a0403c`; `layer-20` | `a09c4e2` | gate PASS (1,808 tests, byte identity unchanged); 25/25 on rebuilt `layer-20` worlds (run n10, superseded by n11) | |
| 2026-12-21 | Re-pin to engine `f4ca1e8` (Wave 2B-8: chained Ogg, MP3); P8 chains narration clips and copies MP3 music | `a09c4e2` | gate PASS (1,811 tests, byte identity unchanged); 25/25 on rebuilt `layer-21` worlds with Lane B's F1.3 district split (`out/wave-n3b/lead/n11`) | every `.mp3` track opens in the engine (FO3 124, NV 252); a three-clip NV narration chains to the sum of its clips |
| 2026-12-21 | Lane B patch 7: voice index, narration and music in whole-world builds (P8 wiring); `layer-22`. Gap U written and parked: Vault 101's diner is too small for solid guests | `cc218fc` | gate PASS (1,813 tests, byte identity unchanged); 25/25 on rebuilt worlds (`n16`) |
| 2026-12-21 | Lane B patch 8 (P1.3): DLC items, leveled lists, list additions at run time; `layer-30`, fix18 | `3122fb0` | gate PASS (1,819 tests, byte identity unchanged); 25/25 on rebuilt worlds (`n17`), base masters only |
| 2026-12-22 | Lane B patch 9 (F1.1 and gap U): Vault 101 split per wing, the party solid and visible, CG02 stage 42. New Vegas v10 to Caesar at the Fort (VMQ02 5). `SetEnemy` with the neutral flag makes peace (the very aggressive still attack); voice notes hidden in dialogue; an outdoor map with a door joins the area its interior belongs to (the Fort's weather station, three Hoover Dam maps, two others); `layer-32`, fix21 | `7a4c57e` (pull request 4) | PASS, 1,831 tests, 25/25 |
| 2026-12-22 | New Vegas v11: the Fort's bunker, Benny and Caesar's next order (`VMQ02` 10). `fight` steps take `expect` `alive` and `repeat` | `7e32b14` (pull request 5) | gate PASS (1,832 tests), 25/25 on the worlds of pull request 4 |
| 2026-12-22 | Lane B patch 10 (P1.5): all 25 scenarios pass with every DLC loaded in both games; enable parents in other cells, quest polls free of the load order. New Vegas v12: Mr. House cut off, the Boomers next (`VMQ02` 20). Nooks behind doors on their room's floor; key codes in words. `layer-34`, fix23 | `773037e` (pull request 6) | gate PASS (1,838 tests), 25/25 |
| 2026-12-22 | A way out of the 17 interiors entered from the town map (8 New Vegas, 9 Fallout 3); test-build enemies can use their weapons; `fight` steps may end a standstill by key. New Vegas v13. `layer-36`, `logic-only-3` | `3d3c263` (pull request 7) | gate PASS (1,839 tests), 25/25 |
| 2026-12-22 | New Vegas v14: the Boomers' trust earned (`VMS15` 30), Pearl, Loyal and the ballast (objective 40). Only the played run changed | `de8c899` (pull request 8) | gate PASS (1,839 tests); the changed scenario passes |
| 2026-12-22 | Lane B patch 11 (F3.1): Fallout 3 played from Vault 101 to Megaton, 67 of 256 main-quest stages; `OnHitWith`, wings of an interior, `MoveTo` across storeys (`layer-37`, fix24). New Vegas v15: the bomber raised. Objects that switch themselves keep their state; weapons with `OnFire` become gadgets (fix25, `catalogue-4`) | `b8baa55` (pull request 9) | gate PASS (1,857 tests), 25/25 |
| 2026-12-23 | Patrol points run their scripts and topics; Lane B patch 12 (sky decks, world exits that split no room; `layer-38`); objects that start disabled are placed hidden, presence copies on the map that shows their place (`layer-39`); a map entered again brings itself up to date, hidden people neither see nor fight, timers in trigger volumes, `set X to GetActionRef`, and factions and perks asked of whoever acted (fix26, fix28). Fallout 3's played opening answers Amata and fights its way out of the Vault. Engine pin `0e86c7d` (2B-9) | this pull request | see the pull request |

## 11. Risks

- **Load budget.** DLC items and barks both grow programs toward the
  engine's load-time step budget, as the item table did this wave.
  Dimension 11 tracks it; shared procedures and message files keep it
  down.
- **DLC overrides change base scenarios.** That is expected, and P1.5
  re-verifies them. Each changed check is recorded with its reason, never
  dropped.
- **Large fights** may be beyond the replay `fight` step. They go on the
  engine list early, during NV1.1.
- **Map windows** (F1.3) may need a district split. That changes map
  layouts and may move the goldens, so it needs owner review.
- **Run length.** A played run from a new game grows long, already 72 s
  for New Vegas v9. With four branches and the DLC, save and load in
  `test-story` becomes important (engine list).
- **Sleep before P7.** Perks and side quests that act on sleeping critters
  wait for the sleep brief's result; until then `GetSleeping` stays a
  reported fallback (0).
