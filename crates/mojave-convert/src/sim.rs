//! The simulation stage: `mojave-convert sim --out <dir> [--f2 <dir>]`
//! (`docs/simulation-layer-spec.md` section 10, task T9).
//!
//! It opens a finished output directory (the MIR, the built layer under
//! `mods/mojave`, the map stage's `map-placements.json` and `map-sim.json`),
//! builds the module (`transpile::build`), lowers it
//! (`transpile::lower_layer`) and writes the result into the layer through
//! `emit`: the `.int` programs under `scripts/`, the per-program dialogue
//! message files, the appended `vault13.gam`, `quests.txt`, `holodisk.txt`
//! and shared message files, the script records attached to each built map
//! (`emit::map::attach_scripts`) and the manifest's `[[scripts]]` (one row
//! per program, in a block of rows of the layer's own:
//! `transpile::numbering::script_block`; no `scripts.lst` ships, gap S
//! being closed), `[[global_scripts]]` and `[[hooks]]` rows. The base
//! `scripts.lst` is read only to count its rows. It writes
//! `sim-report.md` beside `map-report.md` (spec 10.5).
//!
//! # Inputs
//!
//! [`SimInputs::load`] reads everything once. The placed objects, the
//! markers (positions with no object) and the trigger volumes come from the
//! placement index; the walkable masks, the doors to other maps, the item
//! PIDs and which maps are interiors from `map-sim.json` (both written by
//! the map stage, `crate::placements`). The base copies of spec 10.1
//! ([`BASE_FILES`]) are the layer's own when the map stage shipped one, else
//! the Fallout 2 install's (`--f2`); with neither (`--report-only` with no
//! install) the lowering starts from empty tables.
//!
//! # Idempotence
//!
//! The stage keeps the map stage's own versions of every file it replaces
//! (the manifest, the maps, a base copy the layer shipped) under
//! `<out>/cache/sim/pristine/`, and in `<out>/cache/sim/state.json` the
//! hash of every file of the layer it left behind. On a run, a layer whose
//! files still hash as the state says holds this stage's output: the
//! pristine copies are its inputs, its own files are dropped and the maps
//! are attached afresh from the pristine ones (attaching never stacks). Any
//! other layer is taken as the map stage's fresh output and its files become
//! the pristine copies. Either way the inputs are the map stage's files, so
//! the key and the output do not depend on how many times the stage ran.
//!
//! # Cache
//!
//! Stage key `sim-1` ([`SimInputs::cache_key`], spec 10.3): the stage
//! version, the transpiler revision, the `[sim]` options and the layer's
//! `sim-options.toml` (see [`effective_config`]), the game, the
//! slice, the MIR's identity (its `manifest.json`, which carries the slice
//! and the plugins' SHA-256), the base files, the map stage's key, the
//! pristine manifest and maps, the placement index and the facts file. With
//! the stored key equal, the layer holding this stage's output and the
//! report present, the run is a cache hit and changes nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use mir::GameVariant;
use serde::{Deserialize, Serialize};
use transpile::diag::{Section, SectionSummary, UnknownCall};
use transpile::ir::{
    BaseFiles, FormKey as IrKey, HexAt, Module, PlacedGroup, PlacedKind as IrKind, PlacedLock,
    PlacedObject, Placement, SimConfig, SimId, SimKind, SimSlice, WalkMask,
};
use transpile::lowered::{LowerFacts, LowerOutput, SectionCounts};
use vault_formats::mod_manifest::{MANIFEST, ModManifest};

use crate::map::LAYER_ID;
use crate::placements::{self, PlacedKind, PlacedRef, PlacementError, PlacementIndex, StageFacts};

/// The stage's cache key version (spec 10.3: `sim-1`).
pub const SIM_VERSION: &str = "sim-1";

/// The transpiler revision the key names. `transpile` exposes no version
/// of its own; this constant moves with every change of its output.
pub const TRANSPILER_REVISION: &str = "transpile pass-2 fix204 (2026-12-26): what a map's entry gives waits on a return (contracts 14.212); fix221 (2026-12-26): shots of scripts go where the gun points, a thing in a variable is activated, gas burns (contracts 14.229); fix226: fast travel off keeps a town map that is the only way on (fix226); fix224: who belongs to two factions that are enemies is nobody's enemy by them (fix224); fix223 (2026-12-26): who takes part in a talk between two people keeps his package until it ends (contracts 14.231); fix217 (2026-12-26): New Vegas's companions are knocked out, not killed (contracts 14.225); fix214 (2026-12-26): a disabled marker in an enable group has its hex (contracts 14.222); fix197 (2026-12-26): an explosion a script makes goes off (contracts 14.205); fix132 (2026-12-26): people lock and unlock doors by the hour (contracts 14.141); fix203 (2026-12-26): who is put beside somebody gives the room it took back (contracts 14.211); fix213 (2026-12-25): whom a script sent to the next map comes in by the door while the way takes (contracts 14.221); fix212 (2026-12-25): who a script sends somewhere for hours stays there for them (contracts 14.220); fix177 (2026-12-25): a container a script makes has its script and its contents (contracts 14.185); fix203 (2026-12-25): who follows or guards another person takes the stairs of a map with that one (contracts 14.211); fix185 (2026-12-25): a stage of a thing's destruction explodes (contracts 14.193); fix176 (2026-12-25): FireWeapon hits the first who stands in the line of the gun (contracts 14.184); fix179 (2026-12-25): a placed thing with a trigger block notices a step on it (contracts 14.187); fix192 (2026-12-25): no combat alert gives way to a script that makes somebody very aggressive; fix193 (2026-12-25): who goes with another is there before the first turn; fix172 (2026-12-25): nobody is sent to stand on a door; fix207 (2026-12-25): a person's timer of seconds starts anew at a map entry (contracts 14.215); fix200 (2026-12-25): SetPCEnemyOfFaction, GetFactionRelation and StopCombatAlarmOnActor (contracts 14.208); fix199 (2026-12-25): the weapon out is the one in the hand, SendAssaultAlarm and ForceFlee are said (contracts 14.207); fix202 (2026-12-25): a package a person gives himself reaches his copies on other maps (contracts 14.210); fix106 (2026-12-25): fast travel off moves the world-map exits out of reach (contracts 14.115); fix198 (2026-12-25): MoveToFade moves, and GetPlayerTeammate is asked of the party (contracts 14.206); fix184 (2026-12-25): a trigger volume over two storeys is one volume on both (contracts 14.192); fix196 (2026-12-25): the player pays half the penalty for a weapon too heavy (contracts 14.204); fix174 (2026-12-25): merchants go their round from town to town by the clock, with one stock (contracts 14.182); fix161 (2026-12-25): unscripted water activators (`ACTI` with `WNAM`) run a shared drinking `use_p_proc` through the aid scale and condition rules (contracts 14.170); fix144 (2026-12-25): a scripted shot at a person runs their OnHit blocks (contracts 14.153); fix186 (2026-12-25): GetLOS is the engine's line of sight (contracts 14.194); fix178 (2026-12-25): the choice of tag skills opens the character editor once more (contracts 14.186); fix182 (2026-12-25): very aggressive by a script spares a friend; fix164 (2026-12-25): an enemy who guards the player keeps his own team; fix134 b (2026-12-25): the factions a script puts the player in count for who stands by him; fix157 (2026-12-25): people other than the player shoot however low their chance, without the penalty for strength, turrets with half of it (`mzzzzaim`, contracts 14.166); fix173 (2026-12-25): GetInCell and GetInWorldspace of oneself in the program of a hidden presence copy are 0: it is not the actor (contracts 14.181); fix165 (2026-12-25): GetDistance, GetInSameCell and IsCurrentFurnitureRef ask for the one who is there, not for a hidden presence copy (contracts 14.174); fix166 (2026-12-25): items whose effect lends a perk of damage make the player's hits harder for its time (contracts 14.175); fix154 (2026-12-25): people only scripts make have a prototype and come with their goods; fix86 (2026-12-25): people a script fetches from a place without a map (contracts 14.95); fix163 (2026-12-25): the use of an item runs the scripts of its effects that give something, and an item that only gives itself back is kept; fix162 (2026-12-25): items whose effects restore limbs by a script or by type 35 mend them all and are kept when none is crippled, ResetHealth mends the eyes too; fix168 (2026-12-25): a changed sex shows after the animation of the door that asked for it (contracts 14.150); fix140 (2026-12-25): a trigger volume's OnLoad blocks run at map entry, and when a script switches it on; fix150 (2026-12-25): a topic says the lines it borrows from other topics (contracts 14.159); fix152 (2026-12-25): an elseif or else after an endif too many continues its block; fix149 (2026-12-25): the use of an item with the stimpak's effect mends one crippled limb, the player's rest of an hour or more all of them; fix153 (2026-12-25): PlaceAtMe at a marker, with its own program, and the variable that takes it; fix133 (2026-12-25): who activates is told by name, trigger volumes run OnActivate; fix131 (2026-12-25): a teleport door that is hidden, at the start or by a script, keeps its exit grids parked (`Gate::by_presence`) and has them back at once when it is shown; persons do not leave by a door hidden at the start; after fix175 (2026-12-25): who wanders near the current place has hexes to go to (contracts 14.183); fix167 (2026-12-25): another's SetUnconscious reaches the actor, the inactive leave a fight, and a script that switches its actor off runs before he attacks (contracts 14.176); fix160 (2026-12-25): a marker a variable holds, or a script moves, has its place for GetDistance, MoveTo and PlaceAtMe; fix151 (2026-12-25): the player's own beds ask how long to sleep (contracts 14.160); fix169 (2026-12-25): nobody is sent to stand on an exit (contracts 14.177); fix134 (2026-12-25): people whose factions are enemies fight each other where the player is near, and turn to a clearly nearer enemy (contracts 14.143); fix165 (2026-12-25): GetDistance, GetInSameCell and IsCurrentFurnitureRef ask for the one who is there, not for a hidden presence copy (contracts 14.174); fix166 (2026-12-25): items whose effect lends a perk of damage make the player's hits harder for its time (contracts 14.175); fix154 (2026-12-25): people only scripts make have a prototype and come with their goods; fix86 (2026-12-25): people a script fetches from a place without a map (contracts 14.95); fix163 (2026-12-25): the use of an item runs the scripts of its effects that give something, and an item that only gives itself back is kept; fix162 (2026-12-25): items whose effects restore limbs by a script or by type 35 mend them all and are kept when none is crippled, ResetHealth mends the eyes too; fix168 (2026-12-25): a changed sex shows after the animation of the door that asked for it (contracts 14.150); fix140 (2026-12-25): a trigger volume's OnLoad blocks run at map entry, and when a script switches it on; fix150 (2026-12-25): a topic says the lines it borrows from other topics (contracts 14.159); fix152 (2026-12-25): an elseif or else after an endif too many continues its block; fix149 (2026-12-25): the use of an item with the stimpak's effect mends one crippled limb, the player's rest of an hour or more all of them; fix153 (2026-12-25): PlaceAtMe at a marker, with its own program, and the variable that takes it; fix133 (2026-12-25): who activates is told by name, trigger volumes run OnActivate; fix131 (2026-12-25): a teleport door that is hidden, at the start or by a script, keeps its exit grids parked (`Gate::by_presence`) and has them back at once when it is shown; persons do not leave by a door hidden at the start; after fix118 (2026-12-25), layer-92: somebody in the party is the party's own object, whomever a package follows (contracts 14.127); fix147 (2026-12-25): the doors back into character creation open the editor again and take nothing; fix143 (2026-12-25): IsPlayerTagSkill asks the engine (metarule 40); fix142 (2026-12-25): abs is the value without its sign; fix112 (2026-12-25): X.Activate player of a talking activator opens its talk, past its blocks; fix124 (2026-12-24): GetLinkedRef of things of one base that are linked to different ones; fix97 (2026-12-23): X.Activate player goes through a load door whose blocks refuse the player; fix145 (2026-12-25): a reply said once between two people has its own mark, and comes again only when no other is left; fix141 (2026-12-25): the choice of sex renews the figure, unknown commands are named in the report; fix103 (2026-12-25): the mines the world laid go off, and can be taken up; fix117 (2026-12-24), layer-87: who is an ally or a friend of the player's by records or scripts, with the assistance for it, joins his fight against who struck him first (contracts 14.126); before: fix128 (2026-12-25): a talking activator with a borrowed voice (`SetTalkingActivatorActor`) talks with the player in that person's lines, `IsActorTalkingThroughActivator` holds for it alone, a script's `StartConversation player` or `Activate player` of a talking activator opens its talk, and `player.StartConversation X` is X's; after fix125 (2026-12-25): a bystander whom a fighter's OnStartCombat asks to look at his packages ends the fight with his line; fix130 (2026-12-25): a talk between two people asks the once and once-a-day marks of its lines; fix107 (2026-12-23): a guard with no place named stays with whom it guards; fix95 (2026-12-23): a way longer than the route search is walked by points; fix93 + fix122 (2026-12-25): a skill book is used, raises its skills for good by the source's points and is used up; a script's points of a tagged skill are points of skill, and a talk condition on the player's radiation is read (a doctor offers to purge it); fix122: the quest dispatcher and the shared programs of ambient lines do nothing while no map is loaded, and what fell due is polled on the next map; fix115 (2026-12-24): the way through a teleport door with an OnActivate block of its own is its activation: its exit grids stay parked, the player's step onto their hexes runs its blocks once, and their Activate, also after a click, takes him through, unless the lock holds; after fix121 (2026-12-24): StartCombat of a line said in a talk window is carried out by the attacker once no window is open; fix119 (2026-12-24): GetInCell and GetInWorldspace of someone whose hidden copy waits on the map; fix113 (2026-12-23): a creature whose record says it cannot move (turrets, eyes, computers, spore plants) takes no step: no walk in its own program, the hexes around it shut during its own turn of a fight, no push by a hit; fix100 (2026-12-23): a trigger volume on the map's entrance looks for the player only once he stands where he arrives, and one the source leads an arrival through that we set down further in counts it once; fix84 (2026-12-23): an actor whose template supplies the script runs that script, or none when the template has none; fix68 (2026-12-23): a locked door to another map has one lock for both its sides, holds the player on both until it is opened from either, and stays open; a door only scripts open holds him too, also a hatch over a stair, by its open state; fix108 (2026-12-23): an object or terminal program asks for its next GameMode tick again after every screen or talk it waits in, and on a map update; an older tick still queued is ignored; fix82 (2026-12-23): SetStage of a stage that is done does nothing, unless its quest allows repeated stages; fix109 (2026-12-23): a click on a thing with a weapon in hand is the hit with it (OnHitWith, OnHit); fix67 (2026-12-23): SetDestroyed: nobody uses, opens or talks to a thing set destroyed, and a door to another map moves its exit grids out of reach while it is; fix79 (2026-12-23): someone dead from the start is dead to every script at once, and the program of a body keeps his script alone; fix102 (2026-12-23): a recording whose line has a result script opens once by itself when the player gains it and runs the script once, and a carried note he uses opens; fix73 (2026-12-23): things that close a way: a group switches every object of a child on each of its maps; an activator that opens keeps its open state as a door does, and goes with its closed hexes when open; the player is put beside a hex that closes; X.PlayGroup Forward and Backward on a gate only a script moves are its open state; fix110 (2026-12-23): a trigger looks again when somebody it waits for is shown or put onto another hex; fix92 (2026-12-23): what a script takes is kept and given back, also from a container on another map; RemoveAllTypedItems without a type moves everything and spares the listed items; only a call without a target destroys; a volume that names many actors frees its scratch temporaries, and a program above 140 values a frame is made compact; fix72 (2026-12-23): a package a script gives is let go when it completes, and the actor goes back to his own list; fix104 (2026-12-23): a cell's hexes are asked by rows and columns, not range by range; fix70b (2026-12-23): a script reads the player's radiation, in the source's scale; fix62b (2026-12-23): the requests to one of many people of a base take no stack for each; fix89 (2026-12-23): nobody is sent to wander on the rim of a map; fix74 (2026-12-23): a hidden object, a copy or somebody switched off, is in no trigger, and a companion's own object counts beside his hidden copy; fix60 (2026-12-23): a door whose open state a script reads or sets, or that something activates, keeps it in a global, and the hand shuts an open one; an object answers an activation at the next frame, also in a fight; fix76 (2026-12-23): GetPCIsRace is the race of the player's own base record, Fatigue, SpeedMult and the AI values are read from a person's record, IsPlayerInRegion by the region's areas, IsPlayerMovingIntoNewSpace 0; fix75 (2026-12-23): who guards himself and names no place stays where he is, and who stays where he was last seen is not shown at home on the first tick after an entry; fix70 (2026-12-23): doctors heal: ResetHealth, restores of crippled limbs and of RadiationRads work; a small gain is 1 by chance; a set makes the hurt whole first; in a talk the player's unanswered health is lightly hurt; fix66 (2026-12-23): GetDistance reaches across the floors of a map, a storey for each floor between; fix71 (2026-12-23): a child of an enable group with a state of its own appears with its parent, unless its own flag disagrees with the parent at the start; fix57 (2026-12-23): what a dead person's GameMode blocks still do runs in the quest dispatcher, whichever way he died, and his own program stops (F19b); fix61 (2026-12-23): a death by script counts like any other (its OnDeath blocks, its killer, its flag, also on another map), and an OnHit or OnDeath block with a filter runs for that one only; fix59 (2026-12-23): a patrol with a script at a point goes on over its other maps, leg by leg, and on from where a script puts its person; fix64 (2026-12-23): what is left of a merged storey and smaller than a landing is walked with the floor its stair leads to, no elevation of a further map; fix63 (2026-12-23): GetHealthPercentage is the source's 0 to 1, a script's Health is read, set, added and taken in the source's scale by one factor per person, current hit points are one helper; fix62 (2026-12-23): compact code gives back what one map or one named person took, so a program many people share is no longer empty; fix54 (2026-12-23): use-weapon packages shoot at things and markers, and things keep damage and a destruction stage (F21a); fix55 (2026-12-23): a critter program leaves script locals 0 to 3 to the engine, its own begin at 4 (F19a); fix53 (2026-12-23): a presence copy stands at the first of its places that is on the map (F22); fix50 (2026-12-23): an interior of more than three storeys stands on several maps, whose stairs are ways for its people; fix52 (2026-12-23): someone moved into a trigger box is in it (F20); fix51 (2026-12-23): a creature says what another script asks of it (F18); fix48 (2026-12-23): someone the source places beside a trigger box, on a hex the box covers, is not in it until he goes there; fix47 (2026-12-23): who follows the player takes the stairs with him and enters a map at his side; fix45 (2026-12-23): each of several people of one base has its own place, patrol and one to follow; a marker at the end of a chain of links can be switched; fix42 (2026-12-23): a script opens and closes a locked object; fix41 (2026-12-23): an object with dialogue says what another script asks of it and runs its SayToDone blocks; fix40 (2026-12-23): a line whose next speaker is its own keeps the word in a conversation; fix46 (2026-12-23): a presence copy's GameMode runs only where its person is, or in the party; fix36 (2026-12-23): activating an object activates the objects that name it as their activation parent, after their delay (a switch opens its door, a robot its pod), one only its parents activate refuses the hand, and a door activated by another object opens or closes; fix49 (2026-12-23): a sandboxing person away from its place goes back though the player is near; fix39 (2026-12-23): a reference held in a variable has its link and its enable state, so a script goes down a chain of linked references; whoever is in an enable group has a program; fix38 (2026-12-23): an actor with a place on another elevation than its own is moved there, whatever its other places; fix37 (2026-12-23): a trigger box covers its own hexes, not the disc around it; fix33 (2026-12-23): scripts count ammunition in rounds: what they give or take is the packs that hold the rounds, a count reads the packs back in rounds; an end script that opens the barter screen runs when its line has been said, not when the player leaves it; fix35 (2026-12-23): a person moved to another map is taken on by its packages, a follower is where the one it follows is, and a move to a map without a copy is not made; fix34 (2026-12-23): an actor's own greeting of the player does not run his OnActivate blocks; fix32 (2026-12-23): a placed talking activator speaks: the loader keeps the lines that name it; fix31 (2026-12-23): each placed reference of a person with several moves, shows, hides and dies on its own, by the presence copies the map stage gave it; fix30 (2026-12-23): an ending fills only the slides its narrator's script reaches, each after what leads to it; a hidden actor attacks no one on sight; fix29 (2026-12-23): barks: hellos, idle chatter and the lines of a fight are said as floating text (with their voice clip where the layer has the files) from shared programs, on the source's events and timers; fix28 (2026-12-23): a map script does its entry work in `start`, the one procedure the engine runs then (locks set while the player was away, and the map update of a map entered again); a hidden person is not detected, detects no one and starts no fight; GetSecondsPassed runs in OnTrigger blocks; a remainder is one of whole numbers; a variable set to GetActionRef holds who acted, and factions and perks are answered for them; fix26 (2026-12-22): a patrol waits its idle time at each point, runs the point's script and says its topic once per arrival; SetRestrained holds an actor whose patrol runs scripts; such a patrol that does not repeat ends and completes at its last point; a map entered again asks for a map update, so what was switched while the player was away shows; a package that names no place leaves an actor with copies on the map it was last seen on; fix25 (2026-12-22): an object with several placements that Enables or Disables itself, or reads GetDisabled of itself, uses its own placement's group; a harmless weapon with an OnFire block is a usable gadget whose block runs at its use (HOOK_USEOBJ); fix24: begin OnHitWith [weapon] lowers for target activators and critters; cached un-evaluated cross-elevation package moves re-evaluate before moving; disabled enable-group movers do not fire OnTrigger blocks; fix23: the source's &Code; placeholders for controls and the player's name become words; fix22: every quest bucket first polls 5 s after the start plus a stagger within its own period, so a fast quest never waits on the load order; fix21: SetEnemy with the other faction's neutral flag makes peace, not war, except with the very aggressive; spoken lines and topic names leave out the source's {notes} to the voice actors; fix19 (2026-12-21): a critter of an enable group, its parent too, re-applies its groups at map entry and in its map_update_p_proc, an Enable or Disable of a group with another critter child asks for one map update (mod_request_map_update, gap U), and an arrival on another map survives a map update; fix18: add-on start-game quests are compiled when several plugins load; AddItemToLeveledList takes a count and a health; list additions made while the game runs set a flag or restock placed containers; fix16 (2026-12-21): a hidden instance, or one its groups disable, never greets, walks up to the player or runs a package aimed at the player; a sandbox picks its places only among open hexes (all six neighbours walkable, the actor's own anchor kept), so an actor never stands where the talk line to it is blocked; a sandbox whose type flags forbid wandering (0x20) keeps its actor at its own place; form-list and leveled-list additions a start-game quest makes once at game start are applied at build; DLC infos follow their previous info; per-file master lists resolve form ids; fix15 (2026-12-15): dialogue packages and StartConversation, dialogue packages completing (force-greets also when the player talks first, on the package topic; conversations with another actor at their last line, kept to it across a change of package), dialogue packages keeping their actor present, karma in its shadow global, RemoveAllTypedItems by item prototype, floated lines in every program kind, Fallout 3 act 3 and New Vegas NCR and Legion fixes, door grids, cells per hex; no word of the sfall overlap; package bus, cross-map MoveTo, groups of one, presence rows across doors, sandbox holds near the player; runtime state (reputations, factions, perks, markers, spawns, actor values); item events (OnEquip, OnUnequip, OnAdd watcher); the value stack bound (compact code, programs falling back alone); objective targets mark only areas with a source map marker; force-greets go to their package's location first; trigger volumes test the mover's elevation and time their GameMode by game time; a presence instance saved while leaving arrives at its entry on map entry; a force-greet at its location waits there until the player has stood beside it for three seconds; endgame slides: a narrated SayToDone chain picks each slot line into its global, PlayBink flags and ExitGame, endgame.txt, subtitles and the art manifest; the new-game hand-off sets stage 0 of an opening only a skipped intro sets; character creation's menus open the engine's character editor (mod_character_editor, engine 9f44336); IsCurrentFurnitureRef reads the sitting model; a quest only its own code starts from nothing (StartQuest or stage 0), with no opening after it, has its own stage 0 set at a new game on the layer's start map; a travel or guard to a fixed place on another elevation of the map, for an actor whose run uses more than one elevation there, moves the actor there and completes only on that elevation; an actor's OnPackageDone blocks run when its package completes, never at a switch; ShowSPECIALBookMenu (ssbmp) is a character creation menu; a once-per-day package completes and is skipped by the selection until the next game day; a talking activator in a conversation answers as the one actor SetTalkingActivatorActor gives it; a conversation checks each beat's lines by quest priority and only while their quest runs; a completing travel to a fixed place that stands on one hex for five seconds outside its radius (no route: a narrow aisle with a critter in it) is moved there; RemoveAllTypedItems calls one shared procedure per item type in the program, so a quest program with many calls stays within the engine's load-time step budget";

/// The report's name, beside `map-report.md`.
pub const REPORT_FILE: &str = "sim-report.md";

/// Where the stage keeps its state, under `--out`.
pub const STATE_DIR: &str = "cache/sim";

/// The stored key, under `--out`.
pub const KEY_FILE: &str = "cache/sim.key";

/// The base copies of spec 10.1, as layer paths.
pub const BASE_FILES: [&str; 7] = [
    "scripts/scripts.lst",
    "data/vault13.gam",
    "data/quests.txt",
    "data/holodisk.txt",
    "text/english/game/quests.msg",
    "text/english/game/pipboy.msg",
    "text/english/game/map.msg",
];

/// A failure of the stage's inputs or of writing its output (a failure of
/// the build itself is a build error of the report, not this).
#[derive(Debug, thiserror::Error)]
#[error("{what}: {message}")]
pub struct SimError {
    /// The file or step.
    pub what: String,
    /// What went wrong.
    pub message: String,
}

fn fail(what: impl Into<String>, message: impl ToString) -> SimError {
    SimError {
        what: what.into(),
        message: message.to_string(),
    }
}

impl From<PlacementError> for SimError {
    fn from(error: PlacementError) -> Self {
        fail(error.what, error.message)
    }
}

impl From<mir::MirError> for SimError {
    fn from(error: mir::MirError) -> Self {
        fail("mir", error)
    }
}

/// How the stage runs.
#[derive(Debug, Clone, Default)]
pub struct SimOptions {
    /// The Fallout 2 install, for the base copies the layer lacks.
    /// Required when the stage writes the layer.
    pub f2: Option<PathBuf>,
    /// Build and lower in memory and write only `sim-report.md`: no
    /// install needed, the layer and the cache untouched.
    pub report_only: bool,
    /// Run even when the stored key matches.
    pub force: bool,
    /// The `[sim]` table of `foundry.toml`, laid over the layer's
    /// `[sim_options]` ([`effective_config`]).
    pub config: SimConfig,
}

/// The build options of a run: the layer file's `[sim_options]` (left by
/// the map stage in `<out>/sim-options.toml`) with every key of `given`
/// (the `--config` file's `[sim]` table) that is not at its default laid
/// over it; `given` alone when the layer has no table. A `[sim]` key set to
/// its default value does not override the layer's. Also returns the
/// file's text, for the cache key.
///
/// # Errors
///
/// The file does not parse as `SimConfig` options.
pub fn effective_config(
    out: &Path,
    given: &SimConfig,
) -> Result<(SimConfig, Option<String>), SimError> {
    let path = out.join(crate::layer::SIM_OPTIONS_FILE);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok((given.clone(), None));
    };
    let file = crate::layer::SIM_OPTIONS_FILE;
    let mut table: toml::Table = toml::from_str(&text).map_err(|e| fail(file, e))?;
    let defaults = toml::Table::try_from(SimConfig::default()).map_err(|e| fail(file, e))?;
    let over = toml::Table::try_from(given.clone()).map_err(|e| fail(file, e))?;
    for (key, value) in over {
        if defaults.get(&key) != Some(&value) {
            table.insert(key, value);
        }
    }
    let config = toml::Value::Table(table)
        .try_into::<SimConfig>()
        .map_err(|e| fail(file, e))?;
    Ok((config, Some(text)))
}

fn hash(bytes: &[u8]) -> String {
    mir::content_hash(bytes)
}

fn digest(lines: &[String]) -> String {
    let mut text = String::new();
    for line in lines {
        text.push_str(line);
        text.push('\n');
    }
    hash(text.as_bytes())
}

// ---- State and pristine copies ------------------------------------------------

/// What the last writing run left: its key and the hash of every layer
/// file it wrote or kept in place of the map stage's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct State {
    key: String,
    /// Layer path to the hash of its bytes after the run.
    written: BTreeMap<String, String>,
}

fn state_path(out: &Path) -> PathBuf {
    out.join(STATE_DIR).join("state.json")
}

fn pristine_dir(out: &Path) -> PathBuf {
    out.join(STATE_DIR).join("pristine")
}

fn read_state(out: &Path) -> Option<State> {
    let text = std::fs::read_to_string(state_path(out)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Whether the layer holds the output the state describes.
fn holds_output(layer_dir: &Path, state: &State) -> bool {
    !state.written.is_empty()
        && state.written.iter().all(|(path, digest)| {
            std::fs::read(layer_dir.join(path)).is_ok_and(|bytes| hash(&bytes) == *digest)
        })
}

/// The map stage's files this stage reads and may replace: the manifest
/// text, the registered maps, and any base copy or script file the layer
/// shipped before this stage ran.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pristine {
    /// `vault-mod.toml`.
    pub manifest: String,
    /// Layer path to bytes (`maps/*.map`, base copies, `scripts/*`,
    /// `text/english/dialog/*`).
    pub files: BTreeMap<String, Vec<u8>>,
}

fn layer_files_under(layer_dir: &Path, folder: &str, out: &mut BTreeMap<String, Vec<u8>>) {
    let mut stack = vec![layer_dir.join(folder)];
    while let Some(dir) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(relative) = path.strip_prefix(layer_dir)
                && let Ok(bytes) = std::fs::read(&path)
            {
                let key = relative
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/")
                    .to_ascii_lowercase();
                out.insert(key, bytes);
            }
        }
    }
}

impl Pristine {
    /// The map stage's files as the layer holds them now.
    fn from_layer(
        layer_dir: &Path,
        manifest_text: &str,
        manifest: &ModManifest,
    ) -> Result<Self, SimError> {
        let mut files = BTreeMap::new();
        for registration in &manifest.maps {
            let path = format!("maps/{}", registration.file);
            let bytes = std::fs::read(layer_dir.join(&path)).map_err(|e| fail(path.clone(), e))?;
            files.insert(path, bytes);
        }
        for path in BASE_FILES {
            if let Ok(bytes) = std::fs::read(layer_dir.join(path)) {
                files.insert(path.to_owned(), bytes);
            }
        }
        layer_files_under(layer_dir, "scripts", &mut files);
        layer_files_under(layer_dir, "text/english/dialog", &mut files);
        Ok(Self {
            manifest: manifest_text.to_owned(),
            files,
        })
    }

    /// The copies a writing run kept.
    fn read(out: &Path) -> Result<Self, SimError> {
        let dir = pristine_dir(out);
        let manifest = std::fs::read_to_string(dir.join(MANIFEST))
            .map_err(|e| fail(format!("{STATE_DIR}/pristine/{MANIFEST}"), e))?;
        let mut files = BTreeMap::new();
        layer_files_under(&dir, "", &mut files);
        files.remove(&MANIFEST.to_ascii_lowercase());
        Ok(Self { manifest, files })
    }

    fn write(&self, out: &Path) -> Result<(), SimError> {
        let dir = pristine_dir(out);
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| fail(STATE_DIR, e))?;
        }
        std::fs::create_dir_all(&dir).map_err(|e| fail(STATE_DIR, e))?;
        std::fs::write(dir.join(MANIFEST), &self.manifest).map_err(|e| fail(STATE_DIR, e))?;
        for (path, bytes) in &self.files {
            let target = dir.join(path);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| fail(STATE_DIR, e))?;
            }
            std::fs::write(&target, bytes).map_err(|e| fail(STATE_DIR, e))?;
        }
        Ok(())
    }
}

// ---- Inputs -------------------------------------------------------------------

/// Where one base copy came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseSource {
    /// The layer's own copy (the map stage shipped it).
    Layer,
    /// The Fallout 2 install.
    Install,
    /// Neither: the lowering starts from an empty table.
    Absent,
}

impl BaseSource {
    fn label(self) -> &'static str {
        match self {
            BaseSource::Layer => "the layer's own copy",
            BaseSource::Install => "the Fallout 2 install",
            BaseSource::Absent => "absent (empty table)",
        }
    }
}

/// Everything the stage reads, loaded once.
#[derive(Debug, Clone)]
pub struct SimInputs {
    /// The output directory.
    pub out: PathBuf,
    /// The source game.
    pub game: GameVariant,
    /// The layer's name.
    pub layer: String,
    /// The placement index, from the file or reconstructed.
    pub index: PlacementIndex,
    /// The index came from `map-placements.json`.
    pub from_file: bool,
    /// `map-sim.json`, when the map stage wrote it.
    pub facts: Option<StageFacts>,
    /// Rounds a pack holds, by ammunition PID ([`item_facts`]).
    packs: BTreeMap<u32, i32>,
    /// The strength a weapon asks, by its PID ([`item_facts`]).
    strengths: BTreeMap<u32, i32>,
    /// What a shot of each weapon does, by PID ([`item_facts`]).
    shots: BTreeMap<u32, transpile::lowered::Shot>,
    /// The map stage's files.
    pub pristine: Pristine,
    /// The layer holds this stage's earlier output.
    pub has_output: bool,
    /// The base copies, and where each came from.
    pub base: BaseFiles,
    pub base_sources: Vec<(&'static str, BaseSource)>,
    /// The build's options.
    pub config: SimConfig,
    /// The slice the build compiles.
    pub slice: SimSlice,
    /// Lines the run prints and the report keeps.
    pub warnings: Vec<String>,
    /// What the cache key is made of, in order.
    pub key_parts: Vec<(String, String)>,
    /// A hub layer's world map area (`data/city.txt`), for `ShowMap` of
    /// the markers that stand in its maps' cells ([`hub_area`]).
    pub hub_area: Option<u32>,
    /// A whole-world layer's markers and their areas (`world-areas.json`,
    /// `crate::world::marker_areas`); empty for any other layer.
    pub world_areas: BTreeMap<String, u32>,
    /// A whole-world layer's maps and the area owning each
    /// ([`world_map_areas`]); empty for any other layer.
    pub map_areas: BTreeMap<String, u32>,
    /// A whole-world layer's start map number (its plan's `start`), where
    /// a new game begins ([`world_start_map`]); `None` for other layers.
    pub start_map: Option<u32>,
    /// The world's voice index (`world-voice.json`), when there is one.
    voice: Option<crate::world::voice::WorldVoiceIndex>,
    /// Whether the layer gets the clips' files (not a logic-only build).
    voice_files: bool,
}

/// The number of a whole-world layer's start map: `world-plan.json`'s
/// `start` stem, numbered by the placement index. `None` without a plan.
pub fn world_start_map(out: &Path, index: &PlacementIndex) -> Option<u32> {
    let text = std::fs::read_to_string(out.join("world-plan.json")).ok()?;
    let plan: serde_json::Value = serde_json::from_str(&text).ok()?;
    let start = plan.get("start")?.as_str()?;
    index
        .maps
        .iter()
        .find(|m| m.stem == start)
        .map(|m| m.number)
}

/// The area owning each map of a built whole-world layer's
/// `world-areas.json` in `out`: the lowest area number naming the map
/// among its maps (a satellite area shares its primary's map, which the
/// primary owns, contracts 14.4). Only areas with a source map marker
/// count: an area built for a child worldspace with none is reached
/// through a door, never found on the world map, so a displayed
/// objective's target there marks nothing known. Empty without the file.
pub fn world_map_areas(out: &Path) -> BTreeMap<String, u32> {
    let Ok(text) = std::fs::read_to_string(out.join("world-areas.json")) else {
        return BTreeMap::new();
    };
    let Ok(file) = serde_json::from_str::<crate::world::AreasFile>(&text) else {
        return BTreeMap::new();
    };
    let mut out: BTreeMap<String, u32> = BTreeMap::new();
    for area in file.areas.iter().filter(|a| !a.markers.is_empty()) {
        for map in &area.maps {
            out.entry(map.clone())
                .and_modify(|a| *a = (*a).min(area.area))
                .or_insert(area.area);
        }
    }
    out
}

/// The maps on each town map of a built whole-world layer, by area; empty
/// without its `world-areas.json`.
fn town_maps(out: &Path) -> Vec<BTreeSet<String>> {
    std::fs::read_to_string(out.join(crate::world::AREAS_FILE))
        .ok()
        .and_then(|text| serde_json::from_str::<crate::world::AreasFile>(&text).ok())
        .map(|file| file.areas)
        .unwrap_or_default()
        .into_iter()
        .map(|a| a.entrances.into_iter().map(|e| e.map).collect())
        .collect()
}

/// Whether the town map is the player's only way from `map` to another
/// place of its area. In the source that is ground he walks over, which
/// fast travel being off does not close (contracts 14.234).
fn needs_the_town_map(
    map: &str,
    towns: &[BTreeSet<String>],
    exits: &BTreeMap<String, Vec<(IrKey, HexAt, String)>>,
) -> bool {
    let mut on_foot = BTreeSet::from([map]);
    let mut open = vec![map];
    while let Some(from) = open.pop() {
        for (_, _, to) in exits.get(from).into_iter().flatten() {
            if on_foot.insert(to) {
                open.push(to);
            }
        }
    }
    towns
        .iter()
        .filter(|town| town.contains(map))
        .any(|town| town.iter().any(|m| !on_foot.contains(m.as_str())))
}

fn ir_kind(kind: PlacedKind) -> IrKind {
    match kind {
        PlacedKind::Critter => IrKind::Critter,
        PlacedKind::Door => IrKind::Door,
        PlacedKind::Container => IrKind::Container,
        PlacedKind::Item => IrKind::Item,
        PlacedKind::Terminal => IrKind::Terminal,
        PlacedKind::Scenery => IrKind::Scenery,
    }
}

/// One placed entry of the index as the build takes it: a presence copy
/// names the copied actor's own reference with `presence` set.
pub fn placed_object(p: &PlacedRef) -> PlacedObject {
    let reference = p.presence_of.clone().or_else(|| p.reference.clone());
    PlacedObject {
        map: p.map.clone(),
        map_number: p.map_number,
        elevation: p.elevation,
        hex: p.hex.max(0) as u32,
        kind: ir_kind(p.kind),
        object_id: p.object_id,
        pid: p.pid,
        reference: reference.map(IrKey),
        base: p.base.clone().map(IrKey),
        hidden: p.hidden,
        group: p.group.as_ref().map(|g| PlacedGroup {
            root: IrKey(g.root.clone()),
            opposite: g.opposite,
            initially_enabled: g.initially_enabled,
        }),
        lock: p.lock.as_ref().map(|l| PlacedLock {
            locked: l.locked,
            level: l.level,
            key: l.key.clone().map(IrKey),
            key_pid: l.key_pid,
        }),
        linked_ref: p.linked_ref.clone().map(IrKey),
        hostile: p.hostile,
        body: p.body,
        presence: p.presence_of.is_some(),
        marker: false,
        trigger: None,
        trigger_box: None,
        trigger_outside: Vec::new(),
        parts: p.parts.clone(),
        opens: p.opens,
        played: p.played,
        trigger_passed: Vec::new(),
        trigger_storeys: Vec::new(),
        mine: p.mine.clone(),
        goods: p.goods.clone(),
    }
}

/// The build's slice: every placed entry, every marker (no object, its
/// projected hex), the walkable masks and the exits.
pub fn sim_slice(index: &PlacementIndex, facts: Option<&StageFacts>) -> Result<SimSlice, SimError> {
    let mut objects: Vec<PlacedObject> = index.placed.iter().map(placed_object).collect();
    for marker in &index.markers {
        objects.push(PlacedObject {
            map: marker.map.clone(),
            map_number: marker.map_number,
            elevation: marker.elevation,
            hex: marker.hex.max(0) as u32,
            kind: IrKind::Scenery,
            object_id: None,
            pid: None,
            reference: Some(IrKey(marker.reference.clone())),
            base: marker.base.clone().map(IrKey),
            marker: true,
            ..PlacedObject::default()
        });
    }
    // The trigger volumes (spec 5.7): no object, a spatial script at the
    // hex. One with no covering radius (no box or sphere primitive) fires
    // on its hex alone.
    for trigger in &index.triggers {
        objects.push(PlacedObject {
            map: trigger.map.clone(),
            map_number: trigger.map_number,
            elevation: trigger.elevation,
            hex: trigger.hex.max(0) as u32,
            kind: IrKind::Scenery,
            object_id: None,
            pid: None,
            reference: Some(IrKey(trigger.reference.clone())),
            base: trigger.base.clone().map(IrKey),
            group: trigger.group.as_ref().map(|g| PlacedGroup {
                root: IrKey(g.root.clone()),
                opposite: g.opposite,
                initially_enabled: g.initially_enabled,
            }),
            linked_ref: trigger.linked_ref.clone().map(IrKey),
            marker: true,
            trigger: Some(trigger.radius.unwrap_or(0)),
            trigger_box: trigger.sides,
            trigger_outside: trigger.outside.iter().cloned().map(IrKey).collect(),
            trigger_passed: trigger.passed.iter().map(|h| (*h).max(0) as u32).collect(),
            trigger_storeys: trigger
                .storeys
                .iter()
                .map(|(e, _)| *e)
                .filter(|e| *e != trigger.elevation)
                .collect(),
            ..PlacedObject::default()
        });
    }
    let mut placement = Placement::new(objects);
    placement.sort();
    let hidden: BTreeSet<&str> = index
        .placed
        .iter()
        .filter(|p| p.hidden && p.presence_of.is_none())
        .filter_map(|p| p.reference.as_deref())
        .collect();
    let mut walkable: BTreeMap<String, Vec<WalkMask>> = BTreeMap::new();
    let mut exits: BTreeMap<String, Vec<(IrKey, HexAt, String)>> = BTreeMap::new();
    let mut door_grids: BTreeMap<String, Vec<(IrKey, HexAt)>> = BTreeMap::new();
    let mut door_stairs: BTreeMap<String, Vec<(IrKey, HexAt)>> = BTreeMap::new();
    let mut world_exits: BTreeMap<String, Vec<HexAt>> = BTreeMap::new();
    for map in facts.map(|f| f.maps.as_slice()).unwrap_or_default() {
        let mut masks = Vec::new();
        for runs in &map.walkable {
            masks.push(WalkMask {
                elevation: runs.elevation,
                hexes: runs.hexes()?,
            });
        }
        walkable.insert(map.stem.clone(), masks);
        if !map.world_grids.is_empty() {
            let grids = map.world_grids.iter().map(|&(elevation, hex)| HexAt {
                elevation,
                hex: hex.max(0) as u32,
            });
            world_exits.insert(map.stem.clone(), grids.collect());
        }
        // Nobody leaves by a door that is not there at the start.
        let list: Vec<(IrKey, HexAt, String)> = map
            .exits
            .iter()
            .filter(|e| !hidden.contains(e.door.as_str()))
            .map(|e| {
                (
                    IrKey(e.door.clone()),
                    HexAt {
                        elevation: e.elevation,
                        hex: e.hex.max(0) as u32,
                    },
                    e.to.clone(),
                )
            })
            .collect();
        if !list.is_empty() {
            exits.insert(map.stem.clone(), list);
        }
        let grids_of = |exits: &[crate::placements::ExitFact]| -> Vec<(IrKey, HexAt)> {
            exits
                .iter()
                .flat_map(|e| {
                    e.grids.iter().map(|hex| {
                        (
                            IrKey(e.door.clone()),
                            HexAt {
                                elevation: e.elevation,
                                hex: (*hex).max(0) as u32,
                            },
                        )
                    })
                })
                .collect()
        };
        let grids = grids_of(&map.exits);
        if !grids.is_empty() {
            door_grids.insert(map.stem.clone(), grids);
        }
        let grids = grids_of(&map.stair_doors);
        if !grids.is_empty() {
            door_stairs.insert(map.stem.clone(), grids);
        }
    }
    Ok(SimSlice {
        name: index.layer.clone(),
        placement,
        made: facts
            .map(|f| f.made.as_slice())
            .unwrap_or_default()
            .iter()
            .map(|kind| {
                let at = kind.at.iter().cloned().map(IrKey);
                (IrKey(kind.base.clone()), at.collect())
            })
            .collect(),
        walkable,
        world_exits,
        exits,
        door_grids,
        door_stairs,
        outdoors: facts
            .map(|f| f.maps.as_slice())
            .unwrap_or_default()
            .iter()
            .filter(|m| !m.interior)
            .map(|m| m.stem.clone())
            .collect(),
        exit_hexes: BTreeMap::new(),
    })
}

/// Every exit hex of the layer's maps, by map stem ([`SimSlice::exit_hexes`]),
/// read from the maps themselves: what the hero steps on.
fn exit_hexes(layer_dir: &Path) -> Result<BTreeMap<String, Vec<HexAt>>, SimError> {
    let (_, maps) = placements::read_written_maps(layer_dir)?;
    let mut out = BTreeMap::new();
    for map in maps {
        let mut hexes: Vec<HexAt> = map
            .objects
            .iter()
            .filter(|o| o.exit_grid && o.hex >= 0)
            .map(|o| HexAt {
                elevation: o.elevation,
                hex: o.hex as u32,
            })
            .collect();
        hexes.sort();
        hexes.dedup();
        if !hexes.is_empty() {
            out.insert(map.stem, hexes);
        }
    }
    Ok(out)
}

/// Of items by PID: [`item_facts`]'s rounds, strengths and shots.
type ItemFacts = (
    BTreeMap<u32, i32>,
    BTreeMap<u32, i32>,
    BTreeMap<u32, transpile::lowered::Shot>,
);

/// Rounds a pack holds, by the PID of every ammunition prototype among the
/// stage's items: the pack size of the prototype the map stage wrote (the
/// file line PID of the layer's `items.lst` names). What cannot be read is
/// left out with a warning, so its rounds count one for one. And of every
/// weapon among them the strength it asks and what one shot of it does.
fn item_facts(
    layer_dir: &Path,
    facts: Option<&StageFacts>,
    warnings: &mut Vec<String>,
) -> ItemFacts {
    use vault_formats::GameProfile;
    use vault_formats::pro::{ItemData, Prototype, PrototypeData};
    let (mut packs, mut strengths, mut shots) = ItemFacts::default();
    let Some(facts) = facts.filter(|f| !f.items.is_empty()) else {
        return (packs, strengths, shots);
    };
    let dir = layer_dir.join("proto").join("items");
    let list = std::fs::read(dir.join("items.lst")).unwrap_or_default();
    let list = String::from_utf8_lossy(&list);
    let files: Vec<&str> = list.lines().map(str::trim).collect();
    let mut unread = 0;
    for &pid in facts.items.values() {
        let prototype = (pid as usize & 0x00ff_ffff)
            .checked_sub(1)
            .and_then(|line| files.get(line))
            .and_then(|file| std::fs::read(dir.join(file)).ok())
            .and_then(|bytes| Prototype::parse_for(&bytes, GameProfile::Fallout2).ok())
            .filter(|p| p.pid == pid);
        match prototype.map(|p| p.data) {
            Some(PrototypeData::Item(item)) => match item.data {
                ItemData::Ammunition { quantity, .. } if quantity > 1 => {
                    packs.insert(pid, quantity);
                }
                ItemData::Weapon(weapon) => {
                    strengths.insert(pid, weapon.strength);
                    shots.insert(pid, shot(&weapon));
                }
                _ => {}
            },
            _ => unread += 1,
        }
    }
    if unread > 0 {
        warnings.push(format!(
            "{unread} item prototypes of {} could not be read from the layer: if one is \
             ammunition, scripts count its packs, not its rounds",
            placements::FACTS_FILE
        ));
    }
    (packs, strengths, shots)
}

/// One shot of a weapon, for a script that fires it (contracts 14.184).
fn shot(weapon: &vault_formats::pro::Weapon) -> transpile::lowered::Shot {
    /// The engine's animation code of rifles, and Fallout 2's own shotguns'
    /// letter: a converted gun of that kind has none.
    const RIFLE: (i32, u8) = (7, b'R');
    let own = Some(weapon.sound).filter(u8::is_ascii_alphanumeric);
    let plain = weapon.damage_type == 0 && weapon.animation == RIFLE.0;
    transpile::lowered::Shot {
        damage: weapon.damage,
        kind: weapon.damage_type,
        range: u32::try_from(weapon.ranges[0]).unwrap_or(0),
        sound: own.or(plain.then_some(RIFLE.1)),
    }
}

/// The world map area of a hub layer: the one `[Area NN]` of the layer's
/// `data/city.txt` that the install's own file lacks (the map stage appends
/// exactly one, `emit::city`). `None` for a layer without that file, with
/// no `--f2`, or when the difference is not one area.
fn hub_area(layer_dir: &Path, f2: Option<&Path>) -> Option<u32> {
    use vault_formats::fallout2::text::{Diagnostics, SectionedText};
    let layer = std::fs::read(layer_dir.join("data").join("city.txt")).ok()?;
    let dir = f2?;
    let master = crate::config::f2_master(dir).ok()?;
    let base = crate::config::f2_file_in(dir, master.as_deref(), "data\\city.txt").ok()?;
    let areas = |bytes: &[u8]| -> Option<BTreeSet<u32>> {
        let parsed =
            SectionedText::parse("data/city.txt", bytes, &mut Diagnostics::default()).ok()?;
        Some(
            parsed
                .numbered("area")
                .into_iter()
                .map(|(n, _)| n)
                .collect(),
        )
    };
    let (ours, base) = (areas(&layer)?, areas(&base)?);
    let mut added = ours.difference(&base);
    match (added.next(), added.next()) {
        (Some(&area), None) => Some(area),
        _ => None,
    }
}

/// The base files, where each came from, and their key parts.
type BaseRead = (
    BaseFiles,
    Vec<(&'static str, BaseSource)>,
    Vec<(String, String)>,
);

/// The base copies: the layer's own when the map stage shipped one, else
/// the install's, else none.
fn base_files(
    pristine: &Pristine,
    f2: Option<&Path>,
    warnings: &mut Vec<String>,
) -> Result<BaseRead, SimError> {
    let master = match f2 {
        Some(dir) => Some(crate::config::f2_master(dir).map_err(|e| fail("--f2", e))?),
        None => None,
    };
    let mut texts: Vec<Option<String>> = Vec::new();
    let mut sources = Vec::new();
    let mut key = Vec::new();
    for path in BASE_FILES {
        let (bytes, source) = if let Some(bytes) = pristine.files.get(path) {
            (Some(bytes.clone()), BaseSource::Layer)
        } else if let (Some(dir), Some(master)) = (f2, &master) {
            match crate::config::f2_file_in(dir, master.as_deref(), &path.replace('/', "\\")) {
                Ok(bytes) => (Some(bytes), BaseSource::Install),
                Err(_) => {
                    warnings.push(format!(
                        "base file {path}: not in the Fallout 2 install; the lowering starts it \
                         empty"
                    ));
                    (None, BaseSource::Absent)
                }
            }
        } else {
            (None, BaseSource::Absent)
        };
        key.push((
            format!("base file {path}"),
            bytes.as_deref().map_or_else(|| "absent".to_owned(), hash),
        ));
        let text = bytes.map(|b| match String::from_utf8(b) {
            Ok(text) => text,
            Err(e) => {
                warnings.push(format!(
                    "base file {path} is not UTF-8; read with replacement characters"
                ));
                String::from_utf8_lossy(e.as_bytes()).into_owned()
            }
        });
        texts.push(text);
        sources.push((path, source));
    }
    let mut it = texts.into_iter();
    let mut next = || it.next().flatten();
    let base = BaseFiles {
        scripts_lst: next(),
        vault13_gam: next(),
        quests_txt: next(),
        holodisk_txt: next(),
        quests_msg: next(),
        pipboy_msg: next(),
        map_msg: next(),
    };
    Ok((base, sources, key))
}

/// The clip of each response a bark says, by voice type
/// ([`LowerFacts::voices`]), from the world's voice index: its keys are
/// lowercase, and it names a voice type by the actors that have it.
fn bark_voices(
    index: &crate::world::voice::WorldVoiceIndex,
    module: &Module,
) -> BTreeMap<(IrKey, u8), BTreeMap<IrKey, String>> {
    let mut folders: BTreeMap<&str, &IrKey> = BTreeMap::new();
    for base in module.barks.speakers.keys() {
        if let Some(voice) = module.actors.get(base).and_then(|a| a.voice.as_ref())
            && let Some(folder) = index
                .actors_voice_types
                .get(&base.as_str().to_ascii_lowercase())
        {
            folders.insert(folder, voice);
        }
    }
    let said: BTreeMap<String, &IrKey> = module
        .barks
        .profiles
        .iter()
        .flat_map(|p| p.groups.iter().flatten())
        .map(|l| (l.info.form.as_str().to_ascii_lowercase(), &l.info.form))
        .collect();
    let mut out: BTreeMap<(IrKey, u8), BTreeMap<IrKey, String>> = BTreeMap::new();
    for response in &index.responses {
        let (Some(info), Ok(number)) = (
            said.get(&response.info),
            u8::try_from(response.response_index),
        ) else {
            continue;
        };
        let clips: BTreeMap<IrKey, String> = response
            .by_voice_type
            .iter()
            .filter_map(|(folder, key)| {
                Some(((*folders.get(folder.as_str())?).clone(), key.clone()))
            })
            .collect();
        if !clips.is_empty() {
            out.insert(((*info).clone(), number), clips);
        }
    }
    out
}

impl SimInputs {
    /// Opens an output directory and reads everything the stage uses.
    ///
    /// # Errors
    ///
    /// The MIR or the layer is missing or does not open, the index belongs
    /// to another game or names a map the layer lacks, or a base copy of
    /// the install cannot be read.
    pub fn load(out: &Path, options: &SimOptions) -> Result<Self, SimError> {
        let mir = mir::Mir::open(&out.join("mir")).map_err(|e| {
            fail(
                "mir",
                format!("{e}; run extract, or point --out at a finished run"),
            )
        })?;
        let game = mir.game();
        let layer_dir = out.join("mods").join(LAYER_ID);
        let manifest_text = std::fs::read_to_string(layer_dir.join(MANIFEST))
            .map_err(|e| fail(format!("mods/{LAYER_ID}/{MANIFEST}"), e))?;
        let manifest = ModManifest::parse(&manifest_text)
            .map_err(|e| fail(format!("mods/{LAYER_ID}/{MANIFEST}"), e))?;
        let mut warnings = Vec::new();

        let state = read_state(out);
        let has_output = state.as_ref().is_some_and(|s| holds_output(&layer_dir, s));
        let pristine = if has_output {
            Pristine::read(out)?
        } else {
            Pristine::from_layer(&layer_dir, &manifest_text, &manifest)?
        };
        let pristine_manifest = ModManifest::parse(&pristine.manifest)
            .map_err(|e| fail(format!("{STATE_DIR}/pristine/{MANIFEST}"), e))?;

        let (index, from_file) = match placements::read(out)? {
            Some(index) => (index, true),
            None => {
                warnings.push(format!(
                    "{} not found: reconstructed the placement index from the built maps (no \
                     references, so nothing is attached); run the map stage for the full layer",
                    placements::FILE_NAME
                ));
                (
                    placements::reconstruct(&layer_dir, Some(out), game.id())?,
                    false,
                )
            }
        };
        if index.game != game.id() {
            return Err(fail(
                placements::FILE_NAME,
                format!(
                    "the index is for {} but the MIR is {}; the output directory mixes two runs",
                    index.game,
                    game.id()
                ),
            ));
        }
        for entry in &index.maps {
            let registered = pristine_manifest
                .maps
                .iter()
                .any(|m| m.file == format!("{}.map", entry.stem) && m.number == entry.number);
            if !registered {
                return Err(fail(
                    placements::FILE_NAME,
                    format!(
                        "map {} ({}) is not in the layer's manifest; the index is from another \
                         run",
                        entry.stem, entry.number
                    ),
                ));
            }
        }
        let facts = placements::read_facts(out)?;
        if facts.is_none() {
            warnings.push(format!(
                "{} not found (a map stage from before task T9): no walkable masks, exits or \
                 item PIDs; run the map stage again",
                placements::FACTS_FILE
            ));
        }
        if from_file && index.markers.is_empty() && facts.is_none() {
            warnings.push(
                "the placement index has no markers: package locations on markers have no hex"
                    .to_owned(),
            );
        }
        let (packs, strengths, shots) = item_facts(&layer_dir, facts.as_ref(), &mut warnings);
        let mut slice = sim_slice(&index, facts.as_ref())?;
        slice.exit_hexes = exit_hexes(&layer_dir)?;
        let towns = town_maps(out);
        let exits = &slice.exits;
        slice
            .world_exits
            .retain(|map, _| !needs_the_town_map(map, &towns, exits));

        let (base, base_sources, base_key) =
            base_files(&pristine, options.f2.as_deref(), &mut warnings)?;

        let (config, layer_options) = effective_config(out, &options.config)?;
        let read_or =
            |path: PathBuf| std::fs::read(path).map_or_else(|_| "absent".to_owned(), |b| hash(&b));
        let mut key_parts: Vec<(String, String)> = vec![
            ("sim".into(), SIM_VERSION.into()),
            ("transpiler".into(), TRANSPILER_REVISION.into()),
            (
                "foundry.toml [sim]".into(),
                serde_json::to_string(&options.config).unwrap_or_default(),
            ),
            (
                "layer [sim_options]".into(),
                layer_options.map_or_else(|| "absent".to_owned(), |t| hash(t.as_bytes())),
            ),
            (
                "sim options".into(),
                serde_json::to_string(&config).unwrap_or_default(),
            ),
            ("game".into(), game.id().into()),
            (
                "slice".into(),
                hash(
                    serde_json::to_string(&mir.manifest().slice)
                        .unwrap_or_default()
                        .as_bytes(),
                ),
            ),
            (
                "mir manifest".into(),
                read_or(out.join("mir").join("manifest.json")),
            ),
        ];
        key_parts.extend(base_key);
        let map_key = std::fs::read_to_string(out.join("cache").join("map.key"))
            .map_or_else(|_| "absent".to_owned(), |t| t.trim().to_owned());
        key_parts.push(("map stage key".into(), map_key));
        key_parts.push((
            "pristine manifest".into(),
            hash(pristine.manifest.as_bytes()),
        ));
        for (path, bytes) in &pristine.files {
            key_parts.push((format!("pristine {path}"), hash(bytes)));
        }
        key_parts.push(("placement index".into(), hash(index.to_text().as_bytes())));
        key_parts.push((
            "map facts".into(),
            facts
                .as_ref()
                .map_or_else(|| "absent".to_owned(), |f| hash(f.to_text().as_bytes())),
        ));
        key_parts.push(("ammunition packs".into(), format!("{packs:?}")));
        key_parts.push(("weapon strengths".into(), format!("{strengths:?}")));
        key_parts.push(("shots".into(), hash(format!("{shots:?}").as_bytes())));
        let hub_area = hub_area(&layer_dir, options.f2.as_deref());
        key_parts.push((
            "hub area".into(),
            hub_area.map_or_else(|| "none".to_owned(), |a| a.to_string()),
        ));
        let world_areas = crate::world::marker_areas(out);
        let map_areas = world_map_areas(out);
        if !towns.is_empty() {
            let text = serde_json::to_string(&towns).unwrap_or_default();
            key_parts.push(("town maps".into(), hash(text.as_bytes())));
        }
        let start_map = world_start_map(out, &index);
        if let Some(n) = start_map {
            key_parts.push(("start map".into(), n.to_string()));
        }
        if !map_areas.is_empty() {
            let text: Vec<String> = map_areas.iter().map(|(m, a)| format!("{m}={a}")).collect();
            key_parts.push(("world map areas".into(), hash(text.join("\n").as_bytes())));
        }
        if !world_areas.is_empty() {
            let text: Vec<String> = world_areas
                .iter()
                .map(|(m, a)| format!("{m}={a}"))
                .collect();
            key_parts.push(("world areas".into(), hash(text.join("\n").as_bytes())));
        }

        // The clips barks are said with (`crate::world::voice`); a
        // logic-only build names them and holds no files.
        let voice = crate::world::voice::read_world_voice_index(out);
        let voice_files = voice.is_some() && !crate::logic_only::is_logic_only(out);
        if voice.is_some() {
            key_parts.push((
                "voice index".into(),
                format!(
                    "{} files={voice_files}",
                    read_or(out.join(crate::world::voice::WORLD_VOICE_FILE))
                ),
            ));
        }

        Ok(Self {
            out: out.to_owned(),
            game,
            layer: index.layer.clone(),
            index,
            from_file,
            facts,
            packs,
            strengths,
            shots,
            pristine,
            has_output,
            base,
            base_sources,
            config,
            slice,
            warnings,
            key_parts,
            hub_area,
            world_areas,
            map_areas,
            start_map,
            voice,
            voice_files,
        })
    }

    /// The stage cache key (spec 10.3): `sim-1:` and the content hash of
    /// every part, named, in order.
    pub fn cache_key(&self) -> String {
        let lines: Vec<String> = self
            .key_parts
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        format!("{SIM_VERSION}:{}", digest(&lines))
    }

    /// The references that stand for each map's source cells
    /// (`LowerFacts::add_cells`): every placed entry that is not a presence
    /// copy, and every marker of the map's own cells (a marker outside
    /// them, named by a package, is left out), as (map stem, reference).
    pub fn cell_references(&self) -> Vec<(String, IrKey)> {
        let mut out: Vec<(String, IrKey)> = self
            .index
            .placed
            .iter()
            .filter(|p| p.presence_of.is_none())
            .filter_map(|p| Some((p.map.clone(), IrKey(p.reference.clone()?))))
            .chain(
                self.index
                    .markers
                    .iter()
                    .filter(|m| m.source == placements::MarkerSource::Cell)
                    .map(|m| (m.map.clone(), IrKey(m.reference.clone()))),
            )
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// The placed things that notice a step, and where (contracts 14.187);
    /// gas notices a shot there too (14.229).
    fn add_treads(
        &self,
        source: &transpile::source::SimSource,
        module: &Module,
        facts: &mut LowerFacts,
    ) {
        use crate::treads::Kind;
        use transpile::ir::Event;
        let Some((stage, treads)) = self.facts.as_ref().zip(crate::treads::Treads::new()) else {
            return;
        };
        let mut grounds: BTreeMap<(&str, u8), BTreeSet<u32>> = BTreeMap::new();
        for object in &facts.placement.objects {
            if object.marker || object.presence || object.kind == IrKind::Critter {
                continue;
            }
            let Some(reference) = &object.reference else {
                continue;
            };
            let script = object.base.as_ref().and_then(|b| facts.base_scripts.get(b));
            let blocks = script
                .and_then(|s| module.scripts.get(s))
                .map(|s| &s.blocks);
            let has = |f: &dyn Fn(&Event) -> bool| {
                blocks.is_some_and(|blocks| blocks.iter().any(|b| f(&b.event)))
            };
            if !has(&transpile::numbering::is_trigger_event) {
                continue;
            }
            let Some((thing, map)) = source
                .trodden
                .get(reference)
                .zip(stage.maps.iter().find(|m| m.stem == object.map))
            else {
                continue;
            };
            let ground = grounds
                .entry((map.stem.as_str(), object.elevation))
                .or_insert_with(|| {
                    let floors = map.walkable.iter();
                    floors
                        .filter(|w| w.elevation == object.elevation)
                        .flat_map(|w| placements::parse_runs(&w.runs))
                        .flat_map(|[a, b]| a as u32..=b as u32)
                        .collect()
                });
            let turn = self.index.maps.iter().find(|m| m.stem == object.map);
            let turn = turn.and_then(|m| m.world_yaw_deg).unwrap_or(0.0);
            let breaks = |b| source.destruction.contains_key(b);
            let kind = if has(&|e| matches!(e, Event::OnHitWith { .. })) {
                Kind::Cloud
            } else if object.base.as_ref().is_some_and(breaks)
                && has(&|e| matches!(e, Event::OnActivate))
            {
                Kind::Bomb
            } else {
                Kind::Plain
            };
            if let Some(tread) = treads.of(thing, object.hex, turn, ground, kind) {
                facts.treads.insert(reference.clone(), tread);
            }
        }
    }

    /// The weapons scripts fire, and where each shot ends (contracts 14.184).
    fn add_guns(&self, module: &Module, facts: &mut LowerFacts) {
        let Some((stage, frame)) = self.facts.as_ref().zip(crate::treads::frame()) else {
            return;
        };
        let mut grounds: BTreeMap<(&str, u8), BTreeSet<u32>> = BTreeMap::new();
        for (weapon, guns) in &module.runtime.guns {
            let Some(shot) = facts.pids.get(weapon).and_then(|pid| self.shots.get(pid)) else {
                continue;
            };
            facts.shots.insert(weapon.clone(), shot.clone());
            for (gun, aimed) in guns {
                let mut stands = facts.placement.of_reference(gun);
                let Some(o) = stands.find(|o| !o.presence) else {
                    continue;
                };
                let turn = self.index.maps.iter().find(|m| m.stem == o.map);
                let turn = turn.and_then(|m| m.world_yaw_deg).unwrap_or(0.0);
                let Some(map) = stage.maps.iter().find(|m| m.stem == o.map) else {
                    continue;
                };
                // From where it is to what sets it off, else from its hex.
                let by = aimed.set_off_by.as_ref().and_then(|(by, off)| {
                    let mut stands = facts.placement.of_reference(by);
                    let by = stands.find(|b| !b.presence && b.map == o.map)?;
                    let start = crate::guns::start(&frame, by.hex, *off, turn)?;
                    Some((start, by.elevation))
                });
                let own = || crate::guns::start(&frame, o.hex, [0; 3], turn);
                let Some((start, elevation)) = by.or_else(|| Some((own()?, o.elevation))) else {
                    continue;
                };
                let ground = grounds
                    .entry((map.stem.as_str(), elevation))
                    .or_insert_with(|| {
                        let floors = map.walkable.iter().filter(|w| w.elevation == elevation);
                        floors
                            .flat_map(|w| placements::parse_runs(&w.runs))
                            .flat_map(|[a, b]| a as u32..=b as u32)
                            .collect()
                    });
                let way = crate::guns::way(&frame, start, aimed.turn, turn, shot.range, ground);
                if let Some(hexes) = way {
                    let key = (weapon.clone(), gun.clone());
                    let line = transpile::lowered::GunLine { elevation, hexes };
                    facts.gun_lines.insert(key, line);
                }
            }
        }
    }

    /// The facts the lowering reads beyond the module.
    fn lower_facts(&self, source: &transpile::source::SimSource, module: &Module) -> LowerFacts {
        let mut facts = LowerFacts::of_slice(&self.slice);
        facts.add_cells(source, module, self.cell_references());
        // Gap S is closed (since engine `92c24dc`; pin `c35b55c`): the programs' rows are
        // `[[scripts]]` rows in a block of the layer's own, no whole
        // `scripts.lst` ships.
        facts.script_rows = transpile::lowered::ScriptRows::Manifest {
            key: Some(self.layer.clone()),
        };
        facts.start_map = self.start_map;
        facts.health = health_scale(self.game);
        facts.book_skills = book_skills(self.game);
        facts.book_points = source
            .settings
            .get("fBookPerkBonus")
            .map_or(1, |v| v.round() as i32);
        // A map marker standing in a cell of the layer's maps is in the
        // hub's area: `ShowMap` of it marks the area known.
        if let Some(area) = self.hub_area {
            let cells: BTreeSet<&IrKey> = facts.map_cells.values().flatten().collect();
            for (marker, m) in &source.map_markers {
                if m.cell.as_ref().is_some_and(|c| cells.contains(c)) {
                    facts.marker_areas.insert(marker.clone(), area);
                }
            }
        }
        // A whole-world layer (`crate::world`): every marker of every
        // area marks its own area.
        for (marker, area) in &self.world_areas {
            facts.marker_areas.insert(IrKey(marker.clone()), *area);
        }
        // A whole-world layer: each placed reference's and marker's map's
        // area, for a displayed objective's targets.
        if !self.map_areas.is_empty() {
            let placed = self
                .index
                .placed
                .iter()
                .filter(|p| p.presence_of.is_none())
                .filter_map(|p| Some((p.reference.clone()?, p.map.as_str())));
            let markers = self
                .index
                .markers
                .iter()
                .map(|m| (m.reference.clone(), m.map.as_str()));
            for (reference, map) in placed.chain(markers) {
                if let Some(&area) = self.map_areas.get(map) {
                    facts
                        .reference_areas
                        .entry(IrKey(reference))
                        .or_insert(area);
                }
            }
        }
        if let Some(voice) = &self.voice {
            facts.voices = bark_voices(voice, module);
            facts.voice_files = self.voice_files;
        }
        if let Some(stage) = &self.facts {
            for (item, pid) in &stage.items {
                facts.pids.insert(IrKey(item.clone()), *pid);
            }
            for kind in &stage.made {
                let base = IrKey(kind.base.clone());
                facts.pids.entry(base.clone()).or_insert(kind.pid);
                let kit = kind.kit.iter();
                let kit = kit.map(|k| (k.pid, k.count as i32, k.put_on)).collect();
                facts.made.insert(base, kit);
            }
            facts.packs = self.packs.clone();
            facts.strengths = self.strengths.clone();
            facts.interiors = stage
                .maps
                .iter()
                .filter(|m| m.interior)
                .map(|m| m.stem.clone())
                .collect();
            // A whole-world exterior's hexes by source cell: `GetInCell`
            // on a map of several cells asks the subject's hex.
            for m in stage.maps.iter().filter(|m| m.cells.len() > 1) {
                let cells = m
                    .cells
                    .iter()
                    .map(|c| (IrKey(c.cell.clone()), placements::parse_runs(&c.runs)))
                    .collect();
                facts.cell_hexes.insert(m.stem.clone(), cells);
                // Each cell's editor id (the prefix rule), when the cells
                // the references stand in did not give it.
                for c in &m.cells {
                    let fact = facts.cells.entry(IrKey(c.cell.clone())).or_default();
                    if fact.editor_id.is_none() {
                        fact.editor_id = c.editor_id.clone();
                    }
                }
            }
        }
        for entry in &self.index.placed {
            if let Some(lock) = &entry.lock
                && let (Some(key), Some(pid)) = (&lock.key, lock.key_pid)
            {
                facts.pids.insert(IrKey(key.clone()), pid);
            }
        }
        self.add_guns(module, &mut facts);
        // A trigger volume starts disabled as its source does
        // (`PlacedObject::hidden`, spec 5.7).
        for object in &mut facts.placement.objects {
            if object.trigger.is_some()
                && let Some(reference) = &object.reference
            {
                object.hidden = source
                    .refs
                    .get(reference)
                    .is_some_and(|r| r.initially_disabled);
            }
        }
        for object in &self.slice.placement.objects {
            if object.kind == IrKind::Critter || (object.marker && object.trigger.is_none()) {
                continue;
            }
            if let Some(base) = &object.base
                && let Some(script) = source.base_scripts.get(base)
            {
                facts
                    .base_scripts
                    .insert(base.clone(), SimId::of(SimKind::Script, script));
            }
        }
        self.add_treads(source, module, &mut facts);
        // And of the containers scripts make (contracts 14.185).
        for base in self.slice.made.keys() {
            let thing = source.bases.get(base).filter(|b| b.sig == "CONT");
            if let Some(script) = thing.and_then(|b| b.script.as_ref()) {
                let id = SimId::of(SimKind::Script, script);
                facts.base_scripts.insert(base.clone(), id);
            }
        }
        facts
    }
}

// ---- The run ------------------------------------------------------------------

/// What the build and the lowering made, or why they did not.
pub struct Built {
    /// The module, when the build ran.
    pub module: Option<Module>,
    /// The lowering's output, when it ran.
    pub lowered: Option<LowerOutput>,
    /// The hash of the canonical JSON of what the build read (the MIR rows).
    pub source_hash: Option<String>,
    /// Build errors (a failed build or lowering, a panic), with the step.
    pub errors: Vec<String>,
}

fn panic_text(payload: Box<dyn std::any::Any + Send>) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_else(|| "a panic without a message".to_owned())
}

/// Builds and lowers in memory. Never fails: a failure is a build error.
pub fn build(inputs: &SimInputs) -> Built {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    let mut built = Built {
        module: None,
        lowered: None,
        source_hash: None,
        errors: Vec::new(),
    };
    let mir = match mir::Mir::open(&inputs.out.join("mir")) {
        Ok(mir) => mir,
        Err(e) => {
            built.errors.push(format!("open the MIR: {e}"));
            return built;
        }
    };
    let source = {
        let _t = crate::timings::span("read the source (transpile::source::load)");
        match catch_unwind(AssertUnwindSafe(|| {
            transpile::source::load(&mir, &inputs.slice)
        })) {
            Ok(Ok(mut source)) => {
                blast_figures(&mut source, inputs.game);
                source
            }
            Ok(Err(e)) => {
                built.errors.push(format!("transpile::source::load: {e}"));
                return built;
            }
            Err(p) => {
                built.errors.push(format!(
                    "transpile::source::load panicked: {}",
                    panic_text(p)
                ));
                return built;
            }
        }
    };
    built.source_hash = Some(hash(
        serde_json::to_string(&source)
            .unwrap_or_default()
            .as_bytes(),
    ));
    let module = {
        let _t = crate::timings::span("build the module (transpile::build_module)");
        match catch_unwind(AssertUnwindSafe(|| {
            transpile::build_module(&source, &inputs.slice, &inputs.config)
        })) {
            Ok(Ok(module)) => module,
            Ok(Err(e)) => {
                built.errors.push(format!("transpile::build_module: {e}"));
                return built;
            }
            Err(p) => {
                built.errors.push(format!(
                    "transpile::build_module panicked: {}",
                    panic_text(p)
                ));
                return built;
            }
        }
    };
    let facts = inputs.lower_facts(&source, &module);
    let lowered = {
        let _t = crate::timings::span("lower (transpile::lower_layer)");
        lower(&module, &facts, &inputs.base, &inputs.config)
    };
    match lowered {
        Ok(out) => built.lowered = Some(out),
        Err(e) => built.errors.push(e),
    }
    // A copy nothing could ever show (contracts 14.95).
    let lost = transpile::package_bus::lost_copies(&module, &facts);
    built.errors.extend(lost);
    built.module = Some(module);
    built
}

/// The one call into the lowering (its signature may still move).
fn lower(
    module: &Module,
    facts: &LowerFacts,
    base: &BaseFiles,
    config: &SimConfig,
) -> Result<LowerOutput, String> {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    match catch_unwind(AssertUnwindSafe(|| {
        transpile::lower_layer(module, facts, base, config)
    })) {
        Ok(Ok(out)) => Ok(out),
        Ok(Err(e)) => Err(format!("transpile::lower_layer: {e}")),
        Err(p) => Err(format!(
            "transpile::lower_layer panicked: {}",
            panic_text(p)
        )),
    }
}

/// What one map got.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapAttached {
    /// The map's stem.
    pub map: String,
    /// The map script's row, when it has one.
    pub map_script: Option<u32>,
    /// Object script records attached.
    pub objects: usize,
    /// Spatial records attached.
    pub spatial: usize,
}

/// The endgame slides' art manifest, under `--out` (contracts 11.18): the
/// slides in show order, as the art stage reads them (`stem`, `narration`,
/// `source_texture` or `source_video`, `voice_files`, `pan`), each with
/// its line (`info`) so the art stage can find the line's voice files in
/// the install. Removed when the module shows no slide.
pub const SLIDES_MANIFEST: &str = "cache/sim/endgame-slides.json";

fn write_slides_manifest(
    out: &Path,
    module: Option<&transpile::ir::Module>,
) -> Result<(), SimError> {
    let path = out.join(SLIDES_MANIFEST);
    let slides = module.map(|m| m.endings.slides()).unwrap_or_default();
    if slides.is_empty() {
        let _ = std::fs::remove_file(&path);
        return Ok(());
    }
    let entries: Vec<serde_json::Value> = slides
        .iter()
        .map(|s| {
            serde_json::json!({
                "stem": s.art,
                "narration": s.narration,
                "source_texture": s.texture.as_ref().map(|t| format!("textures/{t}.dds")),
                "source_video": s.video.as_ref().map(|v| format!("Video/{v}")),
                "voice_files": [],
                "pan": 0,
                "info": s.info.as_ref().map(|i| i.form.as_str().to_owned()),
            })
        })
        .collect();
    let text = serde_json::to_string_pretty(&serde_json::json!({ "slides": entries }))
        .unwrap_or_default()
        + "\n";
    std::fs::write(&path, text).map_err(|e| fail(SLIDES_MANIFEST, e))
}

/// Writes the lowering's output into the layer through `emit`. Returns
/// what each map got and the new state.
fn write_layer(
    inputs: &SimInputs,
    out: &LowerOutput,
) -> Result<(Vec<MapAttached>, State), SimError> {
    let layer_dir = inputs.out.join("mods").join(LAYER_ID);
    let current = {
        let _t = crate::timings::span("read the layer");
        map_builder::read_layer(&layer_dir).map_err(|e| fail("read the layer", e))?
    };
    let manifest = ModManifest::parse(&inputs.pristine.manifest)
        .map_err(|e| fail(format!("{STATE_DIR}/pristine/{MANIFEST}"), e))?;
    let mut layer = emit::ModLayer::from_manifest(manifest).map_err(|e| fail(MANIFEST, e))?;
    // The map stage's files: the layer's, without this stage's earlier
    // output, with the pristine copies back in place.
    let previous: BTreeSet<String> = if inputs.has_output {
        read_state(&inputs.out)
            .map(|s| s.written.into_keys().collect())
            .unwrap_or_default()
    } else {
        BTreeSet::new()
    };
    for (path, bytes) in current.files() {
        if previous.contains(path) || inputs.pristine.files.contains_key(path) {
            continue;
        }
        layer
            .insert(path, bytes.clone())
            .map_err(|e| fail(path.clone(), e))?;
    }
    for (path, bytes) in &inputs.pristine.files {
        layer
            .insert(path, bytes.clone())
            .map_err(|e| fail(path.clone(), e))?;
    }
    // The lowering's files.
    for (path, bytes) in &out.lowered.files {
        layer
            .insert(path, bytes.clone())
            .map_err(|e| fail(path.clone(), e))?;
    }
    // Attach the scripts to the pristine maps.
    let mut attached = Vec::new();
    {
        let _t = crate::timings::span("attach scripts to the maps");
        let protos: Vec<(String, Vec<u8>)> = layer
            .files()
            .iter()
            .filter(|(p, _)| p.starts_with("proto/"))
            .map(|(p, b)| (p.clone(), b.clone()))
            .collect();
        let catalog_files = proto_tree(protos)?;
        let catalog = vault_formats::pro_catalog::LocalPrototypeCatalog::for_game(
            &catalog_files,
            vault_formats::GameProfile::Fallout2,
        );
        for plan in &out.plan.maps {
            if plan.attachments.is_empty() && plan.map_script.is_none() {
                continue;
            }
            let path = format!("maps/{}.map", plan.map);
            let Some(bytes) = inputs.pristine.files.get(&path) else {
                return Err(fail(
                    path,
                    "the lowering names a map the layer does not hold",
                ));
            };
            let new = emit::map::attach_scripts_and_open(
                bytes,
                &catalog,
                &plan.attachments,
                plan.map_script,
                &plan.low,
            )
            .map_err(|e| fail(path.clone(), e))?;
            layer
                .insert(&path, new)
                .map_err(|e| fail(path.clone(), e))?;
            attached.push(MapAttached {
                map: plan.map.clone(),
                map_script: plan.map_script,
                objects: plan
                    .attachments
                    .iter()
                    .filter(|a| matches!(a.site, emit::map::ScriptSite::Object { .. }))
                    .count(),
                spatial: plan
                    .attachments
                    .iter()
                    .filter(|a| matches!(a.site, emit::map::ScriptSite::Spatial { .. }))
                    .count(),
            });
        }
    }
    for row in &out.plan.script_rows {
        layer
            .register_script(&row.file, row.index, row.local_vars)
            .map_err(|e| fail(MANIFEST, e))?;
    }
    // The readers (SPEC-024a Revision 7): definition, message file and
    // manifest row each.
    let mut reader_files: BTreeSet<String> = BTreeSet::new();
    for reader in &out.plan.readers {
        let files = layer
            .register_reader(&reader.id, &reader.reader, "english")
            .map_err(|e| fail(format!("reader {}", reader.id), e))?;
        reader_files.insert(files.definition_path);
        reader_files.insert(files.messages_path);
    }
    for row in &out.plan.global_scripts {
        layer
            .add_global_script(&row.file, row.repeat, row.kind)
            .map_err(|e| fail(MANIFEST, e))?;
    }
    for row in &out.plan.hooks {
        layer
            .add_hook(&row.point, &row.file, &row.procedure)
            .map_err(|e| fail(MANIFEST, e))?;
    }
    {
        let _t = crate::timings::span("write the layer");
        layer.write(&layer_dir).map_err(|e| {
            // A hook on a program that fell back: the reason is there.
            let empty = out
                .plan
                .fallbacks
                .iter()
                .map(|f| format!("\n{}", empty_program(f)));
            fail(
                "write the layer",
                format!("{e}{}", empty.collect::<String>()),
            )
        })?;
    }
    // The state: every file this stage wrote or replaced, as it is now.
    let mut written = BTreeMap::new();
    let manifest_text = layer.manifest_text().map_err(|e| fail(MANIFEST, e))?;
    written.insert(MANIFEST.to_owned(), hash(manifest_text.as_bytes()));
    // The README is made from the manifest (it lists the scripts too).
    let readme = vault_formats::mod_manifest::README;
    if let Ok(bytes) = std::fs::read(layer_dir.join(readme)) {
        written.insert(readme.to_owned(), hash(&bytes));
    }
    for (path, bytes) in layer.files() {
        let ours = out.lowered.files.contains_key(path)
            || inputs.pristine.files.contains_key(path)
            || reader_files.contains(path);
        if ours {
            written.insert(path.clone(), hash(bytes));
        }
    }
    Ok((
        attached,
        State {
            key: inputs.cache_key(),
            written,
        },
    ))
}

/// The prototypes of the layer as a read-only file tree.
fn proto_tree(files: Vec<(String, Vec<u8>)>) -> Result<impl vault_formats::Vfs, SimError> {
    use vault_formats::vfs::{ByteSource, MemoryDir, MemoryMount};
    let entries = files
        .into_iter()
        .map(|(path, bytes)| Ok((path, ByteSource::new(bytes).map_err(|e| fail("proto", e))?)))
        .collect::<Result<Vec<_>, SimError>>()?;
    let tree = MemoryDir::new(entries).map_err(|e| fail("proto", e))?;
    MemoryMount {
        profile: vault_formats::GameProfile::Fallout2,
        loose: Some(tree),
        ..MemoryMount::default()
    }
    .mount()
    .map_err(|e| fail("proto", e))
}

// ---- The report ---------------------------------------------------------------

/// The line for a program that could not be compiled and is empty in the
/// layer. Whoever runs it has no script at all, so it is an error of the
/// stage unless the options allow it (contracts 14.72).
fn empty_program(f: &transpile::lowered::ProgramFallback) -> String {
    format!(
        "program {} ({} for {}) fell back to an empty program: {}",
        f.stem, f.kind, f.owner, f.reason
    )
}

/// The line for a program one run of which could pass the instructions the
/// engine lets a run execute: there it ends the program for good, so this
/// is as bad as an empty one (contracts 14.72).
fn long_program(p: &transpile::lowered::ProgramPlan) -> Option<String> {
    let most = transpile::codegen::MAX_INSTRUCTIONS;
    (p.size.instructions > most).then(|| {
        format!(
            "program {} ({} for {}) can execute {} instructions in one run, from {} (the engine \
             ends it at {most})",
            p.stem, p.kind, p.owner, p.size.instructions, p.size.run_from
        )
    })
}

/// The lines for the programs the pinned engine would refuse at load, by its
/// own check with its own step budget, with and without the sfall words: a
/// refused program never runs (contracts 14.113).
fn refused_programs(files: &BTreeMap<String, Vec<u8>>) -> Vec<String> {
    use vault_vm::stack_check::{self, Table};
    use vault_vm::{IntProgram, WordSet};
    let sets = [WordSet::FALLOUT2, WordSet::FALLOUT2_SFALL].map(|w| w.with_mods(true));
    let refusal = |name: &str, bytes: &[u8]| -> Option<String> {
        sets.iter().find_map(|words| {
            let program = match IntProgram::parse_in(bytes, words, false) {
                Ok(program) => program,
                Err(e) => return Some(e.to_string()),
            };
            let findings = stack_check::check(
                name,
                &program,
                &Table::new(words.clone()),
                stack_check::exceptions(words),
            );
            (!findings.is_empty()).then(|| stack_check::summary(&findings))
        })
    };
    let programs: Vec<(&String, &Vec<u8>)> =
        files.iter().filter(|(f, _)| f.ends_with(".int")).collect();
    let jobs = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
    let refusal = &refusal;
    std::thread::scope(|scope| {
        let parts: Vec<_> = programs
            .chunks(programs.len().div_ceil(jobs).max(1))
            .map(|part| {
                scope.spawn(move || {
                    part.iter()
                        .filter_map(|(file, bytes)| {
                            let name = file.rsplit('/').next().unwrap_or(file);
                            let why = refusal(name, bytes)?;
                            Some(format!(
                                "program {name}: the engine refuses it at load: {why}"
                            ))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        parts
            .into_iter()
            .flat_map(|part| part.join().expect("the load check does not panic"))
            .collect()
    })
}

/// The programs nearest to one of the engine's limits.
#[derive(Debug, Clone, Default)]
pub struct Headroom {
    /// What is counted, and the most the engine takes.
    pub what: &'static str,
    pub most: usize,
    /// The [`Headroom::LISTED`] programs with the most of it, the most first.
    pub nearest: Vec<String>,
}

impl Headroom {
    /// How many programs each limit lists.
    pub const LISTED: usize = 10;
}

/// [`SimReport::headroom`] of the programs.
fn headroom(programs: &[transpile::lowered::ProgramPlan]) -> Vec<Headroom> {
    use transpile::codegen as limit;
    use transpile::lowered::ProgramSize;
    type Of = fn(&ProgramSize) -> (usize, &str);
    let limits: [(&'static str, usize, Of); 6] = [
        ("values a procedure holds", limit::MAX_FRAME_VALUES, |s| {
            (s.held, &s.held_in)
        }),
        (
            "values on the stack along a chain of calls",
            limit::STACK_VALUES,
            |s| (s.peak, ""),
        ),
        ("program variables", limit::MAX_PROGRAM_VARIABLES, |s| {
            (s.variables, "")
        }),
        (
            "instructions one run executes on its longest path",
            limit::MAX_INSTRUCTIONS,
            |s| (s.instructions, &s.run_from),
        ),
        ("bytes of a string", emit::int::MAX_STRING_BYTES, |s| {
            (s.longest_text, "")
        }),
        ("bytes of a program", emit::int::MAX_IMAGE_BYTES, |s| {
            (s.bytes, "")
        }),
    ];
    limits
        .into_iter()
        .map(|(what, most, of)| {
            let mut all: Vec<_> = programs.iter().collect();
            all.sort_by_key(|p| (std::cmp::Reverse(of(&p.size).0), p.stem.clone()));
            let nearest = all
                .into_iter()
                .take(Headroom::LISTED)
                .map(|p| {
                    let (n, procedure) = of(&p.size);
                    let mut line = format!("{n}: {} ({} for {}", p.stem, p.kind, p.owner);
                    if !p.editor_id.is_empty() && p.editor_id != p.owner {
                        let _ = write!(line, ", {}", p.editor_id);
                    }
                    line.push(')');
                    if !procedure.is_empty() {
                        let _ = write!(line, ", {procedure}");
                    }
                    if most == limit::MAX_INSTRUCTIONS && p.size.loops {
                        line.push_str(", with a loop");
                    }
                    if p.size.compact {
                        line.push_str(", compact code");
                    }
                    line
                })
                .collect();
            Headroom {
                what,
                most,
                nearest,
            }
        })
        .collect()
}

/// The stage's result, for the report and the console.
#[derive(Debug, Clone)]
pub struct SimReport {
    /// The source game's name and id, the layer.
    pub game: String,
    pub game_id: String,
    pub layer: String,
    /// The run wrote nothing in the layer (`--report-only`).
    pub report_only: bool,
    /// Goals of packages on an exit hex and where they went, with the
    /// person's name (contracts 14.177).
    pub exit_places: Vec<String>,
    /// Warnings of the load.
    pub warnings: Vec<String>,
    /// Build errors.
    pub errors: Vec<String>,
    /// The programs nearest to each limit the engine sets a program.
    pub headroom: Vec<Headroom>,
    /// Programs by kind, and in all.
    pub programs: BTreeMap<String, usize>,
    pub program_count: usize,
    /// Files of the lowering that are not programs: path and bytes.
    pub tables: Vec<(String, usize)>,
    /// The lowering's summary line.
    pub summary: Option<transpile::lowered::Summary>,
    /// The build's per-section summary (`transpile::diag::summarize`).
    pub build_sections: Vec<SectionSummary>,
    /// What the source calls and no table of the converter knows.
    pub unknown: Vec<UnknownCall>,
    /// The lowering's per-section counts.
    pub lower_sections: Vec<(&'static str, SectionCounts)>,
    /// What each map got (attachments planned when nothing was written).
    pub maps: Vec<MapAttached>,
    /// `[[scripts]]` (a summary), `[[global_scripts]]` and `[[hooks]]` rows.
    pub manifest_rows: Vec<String>,
    /// Each leveled item list an item call names, as resolved: one line.
    pub leveled: Vec<String>,
    /// The readers by kind: terminals, item texts, message boxes, notes.
    pub readers: BTreeMap<&'static str, usize>,
    /// What the readers could not express or had to shorten: one line each.
    pub reader_notes: Vec<String>,
    /// Engine gaps the build ran into: letter, count, an example.
    pub gaps: Vec<(char, usize, String)>,
    /// The scripted conversations (`transpile::conversation::summary`).
    pub conversations: Vec<String>,
    /// The ambient lines (`transpile::barks::summary`).
    pub barks: Vec<String>,
    /// Inputs: placed entries, markers, triggers; maps with walk data.
    pub placed: usize,
    pub markers: usize,
    pub triggers: usize,
    pub walk_maps: usize,
    pub exits: usize,
    /// Where the base copies came from.
    pub base_sources: Vec<(&'static str, BaseSource)>,
    /// The hash of what the build read.
    pub source_hash: Option<String>,
    /// The stage cache key and its parts.
    pub cache_key: String,
    pub key_parts: Vec<(String, String)>,
}

/// The engine gaps of spec 11 the module and the lowering run into: the
/// `gap X` a finding names, and the structures that always need one.
fn gaps_of(module: Option<&Module>, lowered: Option<&LowerOutput>) -> Vec<(char, usize, String)> {
    let mut found: BTreeMap<char, (usize, String)> = BTreeMap::new();
    let mut add = |letter: char, what: String| {
        let entry = found.entry(letter).or_insert((0, what));
        entry.0 += 1;
    };
    let messages = module.into_iter().flat_map(|m| m.diagnostics.iter()).chain(
        lowered
            .into_iter()
            .flat_map(|l| l.lowered.diagnostics.iter()),
    );
    for diag in messages {
        let text = &diag.message;
        let mut rest = text.as_str();
        while let Some(at) = rest.find("gap ") {
            let tail = &rest[at + 4..];
            if let Some(letter) = tail.chars().next()
                && letter.is_ascii_uppercase()
                && !tail[1..].starts_with(|c: char| c.is_ascii_alphanumeric())
            {
                add(letter, format!("{}: {}", diag.category.name(), text));
            }
            rest = tail;
        }
    }
    if let Some(l) = lowered {
        if !l.plan.programs.is_empty() {
            add(
                'A',
                "every program is assembled by emit's local adapter".into(),
            );
        }
        if l.lowered.files.contains_key("scripts/scripts.lst") {
            add('S', "a whole scripts.lst ships (owner decision 7)".into());
        }
    }
    if let Some(m) = module {
        for _ in m.terminal_programs.values() {
            add('T', "terminals are no-head dialogues".into());
        }
        for run in m.runs.values() {
            if run.presence_maps() > 0 {
                add(
                    'P',
                    "presence copies stand in for critters crossing maps".into(),
                );
            }
        }
        for _ in m.groups.values() {
            add(
                'U',
                "group changes from code outside dialogue show up to 60 s late".into(),
            );
        }
        for q in m.quests.values() {
            if q.objectives.iter().any(|o| !o.targets.is_empty()) {
                add('O', "objective targets are kept, not shown".into());
            }
        }
    }
    found
        .into_iter()
        .map(|(letter, (count, what))| (letter, count, what))
        .collect()
}

fn lower_sections(out: &LowerOutput) -> Vec<(&'static str, SectionCounts)> {
    let c = &out.plan.counts;
    vec![
        ("dialogue", c.dialogue.clone()),
        ("scripts", c.scripts.clone()),
        ("quests", c.quests.clone()),
        ("state", c.state.clone()),
        ("terminals", c.terminals.clone()),
        ("packages", c.packages.clone()),
    ]
}

impl SimReport {
    /// The report of a build. `maps` is what the writing run attached;
    /// empty, the plan's.
    pub fn new(
        inputs: &SimInputs,
        built: &Built,
        maps: Vec<MapAttached>,
        report_only: bool,
    ) -> Self {
        let mut programs: BTreeMap<String, usize> = BTreeMap::new();
        let mut tables = Vec::new();
        let mut manifest_rows = Vec::new();
        let mut maps = maps;
        if let Some(out) = &built.lowered {
            for p in &out.plan.programs {
                *programs.entry(p.kind.to_owned()).or_default() += 1;
            }
            for (path, bytes) in &out.lowered.files {
                if !path.ends_with(".int") {
                    tables.push((path.clone(), bytes.len()));
                }
            }
            if let (Some(first), Some(last)) =
                (out.plan.script_rows.first(), out.plan.script_rows.last())
            {
                manifest_rows.push(format!(
                    "[[scripts]] {} rows, script index {} to {} (dialogue lists {} to {})",
                    out.plan.script_rows.len(),
                    first.index,
                    last.index,
                    first.index + 1,
                    last.index + 1
                ));
            }
            for row in &out.plan.global_scripts {
                manifest_rows.push(format!(
                    "[[global_scripts]] file = {}, repeat = {}, type = {}",
                    row.file, row.repeat, row.kind
                ));
            }
            for row in &out.plan.hooks {
                manifest_rows.push(format!(
                    "[[hooks]] point = {}, file = {}, procedure = {}",
                    row.point, row.file, row.procedure
                ));
            }
            if maps.is_empty() {
                maps = out
                    .plan
                    .maps
                    .iter()
                    .filter(|p| !p.attachments.is_empty() || p.map_script.is_some())
                    .map(|p| MapAttached {
                        map: p.map.clone(),
                        map_script: p.map_script,
                        objects: p
                            .attachments
                            .iter()
                            .filter(|a| matches!(a.site, emit::map::ScriptSite::Object { .. }))
                            .count(),
                        spatial: p
                            .attachments
                            .iter()
                            .filter(|a| matches!(a.site, emit::map::ScriptSite::Spatial { .. }))
                            .count(),
                    })
                    .collect();
            }
        }
        let mut warnings = inputs.warnings.clone();
        let of_module = built.module.iter().flat_map(|m| &m.diagnostics);
        let of_programs = built.lowered.iter().flat_map(|l| &l.lowered.diagnostics);
        let findings = of_module.chain(of_programs);
        warnings.extend(
            findings
                .filter(|d| d.category.told())
                .map(|d| d.message.clone()),
        );
        let exit_places = built
            .module
            .iter()
            .flat_map(|m| &m.diagnostics)
            .filter(|d| d.category == transpile::diag::Category::ExitPlace)
            .map(|d| format!("{}: {}", d.subject, d.message))
            .collect();
        let mut errors = built.errors.clone();
        let empty = built.lowered.iter().flat_map(|l| &l.plan.fallbacks);
        let long = built.lowered.iter().flat_map(|l| &l.plan.programs);
        let unfit = empty
            .map(empty_program)
            .chain(long.filter_map(long_program))
            .chain(
                built
                    .lowered
                    .iter()
                    .flat_map(|l| refused_programs(&l.lowered.files)),
            );
        if inputs.config.empty_programs {
            warnings.extend(unfit);
        } else {
            errors.extend(unfit);
        }
        let headroom = built
            .lowered
            .as_ref()
            .map(|l| headroom(&l.plan.programs))
            .unwrap_or_default();
        Self {
            game: inputs.game.display_name().to_owned(),
            game_id: inputs.game.id().to_owned(),
            layer: inputs.layer.clone(),
            report_only,
            warnings,
            exit_places,
            errors,
            headroom,
            program_count: programs.values().sum(),
            programs,
            tables,
            summary: built.lowered.as_ref().map(|l| l.plan.summary),
            build_sections: built
                .module
                .as_ref()
                .map(transpile::diag::summarize)
                .unwrap_or_default(),
            unknown: built
                .module
                .as_ref()
                .map(transpile::diag::unknown_calls)
                .unwrap_or_default(),
            lower_sections: built
                .lowered
                .as_ref()
                .map(lower_sections)
                .unwrap_or_default(),
            maps,
            manifest_rows,
            readers: built
                .lowered
                .as_ref()
                .map(|l| {
                    let mut out: BTreeMap<&'static str, usize> = BTreeMap::new();
                    for r in &l.plan.readers {
                        let what = match r.what {
                            transpile::lowered::ReaderWhat::Terminal => "terminal menus",
                            transpile::lowered::ReaderWhat::ItemText => "terminal item texts",
                            transpile::lowered::ReaderWhat::MessageBox => {
                                "message boxes with buttons"
                            }
                            transpile::lowered::ReaderWhat::Note => "notes",
                            transpile::lowered::ReaderWhat::Bed => "beds",
                        };
                        *out.entry(what).or_default() += 1;
                    }
                    out
                })
                .unwrap_or_default(),
            reader_notes: built
                .lowered
                .as_ref()
                .map(|l| {
                    l.plan
                        .reader_notes
                        .iter()
                        .map(|(owner, what)| format!("{owner}: {what}"))
                        .collect()
                })
                .unwrap_or_default(),
            leveled: built
                .lowered
                .as_ref()
                .map(|l| {
                    l.plan
                        .leveled
                        .iter()
                        .map(|r| {
                            let items: Vec<String> = r
                                .items
                                .iter()
                                .map(|(item, n, pid)| match pid {
                                    Some(pid) => format!("{item} × {n} (PID {pid:#010x})"),
                                    None => format!("{item} × {n} (no PID: left out)"),
                                })
                                .collect();
                            if items.is_empty() {
                                format!("{}: gives nothing at level 1", r.list)
                            } else {
                                format!("{}: {}", r.list, items.join(", "))
                            }
                        })
                        .collect()
                })
                .unwrap_or_default(),
            gaps: gaps_of(built.module.as_ref(), built.lowered.as_ref()),
            barks: built
                .module
                .as_ref()
                .map(transpile::barks::summary)
                .unwrap_or_default(),
            conversations: built
                .module
                .as_ref()
                .map(|m| {
                    if m.packages
                        .values()
                        .any(|p| p.kind == transpile::ir::PackageKind::Dialogue)
                        || !m.conversations.is_empty()
                    {
                        transpile::conversation::summary(m)
                    } else {
                        Vec::new()
                    }
                })
                .unwrap_or_default(),
            placed: inputs.index.placed.len(),
            markers: inputs.index.markers.len(),
            triggers: inputs.index.triggers.len(),
            walk_maps: inputs.slice.walkable.len(),
            exits: inputs.slice.exits.values().map(Vec::len).sum(),
            base_sources: inputs.base_sources.clone(),
            source_hash: built.source_hash.clone(),
            cache_key: inputs.cache_key(),
            key_parts: inputs.key_parts.clone(),
        }
    }

    /// The counts of the lowering's section `name`.
    pub fn section(&self, name: &str) -> Option<&SectionCounts> {
        self.lower_sections
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, c)| c)
    }

    /// The failure the command exits with: `Some` when the build or the
    /// lowering failed or a program came out empty (the report still lists
    /// the errors), `None` for a run with no build error. Counted fallbacks
    /// are not errors.
    pub fn failure(&self) -> Option<String> {
        if self.errors.is_empty() {
            return None;
        }
        Some(format!(
            "the simulation stage had {} build error{} (details in {REPORT_FILE})",
            self.errors.len(),
            if self.errors.len() == 1 { "" } else { "s" }
        ))
    }

    /// The lines the command prints.
    pub fn console_lines(&self) -> Vec<String> {
        let mut lines = vec![
            format!("game: {} ({})", self.game, self.game_id),
            format!("layer: {}", self.layer),
            format!(
                "inputs: {} placed, {} markers, {} triggers; walk data for {} maps, {} exits",
                self.placed, self.markers, self.triggers, self.walk_maps, self.exits
            ),
        ];
        let kinds: Vec<String> = self
            .programs
            .iter()
            .map(|(k, n)| format!("{n} {k}"))
            .collect();
        lines.push(format!(
            "programs: {} ({})",
            self.program_count,
            kinds.join(", ")
        ));
        for (name, c) in &self.lower_sections {
            lines.push(format!(
                "{name}: compiled {}, folded {}, dropped {}, fallback {}",
                c.compiled, c.folded, c.dropped, c.fallback
            ));
        }
        for map in &self.maps {
            lines.push(format!(
                "map {}: map script {}, {} object scripts, {} spatial",
                map.map,
                map.map_script
                    .map_or_else(|| "none".to_owned(), |r| format!("row {r}")),
                map.objects,
                map.spatial
            ));
        }
        for error in &self.errors {
            lines.push(format!("build error: {error}"));
        }
        lines.push(format!("cache key: {}", self.cache_key));
        lines
    }

    /// The summary's words on what the source calls and nothing answers.
    fn unknown_total(&self) -> String {
        let total = |condition: bool| {
            let of = self.unknown.iter().filter(|u| u.condition == condition);
            let (names, calls) = of.fold((0, 0), |(n, c), u| (n + 1, c + u.calls));
            (names, calls)
        };
        let ((commands, calls), (conditions, uses)) = (total(false), total(true));
        format!(
            "{commands} commands in {calls} calls, {conditions} conditions in {uses} uses (all \
             under \"{}\")",
            UNKNOWN_TITLE.trim_start_matches("## ")
        )
    }

    /// The text of `sim-report.md`: no time, host or path.
    pub fn to_markdown(&self) -> String {
        let mut t = String::new();
        let _ = writeln!(t, "# Simulation layer report\n");
        let _ = writeln!(t, "## Summary\n");
        let _ = writeln!(t, "- Game: {} (`{}`)", self.game, self.game_id);
        let _ = writeln!(t, "- Layer: {}", self.layer);
        let _ = writeln!(
            t,
            "- Mode: {}",
            if self.report_only {
                "report only (built and lowered in memory; the layer is untouched)"
            } else {
                "written into the layer"
            }
        );
        let kinds: Vec<String> = self
            .programs
            .iter()
            .map(|(k, n)| format!("{n} {k}"))
            .collect();
        let _ = writeln!(
            t,
            "- Programs (`.int`): {}{}",
            self.program_count,
            if kinds.is_empty() {
                String::new()
            } else {
                format!(" ({})", kinds.join(", "))
            }
        );
        if let Some(s) = &self.summary {
            let _ = writeln!(
                t,
                "- Script rows {}, globals {}, messages {}, holodisks {}, quest rows {}, text \
                 changes {}",
                s.rows, s.globals, s.messages, s.holodisks, s.quest_rows, s.text_changes
            );
        }
        let _ = writeln!(
            t,
            "- Inputs: {} placed entries, {} markers, {} trigger volumes; walkable masks for {} \
             maps; {} exits",
            self.placed, self.markers, self.triggers, self.walk_maps, self.exits
        );
        let _ = writeln!(t, "- Build errors: {}", self.errors.len());
        let _ = writeln!(t, "- Unknown to the converter: {}", self.unknown_total());
        let _ = writeln!(t, "- Stage cache key: `{}`", self.cache_key);

        if !self.errors.is_empty() {
            let _ = writeln!(t, "\n## Build errors\n");
            for error in &self.errors {
                let _ = writeln!(t, "- {error}");
            }
        }
        if !self.warnings.is_empty() {
            let _ = writeln!(t, "\n## Warnings\n");
            for warning in &self.warnings {
                let _ = writeln!(t, "- {warning}");
            }
        }
        if !self.exit_places.is_empty() {
            let count = self.exit_places.len();
            let _ = writeln!(t, "\n## Goals moved off an exit ({count})\n");
            for one in &self.exit_places {
                let _ = writeln!(t, "- {one}");
            }
        }

        for limit in &self.headroom {
            let _ = writeln!(
                t,
                "\n## Nearest to a limit: {} (at most {})\n",
                limit.what, limit.most
            );
            for line in &limit.nearest {
                let _ = writeln!(t, "- {line}");
            }
        }

        let _ = writeln!(t, "\n## Sections (the lowering)\n");
        let _ = writeln!(
            t,
            "| section | compiled | folded | dropped | fallback |\n|---|---:|---:|---:|---:|"
        );
        for (name, c) in &self.lower_sections {
            let _ = writeln!(
                t,
                "| {name} | {} | {} | {} | {} |",
                c.compiled, c.folded, c.dropped, c.fallback
            );
        }
        for (name, c) in &self.lower_sections {
            if c.reasons.is_empty() {
                continue;
            }
            let _ = writeln!(t, "\n### {name}: reasons\n");
            let mut reasons: Vec<_> = c.reasons.iter().collect();
            reasons.sort_by(|a, b| b.1.count.cmp(&a.1.count).then(a.0.cmp(b.0)));
            let rest = reasons.split_off(reasons.len().min(12));
            for (reason, r) in reasons {
                let _ = writeln!(
                    t,
                    "- {} × {} (first: {})",
                    r.count,
                    if reason.is_empty() {
                        "(none given)"
                    } else {
                        reason
                    },
                    r.owners.join(", ")
                );
            }
            left_out(
                &mut t,
                rest.len(),
                rest.iter().map(|(_, r)| u64::from(r.count)).sum(),
            );
        }

        let _ = writeln!(
            t,
            "\n## Sections (the build, `transpile::diag::summarize`)\n"
        );
        let _ = writeln!(
            t,
            "| section | compiled | folded | dropped | fallback | notes |\n|---|---|---:|---:|---:|---:|"
        );
        for s in &self.build_sections {
            let Some(section) = s.section else { continue };
            let compiled: Vec<String> =
                s.compiled.iter().map(|(k, v)| format!("{k} {v}")).collect();
            let _ = writeln!(
                t,
                "| {} | {} | {} | {} | {} | {} |",
                section.name(),
                compiled.join(", "),
                s.folded,
                s.dropped,
                s.fallback,
                s.notes
            );
        }
        for s in &self.build_sections {
            let Some(section) = s.section else { continue };
            let top = s.top_reasons(8);
            if top.is_empty() {
                continue;
            }
            let _ = writeln!(t, "\n### {}: top reasons\n", section_title(section));
            for (reason, count) in top {
                let _ = writeln!(t, "- {count} × {reason}");
            }
            let (reasons, times) = s.left_out(8);
            left_out(&mut t, reasons, times);
        }

        let _ = writeln!(t, "\n{UNKNOWN_TITLE}\n");
        if self.unknown.is_empty() {
            let _ = writeln!(t, "None.");
        } else {
            let _ = writeln!(
                t,
                "What the source calls and nothing answers, all of it. The quests are those with \
                 objectives.\n\n| command or condition | calls | quests |\n|---|---:|---|"
            );
            for u in &self.unknown {
                let kind = if u.condition { "condition " } else { "" };
                let quests: Vec<&str> = u.quests.iter().map(String::as_str).collect();
                let _ = writeln!(
                    t,
                    "| {kind}{} | {} | {} |",
                    u.name,
                    u.calls,
                    quests.join(", ")
                );
            }
        }

        let _ = writeln!(t, "\n## Tables written\n");
        if self.tables.is_empty() {
            let _ = writeln!(t, "None.");
        } else {
            let _ = writeln!(t, "| file | bytes |\n|---|---:|");
            for (path, bytes) in &self.tables {
                let _ = writeln!(t, "| `{path}` | {bytes} |");
            }
        }
        let _ = writeln!(t, "\n| base copy | from |\n|---|---|");
        for (path, source) in &self.base_sources {
            let _ = writeln!(t, "| `{path}` | {} |", source.label());
        }

        let _ = writeln!(t, "\n## Attachments per map\n");
        if self.maps.is_empty() {
            let _ = writeln!(t, "None.");
        } else {
            let _ = writeln!(
                t,
                "| map | map script row | object scripts | spatial |\n|---|---:|---:|---:|"
            );
            for map in &self.maps {
                let _ = writeln!(
                    t,
                    "| {} | {} | {} | {} |",
                    map.map,
                    map.map_script
                        .map_or_else(|| "none".to_owned(), |r| r.to_string()),
                    map.objects,
                    map.spatial
                );
            }
        }
        if !self.manifest_rows.is_empty() {
            let _ = writeln!(t, "\nManifest rows:\n");
            for row in &self.manifest_rows {
                let _ = writeln!(t, "- `{row}`");
            }
        }

        if !self.readers.is_empty() {
            let _ = writeln!(
                t,
                "\n## Readers\n\nTerminals, message boxes with buttons and notes as the \
                 engine's readers (`[[readers]]`); an item or button under a condition shows \
                 while its visibility global, set from the condition as the reader opens, is 1.\n"
            );
            let _ = writeln!(t, "| readers | count |\n|---|---:|");
            for (what, count) in &self.readers {
                let _ = writeln!(t, "| {what} | {count} |");
            }
            if self.reader_notes.is_empty() {
                let _ = writeln!(t, "\nNothing the readers could not express.");
            } else {
                let _ = writeln!(t, "\nShortened or not expressed:\n");
                for line in &self.reader_notes {
                    let _ = writeln!(t, "- {line}");
                }
            }
        }

        if !self.leveled.is_empty() {
            let _ = writeln!(
                t,
                "\n## Leveled item lists\n\nEach list an item call names, resolved at level 1 \
                 (entries at or below level 1, else the lowest level; the first in list order; \
                 every entry of a \"use all\" list; nested lists followed; chance-none 100 \
                 gives nothing):\n"
            );
            for line in &self.leveled {
                let _ = writeln!(t, "- {line}");
            }
        }

        if !self.conversations.is_empty() {
            let _ = writeln!(
                t,
                "\n## Conversations\n\nDialogue packages and `StartConversation` \
                 (`transpile::conversation`):\n"
            );
            for line in &self.conversations {
                let _ = writeln!(t, "- {line}");
            }
        }

        if !self.barks.is_empty() {
            let _ = writeln!(
                t,
                "\n## Ambient lines\n\nThe source engine's own topics as floating text \
                 (`transpile::barks`):\n"
            );
            for line in &self.barks {
                let _ = writeln!(t, "- {line}");
            }
        }

        let _ = writeln!(t, "\n## Engine gaps hit\n");
        if self.gaps.is_empty() {
            let _ = writeln!(t, "None.");
        } else {
            let _ = writeln!(t, "| gap | count | for example |\n|---|---:|---|");
            for (letter, count, what) in &self.gaps {
                let what: String = what.chars().take(140).collect();
                let _ = writeln!(t, "| {letter} | {count} | {} |", what.replace('|', "/"));
            }
        }

        let _ = writeln!(t, "\n## Cache key\n");
        let _ = writeln!(t, "`{}`, from:\n", self.cache_key);
        let _ = writeln!(t, "| input | value |\n|---|---|");
        for (name, value) in &self.key_parts {
            let _ = writeln!(t, "| {name} | `{value}` |");
        }
        if let Some(h) = &self.source_hash {
            let _ = writeln!(t, "\nThe MIR rows the build read hash to `{h}`.");
        }
        t
    }
}

/// The heading of the commands and conditions no table knows.
const UNKNOWN_TITLE: &str = "## Commands and conditions the converter does not know";

/// One line after a list cut short: what it leaves out.
fn left_out(t: &mut String, reasons: usize, times: u64) {
    if reasons > 0 {
        let _ = writeln!(t, "- ({reasons} more reasons, {times} times, left out)");
    }
}

fn section_title(section: Section) -> &'static str {
    match section {
        Section::Dialogue => "Dialogue",
        Section::Scripts => "Scripts",
        Section::Quests => "Quests",
        Section::WorldState => "World state",
        Section::Terminals => "Terminals, notes and locks",
        Section::Packages => "Packages",
        Section::Build => "Build",
    }
}

/// Writes `<out>/sim-report.md`.
pub fn write_report(out: &Path, report: &SimReport) -> Result<(), SimError> {
    std::fs::write(out.join(REPORT_FILE), report.to_markdown()).map_err(|e| fail(REPORT_FILE, e))
}

// ---- The stage ------------------------------------------------------------------

/// What [`sim`] did.
#[derive(Debug, Clone)]
pub struct SimOutcome {
    /// The stored key matched: nothing ran, nothing changed.
    pub cached: bool,
    /// The cache key.
    pub cache_key: String,
    /// The report (`None` on a cache hit).
    pub report: Option<SimReport>,
}

/// The stage: load, check the cache, build, lower, write the layer, the
/// state and the report.
///
/// # Errors
///
/// Bad inputs, a missing `--f2` when the stage writes, or a write that
/// fails. A failed build is a build error of the report, not an error.
pub fn sim(out: &Path, options: &SimOptions) -> Result<SimOutcome, SimError> {
    let inputs = {
        let _t = crate::timings::span("load the run (MIR, layer, index, facts)");
        SimInputs::load(out, options)?
    };
    let key = inputs.cache_key();
    if !options.report_only && !options.force {
        let stored = std::fs::read_to_string(out.join(KEY_FILE)).ok();
        if inputs.has_output
            && stored.as_deref().map(str::trim) == Some(key.as_str())
            && out.join(REPORT_FILE).is_file()
        {
            return Ok(SimOutcome {
                cached: true,
                cache_key: key,
                report: None,
            });
        }
    }
    if !options.report_only && options.f2.is_none() {
        return Err(fail(
            "--f2",
            "the stage writes the layer's base copies (vault13.gam, quests.txt, ...) from the \
             Fallout 2 install: give --f2 <dir>, or --report-only to build in memory",
        ));
    }
    let built = build(&inputs);
    let mut maps = Vec::new();
    if !options.report_only
        && let Some(lowered) = &built.lowered
    {
        let (attached, state) = write_layer(&inputs, lowered)?;
        maps = attached;
        if !inputs.has_output {
            inputs.pristine.write(out)?;
        }
        let dir = out.join(STATE_DIR);
        std::fs::create_dir_all(&dir).map_err(|e| fail(STATE_DIR, e))?;
        let text = serde_json::to_string_pretty(&state).unwrap_or_default() + "\n";
        std::fs::write(state_path(out), text).map_err(|e| fail(STATE_DIR, e))?;
        write_slides_manifest(out, built.module.as_ref())?;
    }
    let report = SimReport::new(&inputs, &built, maps, options.report_only);
    write_report(out, &report)?;
    if !options.report_only {
        // A build error writes no key: the next run tries again.
        if report.errors.is_empty() {
            std::fs::write(out.join(KEY_FILE), format!("{key}\n"))
                .map_err(|e| fail(KEY_FILE, e))?;
        } else {
            let _ = std::fs::remove_file(out.join(KEY_FILE));
        }
    }
    Ok(SimOutcome {
        cached: false,
        cache_key: key,
        report: Some(report),
    })
}

/// The command: run, print.
pub fn cli(out: &Path, options: &SimOptions) -> Result<(), String> {
    let started = std::time::Instant::now();
    let outcome = sim(out, options).map_err(|e| e.to_string())?;
    match &outcome.report {
        None => println!("sim: cache hit, nothing to do ({})", outcome.cache_key),
        Some(report) => {
            for warning in &report.warnings {
                eprintln!("warning: {warning}");
            }
            for line in report.console_lines() {
                println!("{line}");
            }
            println!("report: {}", out.join(REPORT_FILE).display());
            // The report is written; a build error is still a failed run.
            if let Some(failure) = report.failure() {
                for error in &report.errors {
                    eprintln!("build error: {error}");
                }
                println!("time: {:.2} s", started.elapsed().as_secs_f64());
                return Err(failure);
            }
        }
    }
    println!("time: {:.2} s", started.elapsed().as_secs_f64());
    Ok(())
}

/// The layer's skills each source skill stands for, by the source skill's
/// actor value (the rebalance table's `[skills]`; 41 is Guns in New Vegas
/// and Small Guns in Fallout 3, which has no Guns row).
fn book_skills(game: GameVariant) -> BTreeMap<u8, Vec<u8>> {
    use emit::rebalance::SourceSkill as S;
    let table = crate::rebalance::LoadedRebalance::built_in(game).table;
    let rows: [(u8, &[S]); 14] = [
        (32, &[S::Barter]),
        (33, &[S::BigGuns]),
        (34, &[S::EnergyWeapons]),
        (35, &[S::Explosives]),
        (36, &[S::Lockpick]),
        (37, &[S::Medicine]),
        (38, &[S::MeleeWeapons]),
        (39, &[S::Repair]),
        (40, &[S::Science]),
        (41, &[S::Guns, S::SmallGuns]),
        (42, &[S::Sneak]),
        (43, &[S::Speech]),
        (44, &[S::Survival]),
        (45, &[S::Unarmed]),
    ];
    rows.iter()
        .filter_map(|(av, names)| {
            let skills = names.iter().find_map(|n| table.skills.get(n))?;
            Some((*av, skills.iter().map(|&s| s as u8).collect()))
        })
        .collect()
}

/// The explosions of things that break (contracts 14.193): how many hexes
/// they reach, as a laid mine's does, and what they do to people, by the
/// rebalance table's rule for a weapon's explosion.
fn blast_figures(source: &mut transpile::source::SimSource, game: GameVariant) {
    let damage = crate::rebalance::LoadedRebalance::built_in(game)
        .table
        .damage;
    let frame = crate::treads::frame();
    for blast in source.blasts.values_mut() {
        let hexes = frame.as_ref().and_then(|frame| {
            let circle = placements::TriggerBounds {
                shape: "sphere",
                half: [blast.units as f32; 3],
            };
            placements::project_trigger(frame, [0.0, 0.0], 0.0, 1.0, circle)
        });
        blast.radius = hexes.unwrap_or(0);
        let people = |scale: f32| {
            let [least, most] = damage.spread.map(|spread| {
                let points = blast.damage as f32 * scale * spread;
                (points.round() as i32).max(damage.min).max(0)
            });
            [least, most.max(least)]
        };
        blast.people = people(damage.blast_scale);
        blast.others = Some(people(damage.quest_blast_scale)).filter(|o| *o != blast.people);
    }
}

/// How the converted hit points stand to the source's (contracts 14.73):
/// people by the rebalance table's `hp_scale`, the player by the source's
/// own rule (the player record's base health, plus endurance times
/// `fAVDHealthEnduranceMult`, plus level times `fAVDHealthLevelMult`).
fn health_scale(game: GameVariant) -> transpile::lowered::HealthScale {
    let table = crate::rebalance::LoadedRebalance::built_in(game).table;
    let level = match game {
        GameVariant::Fallout3 => 10,
        _ => 5,
    };
    transpile::lowered::HealthScale {
        people: table.critter.hp_scale,
        player: [100, 20, level],
        rads: table.aid.radiation_scale,
        aid_minutes: table.aid.minutes_per_second,
        aid_health: table.aid.health_scale,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_town_map_stays_open_where_no_door_leads_to_the_rest_of_the_place() {
        let at = HexAt {
            elevation: 0,
            hex: 1,
        };
        let door = |to: &str| (IrKey("a.esm:000001".to_owned()), at, to.to_owned());
        let towns = [
            // A camp in two pieces, and a street whose yard lies behind a shop.
            BTreeSet::from(["camp".to_owned(), "hill".to_owned()]),
            BTreeSet::from(["street".to_owned(), "yard".to_owned()]),
            BTreeSet::from(["shack".to_owned()]),
        ];
        let exits = BTreeMap::from([
            ("camp".to_owned(), vec![door("tent")]),
            ("tent".to_owned(), vec![door("camp")]),
            ("street".to_owned(), vec![door("shop")]),
            ("shop".to_owned(), vec![door("street"), door("yard")]),
        ]);
        let needs = |map| needs_the_town_map(map, &towns, &exits);
        assert!(needs("camp") && needs("hill"));
        assert!(!needs("street"));
        // From the yard no door leads back.
        assert!(needs("yard"));
        // One place alone, and a map of no town.
        assert!(!needs("shack") && !needs("cave"));
    }
}
