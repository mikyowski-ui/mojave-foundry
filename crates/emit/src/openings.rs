//! What doors and containers sound like (contracts 14.218).
//!
//! The engine plays a door's or a container's sounds by one letter of its
//! prototype (SPEC-010 3.8). A **kind** is what doors of the source share:
//! the sound they open with, by its file ([`kind`]). A record without one
//! has the kind of its mesh, by the start of the file's name: the kinds are
//! those the meshes' own opening animations play.
//!
//! Each row gives a kind the letter of Fallout 2's own doors (or
//! containers) that are most like it, and its own letter. Where the two
//! differ, the layer holds the first letter's files under the second, so
//! that a second set of sounds can tell the kinds apart. Rows stand by how
//! many are placed in the two games.

/// The kind an opening sound's file stands for: its folder where that holds
/// nothing else (`metalbox/open`), else its name, without the source's
/// `drs_` and what follows `_open` or `_close`.
pub fn kind(file: &str) -> String {
    let file = file.to_ascii_lowercase();
    let mut parts: Vec<&str> = file.split('/').filter(|part| !part.is_empty()).collect();
    if parts.len() > 1 && matches!(parts.last(), Some(&("open" | "close" | "up" | "down"))) {
        parts.pop();
    }
    let name = parts.last().copied().unwrap_or_default();
    let name = name.strip_suffix(".wav").unwrap_or(name);
    let name = name.strip_prefix("drs_").unwrap_or(name);
    let name = name.strip_prefix("sfx_").unwrap_or(name);
    let end = ["_open", "_close", "open", "close"]
        .iter()
        .find_map(|word| name.find(word).filter(|at| *at > 0));
    name[..end.unwrap_or(name.len())].to_owned()
}

/// The kind, the letter in Fallout 2's set (`-`: Fallout 2 has none and is
/// silent, as its own bags are), and the letter of its own.
pub(crate) type Kind = (&'static str, char, char);

pub(crate) const DOORS: &[Kind] = &[
    ("bathroomstall", 'L', 'L'),
    ("metalofficedouble_01", 'Q', 'Q'),
    ("woodofficedouble_01", 'E', 'E'),
    ("metalutilitysmall", 'K', 'K'),
    ("vaultverticalrusty_01", 'A', 'A'),
    ("metallight_01", 'Q', 'U'),
    ("vaultvertical_01", 'A', 'V'),
    ("metalofficesingle_01", 'Q', 'W'),
    ("woodofficesinglebroken_01", 'D', 'D'),
    ("woodlight_01", 'C', 'C'),
    ("metalindustrialsingle", 'Q', 'X'),
    ("woodofficesingle_01", 'E', 'Y'),
    ("woodlight_02", 'C', 'Z'),
    ("woodsinglelightold_01", 'D', '0'),
    ("gatechainlink_02", 'L', '1'),
    ("vault_blast_01", 'B', 'B'),
    ("metalsheet_01", 'D', '2'),
    ("cave", 'S', 'S'),
    ("elevatorhotel", 'K', '3'),
    ("enclave_small", 'J', 'J'),
    ("sewerladderexit", 'I', 'I'),
    ("rivetcity_small_01", 'Q', '4'),
    ("gateaccordion", 'F', 'F'),
    ("manholesewer", 'I', '5'),
    ("metalgarage_01", 'T', 'T'),
    ("woodsingleheavyold", 'D', '6'),
    ("metalsheet_02", 'D', '7'),
    ("fencepicket", 'L', '8'),
    ("gatechainlink_01", 'L', '9'),
    ("metalutilitylarge", 'K', '!'),
    ("woodsinglelight_01", 'C', '#'),
    ("rivetcity_small_anim_01", 'Q', '$'),
    ("metallight_02", 'Q', '%'),
    ("sewergrate", 'I', '&'),
    ("enclave_large", 'J', '\''),
    ("jailcell", 'Q', '('),
    ("metalheavysingle_01", 'H', 'H'),
    ("vaultcaveentrance", 'S', ')'),
    ("shoppingcartcage", 'Q', '+'),
    ("pipegate", 'Q', ','),
    ("sewerladdersolidexit", 'I', '-'),
    ("vaultgear", 'O', 'O'),
    ("deathclawcage", 'Q', '.'),
    ("antmound", 'N', 'N'),
    ("pittentrance", 'T', ';'),
    ("clothtent", 'P', 'P'),
    ("megatonmaingateload", 'T', '='),
    ("podprotectron", 'J', '@'),
    ("vegasdoor", 'G', 'G'),
    ("gateoasis_02", 'L', '['),
    ("rotundasecret_load", 'M', 'M'),
    ("mechanist_initial", 'K', ']'),
    ("paradisefalls", 'T', '^'),
    ("vaultcg04secret", 'M', '_'),
    ("projpuritybulkhead", 'B', '`'),
    ("underworldentrance", 'G', '{'),
    ("enclave_ravenrock", 'O', '}'),
    ("geckcontainer", 'J', '~'),
    ("lamplightback", 'T', 'T'),
    ("lamplightfront", 'T', 'T'),
    ("lucky38", 'G', 'G'),
    ("mechanist", 'K', 'K'),
    ("playpen", 'A', 'A'),
    ("slide_gate", 'Q', 'Q'),
    ("burialmound", 'N', 'N'),
    ("gate_tenpenny", 'T', 'T'),
    ("gateoasis_01", 'L', 'L'),
    ("monorail", 'K', 'K'),
    ("rivetcity_large", 'R', 'R'),
];

/// The start of a mesh's file name, and its kind; the longest start wins.
pub(crate) const DOOR_MESHES: &[(&str, &str)] = &[
    ("cavedoor", "cave"),
    ("dlcpittentrancegate", "pittentrance"),
    ("dundoor", "woodsingleheavyold"),
    ("offdoorhotel", "metalofficesingle_01"),
    ("offdoorsml", "woodofficesingle_01"),
    ("suburbanranchdoor", "woodlight_02"),
    ("vault22geardoor", "vaultgear"),
    ("vdoorsliding", "vaultvertical_01"),
    ("vgeardoor", "vaultgear"),
    ("vplaypendoor", "playpen"),
];

pub(crate) const CONTAINERS: &[Kind] = &[
    ("metalbox", 'D', 'D'),
    ("cabinetfile", 'B', 'B'),
    ("deskdrawer", 'C', 'C'),
    ("ammobox", 'D', 'F'),
    ("footlocker", 'D', 'G'),
    ("locker02", 'B', 'H'),
    ("trashcan", 'B', 'I'),
    ("guncase", 'B', 'J'),
    ("mailbox", 'D', 'K'),
    ("locker01", 'B', 'L'),
    ("firstaidkit", 'D', 'M'),
    ("gorebag", 'E', 'E'),
    ("refrigerator", 'A', 'A'),
    ("dresser", 'C', 'N'),
    ("nukacolamachine", 'A', 'O'),
    ("safe", 'C', 'P'),
    ("dumpster", 'B', 'Q'),
    ("woodsinglelight_01", 'C', 'R'),
    ("clothing", '-', 'S'),
    ("deskschool", 'C', 'T'),
    ("cashregister", 'C', 'U'),
    ("ovenrange", 'A', 'V'),
    ("footlockerenclave", 'D', 'W'),
    ("maildropbox", 'B', 'X'),
    ("lockerenclave", 'B', 'Y'),
    ("footlockermetal", 'D', 'Z'),
    ("burialmound", 'E', '0'),
    ("metalsheet_02", 'D', '1'),
    ("rockdrawer", 'C', '2'),
    ("woodlight_01", 'C', '3'),
    ("antmound", 'E', '4'),
    ("cardboardbox", 'C', '5'),
    ("bodygeneric", 'E', '6'),
];

/// The start of a mesh's file name, and its kind; the longest start wins.
pub(crate) const CONTAINER_MESHES: &[(&str, &str)] = &[
    ("ammobox", "ammobox"),
    ("anteggclutch", "gorebag"),
    ("antrefusepile", "gorebag"),
    ("cabinet", "cabinetfile"),
    ("desk", "deskdrawer"),
    ("dlc03woodencrate", "woodsinglelight_01"),
    ("dlcanchmilitartycrate", "footlocker"),
    ("dufflebag", "clothing"),
    ("dumpster", "dumpster"),
    ("enclavecrate", "footlockerenclave"),
    ("exteriorhiddenchest", "footlocker"),
    ("filingcabinet", "cabinetfile"),
    ("firehosereel", "ammobox"),
    ("firstaidkit", "firstaidkit"),
    ("footlocker", "footlocker"),
    ("fridge", "refrigerator"),
    ("genericsafe", "safe"),
    ("guncabinet", "guncase"),
    ("locker", "locker01"),
    ("lockercabinet", "locker02"),
    ("lockerenclave", "lockerenclave"),
    ("lockervault", "locker02"),
    ("maildropbox", "maildropbox"),
    ("metalbox", "metalbox"),
    ("mirelurkegg", "gorebag"),
    ("nukafridge", "refrigerator"),
    ("nv_gscrate", "woodsinglelight_01"),
    ("nv_mojave-express_dropbox", "maildropbox"),
    ("nvnelliscrate", "woodsinglelight_01"),
    ("range", "locker01"),
    ("refrigerator", "refrigerator"),
    ("schooldesk", "deskschool"),
    ("sscrate", "woodsinglelight_01"),
    ("steamertrunk", "footlocker"),
    ("toolbox", "mailbox"),
    ("vdresser", "dresser"),
    ("vendortrunk", "footlockermetal"),
];
