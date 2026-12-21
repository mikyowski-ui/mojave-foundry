# Owner brief: sleeping critters

Basis: `vault-engine` at revision `132c0b0` (Engine Wave 2B-6).
Specifications this touches: SPEC-007 (critter animation, to-hit),
SPEC-009 (combat-result flags, who joins combat), SPEC-013 (steal mode,
what a click on a critter does), SPEC-021 (state hash, replay checks),
SPEC-024a §7 (manifest scripting words).

Owner decision (2026-12-20): non-player critters sleeping is needed,
because player perks act on sleeping critters. Eating at furniture is not
part of this brief.

Tags: `[Must-match]` must be exactly as stated and changes nothing for a
game where no critter sleeps; `[May-improve]` an implementation freedom
that changes no stated result; `[Safe rule]` what the engine does with
data it cannot honour. Every choice marked "proposed" is the engine
chat's to make; record it as a decision.

## 1. Purpose

A mod schedules critters to go to bed at night. While one sleeps it lies
down, does not notice the player, and can be robbed or attacked unaware.
A mod's perks and dialogue read that state: a perk may let a sneaking
player kill a sleeping critter outright, and a line may differ when the
player wakes someone. Today the engine has no such state. The nearest one,
knocked out (combat-result flag `0x01`), cannot be set by a script
(`critter_injure` takes the cripple bits `0x7C` only), ends on the
critter's next combat turn, and makes a click loot the critter instead of
talking to it. So a mod's sleeping critter stands where its bed is and
behaves as awake.

## 2. What is asked

### 2.1 The state and its words

1. A per-critter **sleeping** state. It is saved with the critter and
   kept across map changes as the critter's other state is. `[Must-match]`
2. Two manifest scripting words, enabled with manifest scripting on, like
   `0x830C` to `0x830E` (numbers proposed: the next free ones, `0x830F`
   and `0x8310`):
   - `mod_set_sleeping(critter, on)`: `on` nonzero puts the critter to
     sleep, zero wakes it. Pushes 1 when the state changed, 0 when it was
     already so. Pushes 0 with a diagnostic for a null or gone object, a
     non-critter, a dead critter, the player, or a critter in combat
     (putting it to sleep; waking it is allowed).
   - `mod_is_sleeping(critter)`: pushes 1 or 0; 0 for anything that
     cannot sleep.
3. A dead critter is never sleeping: death clears the state. `[Must-match]`

### 2.2 How it looks

1. Going to sleep plays the critter's fall animation (proposed: the
   backward fall, animation 20) and holds its last frame, as a
   knocked-out critter lies. Waking plays the matching stand-up
   animation. `[Must-match]` once the animations are chosen.
2. A critter whose art lacks those animations stays on its standing frame
   and is still sleeping. `[Safe rule]`
3. **Lying on furniture.** A mod puts a critter on its bed with
   `move_to` to the bed's hex, then `mod_set_sleeping`. Please state
   whether `move_to` may place a critter on a hex held by blocking
   scenery. If it may not, allow it for a critter that is going to sleep
   (proposed: the word takes an optional hex). Either way the sleeping
   critter draws after the scenery on its hex, so it shows on top of the
   bed. When it wakes, it steps to the nearest free hex if its own is
   blocked. `[May-improve]` how that step is chosen.

### 2.3 What sleeping changes in play

These are the gameplay effects mods depend on. Proposed defaults:
1. **Perception.** A sleeping critter sees and hears nothing. It does not
   start combat, does not join combat, and is not a combat candidate, as
   a knocked-out critter is not (SPEC-009 §3, SPEC-007 combat joining).
2. **Waking.** It wakes:
   - when it takes damage, and then it may join combat as any damaged
     critter does;
   - when combat starts on its map and it is within a set distance of a
     combatant (proposed: 8 hexes, a named constant);
   - when a script wakes it.
   It does not wake on its own with time: the mod's schedule wakes it.
3. **To-hit.** A sleeping defender gives the attacker the knocked-out
   bonus (+40, SPEC-007 to-hit step 8).
4. **Steal.** Steal mode still applies to a sleeping critter. It is not
   looted as a knocked-out one is. The steal check gets the knocked-down
   bonus (+20, SPEC-013 steal step 3). A failed steal wakes it, and it
   then reacts as an awake victim of a failed steal does.
5. **Talk.** A click that would talk to the critter still runs its
   `talk_p_proc`. The engine does not wake it first: the script decides,
   for example to wake it with `mod_set_sleeping(self, 0)` and start
   dialogue, or to offer its own choice. A sleeping critter that can be
   talked to is never looted by a click (SPEC-013 critter targets). A
   critter with no `talk_p_proc` wakes on the click. `[Safe rule]`
6. **Sneaking.** No change: `using_skill(dude, sneak)` already tells a
   script the player is sneaking.

### 2.4 State, replays and checks

1. With no critter sleeping, the state hash, every existing replay digest
   and the oracle vectors stay as they are. A sleeping critter adds its
   state to the hash, in the way earlier mod-only state was added.
   `[Must-match]`
2. The replay report, or a `test-story` check, can read whether a critter
   is sleeping, so a scenario can assert "the guard is asleep at 02:00"
   and "the guard woke when hit".
3. The debug inspector shows the state.
4. Draws no random numbers, except where an existing rule already draws:
   steal, to-hit, combat joining.

## 3. What the mod does with it (for context, no engine work)

- **Schedules.** A sleep entry in a critter's daily schedule walks it to
  its bed, puts it on the bed and sets sleeping at the entry's start
  time. When the next entry starts, the mod wakes it.
- **Perks and conditions.** "Is this critter sleeping" reads
  `mod_is_sleeping`. A perk that kills a sleeping critter is a choice in
  that critter's `talk_p_proc`, shown when the player has the perk and is
  sneaking. It uses the existing kill and experience words.
- **The player sleeping in a bed** is done with existing words (advance
  game time, heal, set the mod's rested state). It needs nothing here.

## 4. Not in this brief

- Eating and sitting at furniture (they stay standing, an accepted
  difference).
- Any rule about what wakes a critter that is not in §2.3.
