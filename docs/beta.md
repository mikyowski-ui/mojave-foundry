# First playable beta: definition and checklist

Status: **draft for the owner** (2026-12-15). Lane A (Claude) wrote it from
the project's state on that day. The owner confirms or changes each item
marked **Decision**.

## 1. Why a definition

Pass 2 defined "playable" for one slice (simulation-layer-spec §1.2). Since
then, both main storylines pass as automated scenarios on whole-world
builds (23 scenarios, `scripts/story/`). Those scenarios are not play: 310
of their 957 actions are **shortcuts**. A shortcut is a step a player
cannot take:

| Game | Actions | Shortcuts | Most used |
|---|---:|---:|---|
| New Vegas | 465 | 133 | `set_global` 50, `teleport` 46, `set_quest_stage` 17 |
| Fallout 3 | 492 | 177 | `set_global` 52, `set_quest_stage` 41, `teleport` 36, `kill` 22 |

Each shortcut either skips walking or stands in for something the build
cannot do yet. The New Vegas act 1 run, for example, skips the whole
character creation by setting `VCG01` to stage 110. The beta bar is
therefore measured on **played runs**: scenarios with no shortcuts.

## 2. Measuring: played runs

- `"no_shortcuts": true` in a scenario makes `test-story` refuse every
  shortcut step when it loads the file (contracts §13.3). The shortcut
  `do` words are `teleport`, `goto_map`, `set_skill`, `give_item`,
  `equip_item`, `unequip_item`, `kill`, `set_global`, `set_quest_stage`
  and `set_area_known`.
- Every `test-story` table now ends with `shortcuts: <n> of <m> steps
  (...)`, or `shortcuts: none (a played run)`.
- `exit` is allowed and sends no debug teleport in a played run: it walks
  onto the exit grid (contracts §13.3), and fails when the map did not
  change. A scenario that is not a played run has each `exit` and
  `travel_area` teleport of more than 3 hexes counted as `exit teleport`.
- `test-story` starts every run from a new game and cannot load a save,
  so a played run is **one continuous scenario**. It grows a part at a
  time, and each part's first failing check is the next work item.
- The first one is `scripts/story/fnv_beta_played_opening.json`. Its
  baseline is in §6.

## 3. Milestone B1: internal beta (one storyline, played)

**Decision:** New Vegas first. Its main-quest scenarios need fewer
shortcuts, and its act 1 is mostly played already.

| # | Criterion | How it is checked |
|---|---|---|
| B1.1 | A new game reaches an ending of the New Vegas main quest with no shortcut, on one of the four branches | the played run passes from a new game to the endgame slideshow |
| B1.2 | Character creation is played: name, face, S.P.E.C.I.A.L., tag skills, traits | the played run's opening part passes |
| B1.3 | Zero script refusals and zero engine errors over the played run | `assert_zero_refusals` at each part, plus the run's `engine` row |
| B1.4 | The endings show: pictures and subtitles for the slides the run earned | `data/endgame.txt` rows, `mojave-convert slides` output, a captured frame |
| B1.5 | No regressions: every scenario with shortcuts still passes | the 23-scenario run |
| B1.6 | The gate passes on the joint commit | `scripts/gate.sh` |
| B1.7 | The owner plays the first hour (Goodsprings to Primm) on the desktop build and logs what blocks play | a list in `out/`. **Decision:** whether a human session is required |
| B1.8 | Known gaps are listed and accepted | §5 |

Fights the layer cannot stage yet (creatures without rigged art) are the
one allowed exception. A played run that must pass one marks it as a
gap, not a shortcut.

## 4. Milestone B2: wider beta

| # | Criterion |
|---|---|
| B2.1 | B1 on Fallout 3 as well: a played run from Vault 101 to the Purifier and the ending videos' stills |
| B2.2 | The other three New Vegas branches reach their endings in played runs |
| B2.3 | A named sample of side quests per game is played to completion. **Decision:** which ones |
| B2.4 | Companions follow, fight and talk (out of scope until now) |
| B2.5 | Narration and voice: endings narrated, voiced lines played. This needs engine `.ogg` support or an ACM step |
| B2.6 | Stability: the engine's autoplay bot runs several hours on each world with zero crashes and zero stuck loops |
| B2.7 | A tester can install it: one command from the installs to a runnable layer, plus a short guide (`docs/running.md`) |

## 5. Known gaps today (to accept or close)

- **Karma display.** `RewardKarma` lowers, but the engine shows no karma
  change. This is an engine item, handled in another chat.
- **Narration.** The slides show stills and subtitles only. There is no
  `.acm` encoder yet, and the engine has no `.ogg` narration.
- **Fallout 3 ending subtitles.** The ending videos' text lines are not
  paired reliably.
- **Fallout 3 act 3.** One scenario step is a placeholder (Sarah, MQ11),
  and the Vault 87 capture trigger is still open.
- **Fights.** 22 Fallout 3 fights are stood in by `kill` steps, for
  creatures without rigged art.
- **Engine pin.** The converter is pinned to engine `0e86c7d` (Engine
  Wave 2B-9; before it `f4ca1e8`, Engine Wave 2B-8, and `4fd9999`, Engine
  Waves 2B-7a and 2B-7b, 2026-12-20: sleeping critters, the map-update
  request, injury healing, per-quest logs, objective markers, `fight` at
  scale; before it `132c0b0`, Engine Wave 2B-6, 2026-12-20: voice for speakers with no talking head and
  voiced barks, positioned sounds, the karma word, `test-story` save and
  load; before it `49cf3d0`, the `fight` command attacks only critters
  hostile to the player, `3b6bc25`, the replay `fight` command, and
  `9f44336`, the character-editor word); re-pinning needs the owner.

## 6. Baseline (2026-12-15)

The played opening's first run is recorded below. Each later run adds a
line.

**Correction, 2026-12-23: the rows below up to that date are not fully
walked, and their fights were too easy.**

- *Hidden teleports.* The `exit` and `travel_area` steps put the player beside
  the exit grid by a debug teleport, on every map between the player and the
  world map. The line "shortcuts: none" did not count them. Measured from
  where the player really stood, 17 of the 45 in New Vegas v16 moved the
  player 4 hexes or more (up to 94), and the one in the Fallout 3 opening about
  40. The quest stages, dialogue, items and the ways in were played; those
  ways out were not.
- *Fleeing enemies.* Everyone not hostile by the records had an AI packet that
  flees below 100 hit points. Fights against people a script turned hostile
  prove nothing about strength or gear. Most creatures stood friendly.
- All three are being repaired. The runs are to be walked to every grid and
  fought again on the corrected worlds; a row counts as "no shortcuts" again
  only from then on.

| Date | Played run | Reached | First failing check |
|---|---|---|---|
| 2026-12-15 | `fnv_beta_played_opening` v0 | the new game in Doc Mitchell's house: 0 refusals, 0 engine errors | step 3: `VCG01` stays at stage 0. The opening never starts |
| 2026-12-15 | `fnv_beta_played_opening` v1 (engine `9f44336`) | the whole opening in Doc Mitchell's house: hand-off, the character editor (Done), the vigor tester, the couch, the psych test (31 answers), traits and farewell, to `VCG01` stage 110 (the player may leave); 19 of 19 checks, 0 refusals, 0 engine errors | none |
| 2026-12-15 | `fnv_beta_played_opening` v2 | the opening to its end: through the exit trigger (115), Doc's farewell (he greets the player beside his exit marker; 10 answers), `VCG01` stage 200, `VMQ01` stage 10, out to Goodsprings by the front door's exit grid; 24 of 24 checks, 0 refusals, 0 engine errors | none |
| 2026-12-16 | `fnv_beta_played_opening` v3 | on from v2 through Goodsprings and to Primm, as the act 1 scenario plays it with its shortcuts taken out: Sunny Smiles (`VCG02` 10, 20, the rifle ammunition), world map travel to Primm, into Vikki and Vance; each exit walked to first; 40 of 40 checks, 0 refusals, 0 engine errors | none (the run stops where the next gap starts) |
| 2026-12-16 | `fnv_beta_played_opening` v4 | on from v3 in Primm: down Vikki and Vance's stairs (`exit` `to_elevation`), Johnson Nash's own greeting first (`VMQ01` objective 34), then the ex-NCR deserters' greeting (`VVConvState` 1, left with Esc), up the stairs, out to Primm and into the Bison Steve hotel; 44 of 44 checks, 0 refusals, 0 engine errors | none (stops before Deputy Beagle's Speech check) |
| 2026-12-16 | `fnv_beta_played_opening` v5 (engine `3b6bc25`) | on from v4: the convicts' attack in the Bison Steve hotel, fought by the played `fight` step (won, 6 rounds, HP 30, 5 killed); 46/46, no shortcuts | the walk on to Deputy Beagle: "You cannot get there" (work list 6) |
| 2026-12-16 | `fnv_beta_played_opening` v6 | on from v5 to the hex beside Deputy Beagle: walks of 15 steps or fewer, the kitchen's east door opened from beside it, a second fight (won, 3 rounds); no shortcuts | two convicts still in combat; a third fight kills Beagle too (engine brief addendum 1) |
| 2026-12-16 | `fnv_beta_played_opening` v7 (engine `49cf3d0`) | on from v6: a third fight (won, 6 rounds, HP 21, 1 killed) that leaves Deputy Beagle alive; Beagle freed without the Speech check ("I'll set you free now", then "Stick with me!"), then asked about the man in the checkered suit; Novac unknown before and known after; 56/56, 0 refusals, no shortcuts | none (stops after Beagle) |
| 2026-12-20 | `fnv_beta_played_opening` v8 (layer-16) | on from v7: world map travel to Novac, into Manny's room and his terminal (unlocked in the data: "Message: Khan Hospitality" sets `VMQ01` 50, Boulder City known; no Science check), Boulder City (Lieutenant Monroe's greeting by the ruins door), the ruins and the Khan hideout, Jessup (`VMQ01` 100, `VMQTops` 10, Freeside known), Freeside and the Strip's North Gate, to the hex beside the gate's Securitron; every hop 15 steps or fewer and off every exit grid; 83/83, 0 refusals, no shortcuts | the gate's credit check (2,000 caps): no played route for premade 0 (owner decision, work list 6; answered in v9) |
| 2026-12-20 | `fnv_beta_played_opening` v9 (layer-17) | on from v8: the character is made in the editor by `click` steps (premade 0 with Gifted traded for Skilled, Agility 8 and Luck 3, Melee Weapons, Speech and Barter tagged in place of Small Guns and Throwing: Speech 61, Barter 56, 9 action points); the gate's credit check passed with a played passport: Francine Garret's Debt Collector job (Barter 35, a 50/50 cut), Grecks' 138 caps, Santiago's 256 (Speech 50), Ralph's counterfeit passport (Speech 50, Barter 50: 375 caps), the Securitron's "[Passport]" line; then onto the Strip, into the Tops, Benny (`VMQTops` 20, the Presidential Suite key) and the inner door (Benny flees, `VMQTops` objective 40); 130/130, 0 refusals, no shortcuts | none (stops on the Strip after Benny's flight) |
| 2026-12-22 | `fnv_beta_played_opening` v10 (layer-32) | on from v9: on the Strip Vulpes Inculta brings Caesar's invitation (`VMQ02` 1) and an NCR courier Ambassador Crocker's note; world map travel to Cottonwood Cove, on foot to the dock, and Cursor Lucullus's barge to the Fort (`VMQ02` 2); disarmed at the gate, up through the camp on foot to Caesar's tent; two talks: he meets the player (`VMQ02` 3), then orders the old bunker destroyed and hands over the Platinum Chip (`VMQ02` 5) | Caesar's "What do I have to do?" has no reply in the game's records, so his first talk ends there and the second goes on. Found on the way: `SetEnemy <faction> PlayerFaction 1 1` read as war instead of peace; voice notes shown in dialogue |
| 2026-12-22 | `fo3_beta_played_opening` v5 (layer-32) | the birthday party with every guest visible, on foot down the stairwell to the reactor level, Jonas (`CG02` 42) | none up to Jonas |
| 2026-12-22 | `fnv_beta_played_opening` v11 (layer-32) | on from v10: by the Fort's town map to the old building, weapons back from the guard, the chip in its console, down the hatch; the bunker's robots fought floor by floor, the Securitrons upgraded at the main console (`VMQ02` 7) and out again; Caesar gives him Benny, who is crucified, then orders Mr. House killed (`VMQ02` 10) | Two things in the engine (requests C and D of the engine report): after the barge the town-map grid shows Cottonwood Cove's town map until the Fort is entered from the world map; turrets walk in a fight and can plug a corridor, so fights restart without end. This build has no creature art, so the robots hardly hit back: the fights here say nothing about their difficulty |
| 2026-12-22 | `fnv_beta_played_opening` v12 (layer-34) | on from v11: the Lucky 38 VIP keycard from the H&H Tools Factory's office, the Lucky 38's lift to the penthouse, both terminals opened with the keycard, Mr. House's private lift, his chamber unsealed and he himself cut off (`VMQ02` 15); Caesar's next order, the Boomers (`VMQ02` 20) | Fixed on the way: the private lift stood on another elevation than its room; help texts showed raw key codes. Left: the factory's stairs down cover the corridor to the stairs up, so the way to the office goes through the lower floor; House's Securitrons hardly hit back in a build without creature art |
| 2026-12-22 | `fnv_beta_played_opening` v13 (layer-36) | the same route against enemies that can shoot (before, the test build's people had no armed animations): a rest until noon before Francine, combat ended by key at a standstill (`end_combat`); 318 of 318 checks | none up to `VMQ02` 20. Open: 16 attacks in the Bison Steve fights are refused for missing art (weapon type 0); not traced |
| 2026-12-22 | `fnv_beta_played_opening` v14 (layer-36) | on from v13: scrap metal from the Fort and Cerulean Robotics, Nellis's gate, Mother Pearl, the scrap to Jack, Doctor raised to 40 with unspent skill points, one of Argyll's patients treated: the Boomers' trust (`VMS15` 30), then Pearl and Loyal, who hands over the ballast (objective 40) | none up to objective 40. Found on the way: scripts and lines on patrol points are not extracted (New Vegas 106 and 14, Fallout 3 5 lines), so Pete never tells his story; a click on an unconscious person opens the loot screen, not its script |
| 2026-12-22 | `fnv_beta_played_opening` v15 (layer-37, fix25) | on from v14: the wreck in Lake Mead, both ballasts, the shore, and Loyal's detonator used from the hand: the bomber rises (`VMS15` 40); 373 of 373 checks | none up to `VMS15` 40 |
| 2026-12-23 | `fnv_beta_played_opening` v16 (layer-39, fix28) | the same route on a world where scripts know who acted: the NCR courier now reaches the player before Vulpes, and the Securitron fight on the Lucky 38's penthouse floor ends before the stairs; 380 of 380 checks, no shortcuts | Fixed on the way: the Strip gate's guards attacked a cleared player, because `GetInFaction` of whoever acted read 0. Open: the penthouse has a world-map exit the source does not have |
| 2026-12-22 | `fo3_beta_played_opening` (layer-37, fix24; Lane B) | from Jonas on: the BB gun lesson, the G.O.A.T., the escape from Vault 101 and out to Megaton; 82 of 82 checks, no shortcuts; played main-quest stages 36 to 67 of 256 | see `scripts/story/fo3_beta_played_opening.json` |
| 2026-12-23 | `fo3_beta_played_opening` (layer-39, fix28) | the same route with Amata answered in the bedroom (`CG04` 8, her pistol taken and put in hand) and the radroaches and guards fought on the way out; 227 of 227 checks, no shortcuts | Before `set X to GetActionRef` and the map entry fixes her talk never opened, so the inventory stayed locked for the rest of the game. Open: she gives 36 packs of 10mm, not 36 rounds |

Work list from v0, in order:

1. **New-game hand-off** (done 2026-12-15, contracts §11.19).
   - `VCG01` is a start-game quest, but only the last stage of `VCG00`
     (the intro cinematic) sets its opening stage 0. The source engine
     starts `VCG00` from its own new-game code, which is not in the data.
     The converted game starts in Doc Mitchell's house and never plays the
     cinematic.
   - Proposed general rule: at a new game, set stage 0 of a start-game
     quest when every setter of that stage is in a quest that nothing in
     the data starts.
2. **Character-creation menus** (done 2026-12-15, contracts §11.20,
   engine `9f44336`).
   - The opening's stages call `GetPlayerName`, `ShowRaceMenu`,
     `SetTagSkills` and `ShowTraitMenu`, and the vigor tester's script
     drives S.P.E.C.I.A.L.
   - **Owner decision (2026-12-15):** these open the engine's own
     character screen.
   - The pinned engine has that screen (the in-game one, and the new-game
     editor), but no script word that opens it. That is an engine request,
     handled in the engine chat, not in this repository.
   - The request, in short: a word that opens the character editor as a
     modal screen from a script (name, S.P.E.C.I.A.L., tag skills,
     traits). The calling program waits until the screen closes, as
     `mod_reader_open` does.
   - Done: the first menu call opens the editor (`mod_character_editor`
     mode 0) once; Done sets `MF_ACTOR_CHARGEN_DONE`, and later menu calls
     do nothing. `MenuMode 1036` runs as the face menu's close.
3. **Sitting** (done 2026-12-15, contracts §11.21):
   `IsCurrentFurnitureRef` reads the sitting model, so the couch and
   Doc's chair start the psych test.
4. **Leaving the house** (done 2026-12-15, v2). Doc's farewell is a
   dialogue package at his exit marker by the door: he walks there and
   greets the player once they stand within two hexes for three seconds
   (contracts §11.16). A scenario's `walk` `near` an actor goes to the
   actor's placed position, not where a package has taken him, so the run
   walks to a hex beside the marker.
5. **Goodsprings to Primm** (done 2026-12-16, v3).
6. Next, the act 1 scenario's own shortcuts past Primm, each a gap for
   the played run:
   - **Floors within a map** (done 2026-12-16, v4). Vikki and Vance's
     stairs are exit grids between elevations 0 and 1, and a scenario
     `exit` with `to_elevation` takes them. In the played run Johnson
     Nash's own greeting opens before the deserters'; the run answers his,
     then theirs. Open: a walk across Bison Steve's lobby to Deputy Beagle
     stops short (hex 14104 of 23276); he is shown, and a `talk` walks the
     rest.
   - **Combat** (done 2026-12-16, v5). Bison Steve's convicts attack
     once the player walks in; the game goes to turn-based combat. Owner
     decision: the engine's own tactician, not planned attack records.
     Engine `3b6bc25` added the replay `fight` command, and scenarios have
     a played `fight` step (contracts, the step table) that checks the
     player comes out alive. In v5 the tactician wins in 6 rounds: player
     HP 30, 5 of the 8 convicts killed.
   - **The route to Beagle** (done 2026-12-16, v6). The walk search has
     a step cap, so long walks stop short ("You cannot get there"); the
     route is walked in hops of 15 steps or fewer down the east dining
     hall, through the kitchen's east door (opened from beside it). The
     convicts fight in three groups: v6 fights twice (6 rounds, then 3)
     and reaches the hex beside Beagle with two convicts still in combat.
   - **The tactician kills the hostage** (found and fixed 2026-12-16).
     With engine `3b6bc25` a third `fight` killed the last convicts, then
     Deputy Beagle: the tactician attacked any combatant not on the
     player's team. Engine `49cf3d0` (from
     `out/collab/engine-brief-replay-combat-addendum-1.md`) attacks only
     critters hostile to the player; in v7 the third fight wins with
     Beagle alive.
   - **Beagle without the Speech check** (done 2026-12-16, v7). "I'll
     set you free now" (`BeagleHostageLetGo`), then "Stick with me!" (no
     check; the Speech 25 line fails at 23) frees him; talked to again,
     the line about the man in the checkered suit reveals Novac.
   - **The world-map exit beside the arrival** (found and fixed
     2026-12-19, `layer-15`). On Novac, the ruins, Freeside and the Strip
     the world-map exit grid stood on the arrival hex's ring, so the first
     step off the arrival left for the world map. It is placed again off
     the ring (contracts §14.10).
   - **Skill checks** (done 2026-12-20, v8). Manny's terminal is unlocked
     in the data, so act 1's Science 50 did nothing; v8 uses it as is.
     Beagle was done without Speech in v7.
   - **Teleports beside people** (done to the Strip gate, v8). Manny's
     terminal, Jessup and the Securitron are walked to; Lieutenant Monroe
     greets the player who walks up beside the ruins door, and the
     greeting must be left before the exit.
   - **Caps** (done 2026-12-20, v9; owner: no skips). The gate's credit
     check needs 2,000 caps; the run shows a passport instead. Francine
     Garret's Debt Collector job pays for Grecks (138 caps) and Santiago
     (256, Speech 50); Ralph sells the counterfeit passport for 375 with
     Speech 50 and Barter 50. Grecks' debt lines show only while he carries
     his bag of caps, which needed hidden people to carry their kit
     (`layer-17`, contracts §14.10). Routes: `out/collab/n7-nv-played-routes.md`.
   - **Benny and the Tops** (done 2026-12-20, v9): walks by hex (Benny's
     placed copy is on another floor), no skill check; the inner door
     makes him flee.
   - **Custom character (B1.2)** (done 2026-12-20, v9). The editor is
     played by `click` steps (contracts §13.3): premade 0 alone dies at
     Bison Steve, and Gifted's loss costs an action point, so Agility goes
     up to 8 and Luck down to 3.

### Fallout 3 (B2.1), started 2026-12-16

`scripts/story/fo3_beta_played_opening.json`, no shortcuts. v0 stopped
at once: the birth quest `CG00` stayed at stage 0. The source starts it
from its own new-game code, and no start-enabled opening follows from
it, so §11.19's rule found nothing. The rule now also takes a quest that
only its own code starts from nothing, when no opening follows (contracts
§11.19). With it, a new game sets `CG00`'s stage 0. That stage moves the
player from the layer's start map `vault101` to the birth room's map
`vault115`, and the quest reaches stage 5. A game that starts on another
map (the act scenarios start mid-campaign, in Megaton or Vault 101's
later rooms) does not run it: the hand-off is limited to the layer's
start map.

v2 (2026-12-20, Wave N+7): the birth (`CG00` 20, 40, 100; the sex and
race menus open the character editor, left with Done), the toddler scene
(`CG01` 10 to 100) and the birthday party (`CG02` 10, 12, the presents,
the cake 15 and 16) to stage 35, the intercom's beep; 20/20, 0 refusals,
no shortcuts. Lowering added for it: `OnPackageDone` at completion only,
once-per-day packages, `ShowSPECIALBookMenu`, talking activators
(contracts §11.17, §11.20). Next:
- **Stage 36.** Dad's travel to the intercom marker (hex 26286, where a
  security guard is placed) never completes; he stays by the counter.
  Pathing round the counter, the guard on the goal hex, or his party
  seat.
- **Stanley's present** (stage 23): he stands behind the counter on a hex
  the player cannot reach; the party goes on by its failsafe timer.
- Generic `MenuMode` blocks (`CG00` 61, 62; not needed for the chain) and
  raw key-binding tokens in message text (`&sUActnMenumode;`).
Lane B is checking whether the layer's start should be the birth cell.

v3 (2026-12-20, Wave N+8): past the intercom, no shortcuts. Dad walks
past the player standing in the diner's one-hex aisle to the intercom
(stage 36, contracts §11.17 stuck walks), Jonas answers and Dad says his
own goodbye rather than a shared Citadel line (38, line choice by quest),
and closing Dad's greeting sends the player after him (40); 24/24,
0 refusals. The run ends outside the diner. Next:
- **Jonas (stage 42)** is on the reactor level (elevation 1, hex 30495)
  and cannot be reached on foot: the stairwell door's exit grids lead to a
  closed 3-hex pocket by its partner door, and the real stairs up sit in an
  isolated 6-hex pocket (both in the `Vault101d` cell; map-builder or the
  door linking).
- Stevie Mack, Susie Mack and Christine Kendall show although they start
  disabled and no script names them (a map-stage hidden flag).
