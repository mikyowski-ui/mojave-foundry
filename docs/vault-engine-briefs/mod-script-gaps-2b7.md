# Owner brief: five mod-scripting gaps (after Engine Wave 2B-6)

Basis: `vault-engine` at revision `132c0b0`. Specifications: SPEC-005
(`critter_injure`), SPEC-006 §3 (map load and the map-update event),
SPEC-008 §3.8 and SPEC-018 §5.9 / §8.7 (the quest table and the Pip-Boy),
SPEC-014 (town map and world map), SPEC-021 §3 (`fight`), SPEC-024a §7
(manifest scripting words).

Tags as in the other briefs: `[Must-match]`, `[May-improve]`,
`[Safe rule]`. Every item changes nothing for a game or mod that does not
use it: existing replay digests, state hashes and oracle vectors stay as
they are. New words sit with manifest scripting on, like `0x830C` to
`0x830E`; their numbers are the engine chat's choice. The sleep brief
(`critter-sleep.md`) is separate. The items are in priority order.

## 1. Run the map-update scripts now

**Today.** A mod that shows or hides objects as a group re-evaluates its
groups in `map_enter_p_proc` and `map_update_p_proc`. The map-update event
comes 600 ticks after map load and then on its own schedule (SPEC-006), so
a change a script makes mid-map shows up to a minute late on other
objects. A critter that should appear when a group turns on mid-map stays
hidden until the player re-enters the map.

**Asked.** A word `mod_request_map_update()`. It schedules one
`map_update_p_proc` broadcast on the current map, run as SPEC-006 step 9
runs it (map script first, then the others in stored order), after the
calling procedure returns and before the next frame's scripts. It is never
run re-entrantly from inside a broadcast. Two requests in the same frame
run one broadcast. It does not move the scheduled map-update event.
Pushes 1 when scheduled, 0 when no map is loaded. `[Must-match]` once
chosen.

## 2. Heal a crippled limb or blindness from a script

**Today.** `critter_injure` (SPEC-005) only sets the cripple and blind
bits (`0x7C`). No word clears them, so a mod's doctor or healing item
cannot restore a limb.

**Asked.** A word `mod_critter_heal_injury(critter, mask)`. It clears
`mask & 0x7C` in the critter's combat-result flags, refreshes the player's
equipment display as `critter_injure` does, and pushes the bits it
cleared. It does nothing to a null or dead critter (`[Safe rule]`, pushes
0).

## 3. Per-quest log text in the Pip-Boy

**Today.** The quest table (SPEC-018 §8.7) gives each quest one line,
shown by a campaign global against its display and completed thresholds.
A mod whose quests have stages can show the quest's name and whether it
is done, but not what the player learned at each stage.

**Asked.** An optional per-quest log, data-driven, for example a
`[[quest_log]]` manifest table: quest row number, campaign global, minimum
value, and a message (file and line). Selecting a quest in the Pip-Boy
shows, under its line, every log row whose global is at or above its
minimum, in table order. Quests with no rows look exactly as today. Text
wraps and pages with the Pip-Boy's existing rules. `[May-improve]` the
layout.

## 4. Objective markers on the town map and world map

**Today.** Nothing marks where a quest objective is. A mod can only name
the place in text.

**Asked.** A small marker set, saved with the game:
- `mod_marker_set(id, map, elevation, hex)`, where `map` is a map number,
  and `mod_marker_clear(id)`;
- the town map (automap) of that map and elevation shows the marker at the
  hex;
- the world map shows it on the area that holds the map.
A marker on a map the player has not seen shows on the world map only. Up
to a fixed number of markers (proposed 32); setting past the limit pushes
0. `[May-improve]` the art (a default mark is fine).

## 5. Large battles in the replay `fight` command (heads-up)

The converted games end in battles larger than any the `fight` command has
run. The converter will send the exact failing fights with their report
rows as each played run reaches them. These are the sizes to expect, so
the engine chat can test the scale with synthetic maps first:

| Shape | Critters |
|---|---|
| Player and an allied team against another team, over several adjoining maps | about 300 on the enemy side, more than 100 placed on each map |
| Player alone against a fortified team with turrets | 46 critters and 5 turrets |
| Player against a gang among neutral bystanders | about 25 hostile among 40 or more neutral |
| Player against one strong team | 15 to 25 |

Questions:
- Does one combat with 100 or more participants finish within the step's
  time limit (`max_ticks`, default 6000)? If not, what limit, or what
  change, is needed?
- Does `fight` keep the player's allies fighting on the player's side, and
  leave neutral bystanders alone?

## 6. Later: a critter leaving its map

When the converter's companion audit is done, it will ask for a critter
that walks off one map and arrives on another (followers and companions).
Not needed yet.
