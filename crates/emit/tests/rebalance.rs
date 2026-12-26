//! Rebalance tables: synthetic source records (a 10 mm pistol, a hunting
//! rifle, a minigun, a laser pistol, leather armour, a stimpak, .32
//! rounds, a raider) become specs that the constructors accept and that
//! round-trip through `vault-formats`. The numbers are invented for the
//! tests, not taken from any game.

use emit::animation::{AttackMode, WeaponCode};
use emit::critter::CreatureStats;
use emit::fighter::fighter_prototype;
use emit::items::{DamageType, DrugStat, Skill, ammo, armor, armor_perk, drug, drug_stat, weapon};
use emit::proto::{self, Material, ObjectFlags, ProtoCommon, stat};
use emit::rebalance::{
    AidStat, Rebalance, SourceActor, SourceAid, SourceAmmo, SourceArmor, SourceDamage,
    SourceEffect, SourceGame, SourceSkill, SourceWeapon, WeaponClass, aid_spec, ammo_spec,
    armor_spec, creature_spec, fighter_spec, normalize_key, weapon_spec,
};
use vault_formats::pro::{Category, PrototypeData};
use vault_formats::{Fid, GameProfile, Prototype};

fn item(index: u32) -> ProtoCommon {
    ProtoCommon {
        pid: proto::pid(Category::Item, index).unwrap(),
        fid: Fid::new(0, index as u16, 0, 0, 0),
        message_base: 100 * index as i32,
        flags: ObjectFlags::DECAL,
        material: Material::Metal,
    }
}

fn round_trips(prototype: &Prototype) {
    let bytes = prototype.write();
    assert_eq!(
        &Prototype::parse_for(&bytes, GameProfile::Fallout2).unwrap(),
        prototype
    );
}

fn ten_mm() -> SourceWeapon {
    SourceWeapon {
        name: "Synthetic 10mm pistol".into(),
        class: Some(WeaponClass::Pistol),
        damage: 10.0,
        blast: 0.0,
        explodes: false,
        clip: 12,
        value: 200,
        weight: 3.0,
        ap: 18.0,
        range: 1200.0,
        caliber: Some("10mm".into()),
        ..SourceWeapon::default()
    }
}

fn hunting_rifle() -> SourceWeapon {
    SourceWeapon {
        name: "Synthetic hunting rifle".into(),
        class: Some(WeaponClass::Rifle),
        damage: 30.0,
        blast: 0.0,
        explodes: false,
        clip: 5,
        value: 300,
        weight: 9.0,
        ap: 24.0,
        range: 3000.0,
        min_spread: 0.2,
        caliber: Some(".32 caliber".into()),
        ..SourceWeapon::default()
    }
}

fn minigun() -> SourceWeapon {
    SourceWeapon {
        name: "Synthetic minigun".into(),
        class: Some(WeaponClass::Minigun),
        damage: 4.0,
        blast: 0.0,
        explodes: false,
        clip: 240,
        value: 1000,
        weight: 20.0,
        ap: 30.0,
        fire_rate: 25.0,
        automatic: true,
        caliber: Some("5mm".into()),
        strength: 8,
        ..SourceWeapon::default()
    }
}

fn laser_pistol() -> SourceWeapon {
    SourceWeapon {
        name: "Synthetic laser pistol".into(),
        class: Some(WeaponClass::EnergyPistol),
        damage: 14.0,
        blast: 0.0,
        explodes: false,
        damage_kind: SourceDamage::Laser,
        clip: 30,
        value: 250,
        weight: 2.0,
        ap: 16.0,
        caliber: Some("Energy Cell".into()),
        ..SourceWeapon::default()
    }
}

#[test]
fn weapons_become_valid_fallout_2_weapons() {
    for game in [SourceGame::Fallout3, SourceGame::NewVegas] {
        let rebalance = Rebalance::for_game(game);
        for (index, source) in [ten_mm(), hunting_rifle(), minigun(), laser_pistol()]
            .iter()
            .enumerate()
        {
            let spec = weapon_spec(source, &rebalance);
            let prototype = weapon(item(index as u32 + 1), &spec)
                .unwrap_or_else(|error| panic!("{}: {error}", source.name));
            round_trips(&prototype);
            assert!(spec.damage[0] >= 1 && spec.damage[0] <= spec.damage[1]);
            // An average person has 7 action points: nobody holds a weapon
            // that is beyond them.
            assert!(spec.ap_cost[0] >= 1 && spec.ap_cost[0] <= 6);
        }
    }
    let fo3 = Rebalance::fallout3_default();
    let pistol = weapon_spec(&ten_mm(), &fo3);
    assert_eq!(pistol.code, WeaponCode::Pistol);
    assert_eq!(pistol.modes, [AttackMode::Single, AttackMode::None]);
    assert_eq!(pistol.damage, [4, 8]); // 10 x 0.6
    assert_eq!(pistol.ap_cost[0], 3); // 18 / 6
    assert_eq!(pistol.ranges[0], 19); // 1200 / 64, rounded
    assert_eq!((pistol.capacity, pistol.caliber), (12, 101));
    assert_eq!(pistol.skill(0), Some(Skill::SmallGuns));
    assert_eq!((pistol.stats.cost, pistol.stats.weight), (200, 3));

    let rifle = weapon_spec(&hunting_rifle(), &fo3);
    assert_eq!(rifle.code, WeaponCode::Shotgun);
    assert!(rifle.two_handed);
    assert_eq!(rifle.caliber, 103);
    assert_eq!(rifle.perk, None);
    let mut accurate = fo3.clone();
    accurate.accurate_spread_below = Some(0.5);
    assert_eq!(
        weapon_spec(&hunting_rifle(), &accurate).perk,
        Some(emit::items::weapon_perk::ACCURATE)
    );

    let mini = weapon_spec(&minigun(), &fo3);
    assert_eq!(mini.modes[0], AttackMode::Burst);
    assert_eq!(mini.burst, 10); // 25 rounds a second, at most 10
    assert!(mini.big_gun);
    assert_eq!(mini.skill(0), Some(Skill::BigGuns));
    assert_eq!(mini.min_strength, 8);
    assert_eq!(mini.ap_cost[0], 6); // 30 / 6 + 1, at most 6

    let laser = weapon_spec(&laser_pistol(), &fo3);
    assert_eq!(laser.damage_type, DamageType::Laser);
    assert_eq!(laser.skill(0), Some(Skill::EnergyWeapons));
    assert_eq!(laser.caliber, 108);
    // An energy class with untyped damage still uses Energy Weapons.
    let untyped = SourceWeapon {
        damage_kind: SourceDamage::Ballistic,
        ..laser_pistol()
    };
    assert_eq!(
        weapon_spec(&untyped, &fo3).skill(0),
        Some(Skill::EnergyWeapons)
    );
    // Both games scale a weapon's own damage alike; an automatic rifle gains
    // burst.
    let nv = Rebalance::new_vegas_default();
    assert_eq!(weapon_spec(&ten_mm(), &nv).damage, pistol.damage);
    let automatic = SourceWeapon {
        automatic: true,
        ..ten_mm()
    };
    let spec = weapon_spec(&automatic, &fo3);
    assert_eq!(spec.modes, [AttackMode::Single, AttackMode::Burst]);
    assert!(spec.burst >= 2 && spec.burst <= spec.capacity);
    // Unknown calibre and class fall back to the documented defaults.
    let unknown = SourceWeapon {
        class: None,
        caliber: Some("nothing known".into()),
        ..ten_mm()
    };
    let spec = weapon_spec(&unknown, &fo3);
    assert_eq!((spec.code, spec.caliber), (WeaponCode::Pistol, 199));
}

#[test]
fn a_weapon_that_is_not_automatic_has_no_burst() {
    for game in [SourceGame::Fallout3, SourceGame::NewVegas] {
        let rebalance = Rebalance::for_game(game);
        let semi = |class| SourceWeapon {
            class: Some(class),
            fire_rate: 1.0,
            automatic: false,
            ..minigun()
        };
        // A class with a single shot keeps only that.
        for class in [WeaponClass::Smg, WeaponClass::AssaultRifle] {
            let spec = weapon_spec(&semi(class), &rebalance);
            assert_eq!(spec.modes, [AttackMode::Single, AttackMode::None]);
            assert_eq!(spec.burst, 0);
        }
        // A heavy one has no other attack art: its burst is one round and
        // costs what a single shot costs.
        for class in [WeaponClass::Minigun, WeaponClass::EnergyHeavy] {
            let spec = weapon_spec(&semi(class), &rebalance);
            assert_eq!(spec.modes, [AttackMode::Burst, AttackMode::None]);
            assert_eq!((spec.burst, spec.capacity), (1, 240));
            let single = weapon_spec(&semi(WeaponClass::Rifle), &rebalance);
            assert_eq!(spec.ap_cost[0], single.ap_cost[0]);
            weapon(item(1), &spec).expect("a burst of one round is valid");
        }
        // One round in the magazine stays one.
        let one = SourceWeapon {
            clip: 1,
            ..semi(WeaponClass::Minigun)
        };
        assert_eq!(weapon_spec(&one, &rebalance).capacity, 1);
    }
}

#[test]
fn every_class_yields_a_weapon_the_constructor_accepts() {
    for game in [SourceGame::Fallout3, SourceGame::NewVegas] {
        let rebalance = Rebalance::for_game(game);
        for class in WeaponClass::ALL {
            for source in [
                SourceWeapon {
                    class: Some(class),
                    ..SourceWeapon::default()
                },
                SourceWeapon {
                    class: Some(class),
                    damage: 500.0,
                    blast: 0.0,
                    explodes: false,
                    clip: 1,
                    ap: 400.0,
                    fire_rate: 100.0,
                    automatic: true,
                    range: 1.0e9,
                    weight: -3.0,
                    value: -5,
                    strength: 40,
                    ..SourceWeapon::default()
                },
            ] {
                let spec = weapon_spec(&source, &rebalance);
                weapon(item(1), &spec).unwrap_or_else(|error| panic!("{class:?}: {error}"));
            }
        }
    }
}

#[test]
fn armour_follows_resistance_or_threshold() {
    let leather = SourceArmor {
        name: "Synthetic leather armour".into(),
        dr: 12.0,
        dt: 10.0,
        value: 160,
        weight: 15.0,
        power_armor: false,
    };
    let fo3 = armor_spec(
        &SourceArmor {
            dt: 0.0,
            ..leather.clone()
        },
        &Rebalance::fallout3_default(),
    );
    // The source's rating counts once as resistance and half as armour
    // class (contracts 14.191).
    assert_eq!(fo3.armor_class, 6);
    assert_eq!(fo3.resistances[0], 12);
    assert_eq!(fo3.thresholds, [0; 7]);
    assert_eq!(fo3.resistances[DamageType::Emp.index()], 100);
    assert_eq!(fo3.thresholds[DamageType::Emp.index()], 0);
    let nv = armor_spec(
        &SourceArmor {
            dr: 0.0,
            ..leather.clone()
        },
        &Rebalance::new_vegas_default(),
    );
    assert_eq!(nv.thresholds[0], 3); // 0.3 x 10
    assert_eq!(nv.resistances[0], 25); // 2.5 x 10
    assert_eq!(nv.armor_class, 12);
    for spec in [&fo3, &nv] {
        round_trips(&armor(item(1), spec).unwrap());
        assert!(spec.resistances.iter().all(|r| (0..=100).contains(r)));
    }
    let power = armor_spec(
        &SourceArmor {
            power_armor: true,
            dr: 300.0,
            ..leather
        },
        &Rebalance::fallout3_default(),
    );
    assert_eq!(power.perk, Some(armor_perk::POWERED_ARMOR));
    assert_eq!(power.resistances[0], 90);
}

#[test]
fn ammunition_and_aid() {
    let rounds = SourceAmmo {
        name: "Synthetic .32 rounds".into(),
        caliber: ".32".into(),
        value: 1.5,
        weight: 0.0,
        damage_mult: 1.5,
        ..SourceAmmo::default()
    };
    let spec = ammo_spec(&rounds, &Rebalance::fallout3_default());
    assert_eq!((spec.caliber, spec.quantity), (103, 20));
    assert_eq!((spec.multiplier, spec.divisor), (3, 2));
    assert_eq!(spec.stats.cost, 30);
    round_trips(&ammo(item(1), &spec).unwrap());
    // The rifle and the rounds share a calibre number, so reload accepts it.
    assert_eq!(
        weapon_spec(&hunting_rifle(), &Rebalance::fallout3_default()).caliber,
        spec.caliber
    );
    assert_eq!(normalize_key(" .32 Caliber "), "32caliber");

    let stimpak = SourceAid {
        name: "Synthetic stimpak".into(),
        value: 50,
        weight: 0.0,
        health: 40,
        ..SourceAid::default()
    };
    let spec = aid_spec(&stimpak, &Rebalance::fallout3_default());
    assert_eq!(spec.slots[0], DrugStat::Stat(drug_stat::CURRENT_HP));
    assert_eq!(spec.immediate[0], 20);
    assert_eq!((spec.first_delay, spec.addiction_chance), (0, 0));
    round_trips(&drug(item(1), &spec).unwrap());

    let chem = SourceAid {
        name: "Synthetic strength chem".into(),
        radiation: 10,
        effects: vec![
            SourceEffect {
                stat: AidStat::Special(0),
                amount: 2,
                seconds: 240.0,
            },
            SourceEffect {
                stat: AidStat::DamageResistance,
                amount: 25,
                seconds: 60.0,
            },
            SourceEffect {
                stat: AidStat::ActionPoints,
                amount: 1,
                seconds: 0.0,
            },
        ],
        addiction_chance: 0.25,
        ..SourceAid::default()
    };
    let spec = aid_spec(&chem, &Rebalance::fallout3_default());
    assert_eq!(
        spec.slots,
        [
            DrugStat::Stat(drug_stat::RADIATION),
            DrugStat::Stat(0),
            DrugStat::Stat(24)
        ]
    );
    assert_eq!(spec.immediate, [-5, 2, 25]);
    assert_eq!((spec.first_delay, spec.first), (120, [0, -2, -25]));
    assert_eq!(spec.addiction_chance, 25);
    assert_eq!(spec.withdrawal_perk, Some(53));
    round_trips(&drug(item(1), &spec).unwrap());
}

#[test]
fn a_creature_keeps_its_own_figures_by_the_table() {
    let mutant = CreatureStats {
        creature_type: 4,
        folder: "smspinebreaker".into(),
        health: 100,
        level: 5,
        damage: 20,
        attributes: [8, 5, 7, 2, 2, 6, 0],
        combat_skill: 60,
    };
    for (game, health, blow) in [
        (SourceGame::Fallout3, 55, 12),
        (SourceGame::NewVegas, 45, 12),
    ] {
        let table = Rebalance::for_game(game);
        let spec = creature_spec(&mutant, true, None, &table, 3, 7);
        assert_eq!(spec.critter.special, [8, 5, 7, 2, 2, 6, 1]);
        assert_eq!(spec.critter.hit_points, health);
        assert_eq!(spec.melee_damage, Some(blow));
        // Its one combat skill where it is above the untrained base.
        assert_eq!(spec.effective_skill(Skill::SmallGuns), 60);
        assert_eq!(spec.effective_skill(Skill::BigGuns), 60);
        assert_eq!(spec.effective_skill(Skill::Unarmed), 65 + 7);
        assert_eq!(spec.critter.kill_category(), 3);
        // As a person of its level: 25 + 5 x 10.
        assert_eq!(spec.critter.experience, 75);
        assert_eq!((spec.critter.ai_packet, spec.critter.team), (3, 7));
        assert!(spec.critter.female);
        assert_ne!(spec.flags.0, 0);
    }
}

#[test]
fn a_raider_becomes_a_fighter_with_its_armour_in_its_prototype() {
    let raider = SourceActor {
        name: "Synthetic raider".into(),
        level: 4,
        health: 60,
        special: [6, 5, 5, 3, 4, 6, 4],
        skills: vec![
            (SourceSkill::SmallGuns, 45),
            (SourceSkill::MeleeWeapons, 50),
            (SourceSkill::Guns, 80),
        ],
        action_points: 70,
        female: false,
    };
    let leather = armor_spec(
        &SourceArmor {
            dr: 12.0,
            ..SourceArmor::default()
        },
        &Rebalance::fallout3_default(),
    );
    for game in [SourceGame::Fallout3, SourceGame::NewVegas] {
        let rebalance = Rebalance::for_game(game);
        let spec = fighter_spec(&raider, Some(&leather), &rebalance, 3, 7);
        let common = ProtoCommon {
            pid: 0x0100_0001,
            fid: Fid::new(1, 1, 0, 0, 0),
            message_base: 100,
            flags: ObjectFlags::SOLID,
            material: Material::Stone,
        };
        let prototype = fighter_prototype(common, &spec).unwrap();
        round_trips(&prototype);
        let PrototypeData::Critter(critter) = &prototype.data else {
            panic!("a critter")
        };
        let effective = |index: usize| critter.base_stats[index] + critter.bonus_stats[index];
        assert_eq!(effective(stat::MAX_HIT_POINTS), spec.critter.hit_points);
        assert_eq!(effective(stat::MAX_ACTION_POINTS), 7);
        assert_eq!(effective(stat::ARMOR_CLASS), 6 + leather.armor_class);
        assert_eq!(critter.base_stats[24], leather.resistances[0]);
        assert_eq!((critter.ai, critter.team), (3, 7));
        assert_eq!(critter.experience, 25 + 4 * 10);
        // The base stats are what the engine's recomputation gives.
        assert_eq!(critter.base_stats[stat::MAX_HIT_POINTS], 15 + 6 + 2 * 5);
        match game {
            SourceGame::Fallout3 => {
                assert_eq!(spec.critter.hit_points, 34); // 60 x 0.5 + 4
                assert_eq!(spec.effective_skill(Skill::SmallGuns), 45);
                assert_eq!(spec.skills[Skill::BigGuns.index()], None);
            }
            SourceGame::NewVegas => {
                assert_eq!(spec.critter.hit_points, 28); // 60 x 0.4 + 4
                // Guns 80 sets both gun skills; the higher value wins.
                assert_eq!(spec.effective_skill(Skill::SmallGuns), 80);
                assert_eq!(spec.effective_skill(Skill::BigGuns), 80);
            }
        }
        // Melee 50 is below the untrained base (55 + 6): no points.
        assert_eq!(critter.skills[Skill::MeleeWeapons.index()], 0);
    }
}

/// The explosion's part takes its own scale, and only a class and damage
/// type with a row sends something flying (contracts 14.99).
#[test]
fn the_blast_scales_apart_and_projectiles_come_from_the_table() {
    let mut table = Rebalance::fallout3_default();
    let source = SourceWeapon {
        class: Some(WeaponClass::Grenade),
        damage: 1.0,
        blast: 100.0,
        explodes: true,
        damage_kind: SourceDamage::Explosive,
        ..ten_mm()
    };
    let spec = weapon_spec(&source, &table);
    assert_eq!(spec.damage, [18, 43]); // 1 x 0.6 + 100 x 0.3
    let nv = Rebalance::new_vegas_default();
    assert_eq!(weapon_spec(&source, &nv).damage, [15, 36]); // 100 x 0.25
    assert_eq!(spec.projectile, Some(0x0500_0019));
    assert_eq!(spec.sound, b'O');
    table.damage.blast_scale = 1.0;
    assert_eq!(weapon_spec(&source, &table).damage, [60, 141]);
    table.projectiles.clear();
    let spec = weapon_spec(&source, &table);
    assert_eq!((spec.projectile, spec.sound), (None, b'O')); // its class's
}

/// Every weapon has a sound letter: its projectile row's, its calibre's,
/// its damage type's or its class's, in this order (contracts 14.189).
#[test]
fn every_weapon_sounds_like_the_nearest_of_fallout_2() {
    use WeaponClass as C;
    for game in [SourceGame::Fallout3, SourceGame::NewVegas] {
        let table = Rebalance::for_game(game);
        let letter = |class: C, caliber: &str, damage_kind: SourceDamage, explodes: bool| {
            let source = SourceWeapon {
                class: Some(class),
                caliber: Some(caliber.to_owned()),
                damage_kind,
                explodes,
                ..ten_mm()
            };
            char::from(weapon_spec(&source, &table).sound)
        };
        use SourceDamage as D;
        for (class, caliber, damage, explodes, wanted) in [
            (C::Pistol, "10mm", D::Ballistic, false, 'A'),
            (C::Pistol, ".22 LR", D::Ballistic, false, 'B'),
            (C::Pistol, ".45 Auto", D::Ballistic, false, 'B'),
            (C::Pistol, ".357 Magnum", D::Ballistic, false, 'E'),
            (C::Pistol, "nobody knows", D::Ballistic, false, 'A'),
            (C::Pistol, "20 gauge", D::Ballistic, false, 'R'),
            (C::Smg, "10mm", D::Ballistic, false, 'D'),
            (C::Rifle, ".32", D::Ballistic, false, 'G'),
            (C::Rifle, "BB", D::Ballistic, false, 'U'),
            (C::Rifle, "40mm Grenade", D::Explosive, true, 'N'),
            (C::AssaultRifle, "5.56mm", D::Ballistic, false, 'H'),
            (C::AssaultRifle, "12 gauge", D::Ballistic, false, 'R'),
            (C::Shotgun, "shells", D::Ballistic, false, 'R'),
            (C::Minigun, "5mm", D::Ballistic, false, 'L'),
            (C::Flamer, "flamer fuel", D::Fire, false, 'I'),
            (C::Flamer, "flamer fuel", D::Explosive, false, 'I'),
            (C::Minigun, "ecp", D::Ballistic, false, 'M'),
            (C::Launcher, "missile", D::Explosive, true, 'N'),
            (C::Launcher, "fuel", D::Explosive, true, 'I'),
            (C::EnergyPistol, "energy cell", D::Laser, false, 'C'),
            (C::EnergyPistol, "energy cell", D::Plasma, false, 'F'),
            (C::EnergyPistol, "energy cell", D::Pulse, false, '#'),
            // The calibre wins over the damage type.
            (C::EnergyPistol, "alien power cell", D::Plasma, false, 'S'),
            (C::EnergyRifle, "mfc", D::Laser, false, 'J'),
            (C::EnergyRifle, "mfc", D::Plasma, false, 'K'),
            (C::EnergyRifle, "2mm EC", D::Laser, false, 'W'),
            (C::EnergyHeavy, "ecp", D::Laser, false, 'M'),
            (C::EnergyHeavy, "mfc", D::Plasma, false, 'K'),
            (C::Blade, "", D::Ballistic, false, '3'),
            (C::Blunt, "", D::Ballistic, false, '5'),
            (C::HeavyMelee, "", D::Ballistic, false, '7'),
            (C::Spear, "", D::Ballistic, false, '8'),
            (C::Unarmed, "", D::Ballistic, false, '1'),
            (C::Grenade, "", D::Plasma, true, 'P'),
            (C::Grenade, "", D::Fire, true, 'O'),
        ] {
            let found = letter(class, caliber, damage, explodes);
            assert_eq!(found, wanted, "{game:?} {class:?} {caliber} {damage:?}");
        }
        // An automatic weapon in a class of single shots.
        for (class, caliber, wanted) in [
            (C::Pistol, "9mm", 'D'),
            (C::Rifle, "5.56mm", 'H'),
            (C::EnergyPistol, "energy cell", 'C'),
        ] {
            let source = SourceWeapon {
                class: Some(class),
                caliber: Some(caliber.to_owned()),
                automatic: true,
                ..ten_mm()
            };
            assert_eq!(char::from(weapon_spec(&source, &table).sound), wanted);
        }
        // Every row can be found: `automatic`, a calibre of the table or a
        // damage type.
        for key in table.sounds.values().flat_map(|rows| rows.keys()) {
            let damage = [
                "automatic",
                "laser",
                "fire",
                "plasma",
                "electrical",
                "emp",
                "explosion",
            ];
            assert!(
                table.caliber(key).is_some() || damage.contains(&key.as_str()),
                "{key}"
            );
        }
        for (class, rule) in &table.classes {
            assert!(rule.sound.is_ascii_alphanumeric(), "{class:?}");
        }
    }
}

/// A voice of the source has the letter its row gives; without a row it
/// keeps Fallout 2's (contracts 14.198).
#[test]
fn a_voice_of_the_source_has_its_own_sound_letter() {
    use emit::rebalance::voice_key;
    let mut table = Rebalance::fallout3_default();
    table.voices.clear();
    let letter = |voice: Option<&str>, table: &Rebalance| {
        let source = SourceWeapon {
            voice: voice.map(str::to_owned),
            ..ten_mm()
        };
        let letter = char::from(weapon_spec(&source, table).sound);
        (letter, table.has_own_sound(&source, letter))
    };
    assert_eq!(letter(None, &table), ('A', false));
    assert_eq!(letter(Some("no such folder"), &table), ('A', false));
    table.voices.insert(voice_key("loud", 'A'), '(');
    // The same folder under another letter is another voice.
    table.voices.insert(voice_key("quiet", 'B'), ')');
    assert_eq!(letter(Some("loud"), &table), ('(', true));
    assert_eq!(letter(Some("quiet"), &table), ('A', false));
    assert_eq!(table.copied_letters()[&'('], 'A');
}

/// No two voices of a game have one letter, a letter is a sign that a file
/// name may hold on every system, and a voice only leaves its letter of
/// Fallout 2's to one that keeps it.
#[test]
fn the_sound_letters_of_the_voices_are_all_different() {
    for game in [SourceGame::Fallout3, SourceGame::NewVegas] {
        let table = Rebalance::for_game(game);
        let letters: std::collections::BTreeSet<char> = table.voices.values().copied().collect();
        assert_eq!(letters.len(), table.voices.len());
        for (key, letter) in &table.voices {
            assert!(letter.is_ascii_graphic(), "{key}");
            assert!(!letter.is_ascii_lowercase(), "{key}");
            assert!(!"<>:\"/\\|?*".contains(*letter), "{key}");
            let classic = key.chars().next_back().unwrap();
            let kept = table.voices.iter();
            let kept = kept.filter(|(k, l)| k.ends_with(classic) && **l == classic);
            assert_eq!(kept.count(), 1, "{key}");
        }
    }
}

/// A door sounds by the source's own opening sound, without one by its
/// mesh, and is a plain one when neither tells (contracts 14.218).
#[test]
fn a_door_sounds_like_what_it_opens_with_in_the_source() {
    use emit::openings::kind;
    for (file, name) in [
        ("fx/drs/drs_woodlight_01_open.wav", "woodlight_01"),
        ("fx/drs/bathroomstall/open", "bathroomstall"),
        ("fx/drs/vault/drs_vaultgear_open_stereo.wav", "vaultgear"),
        ("fx/drs/drs_playpen_open_a.wav", "playpen"),
        ("fx/obj/vegasdoor/sfx_vegasdoor_open.wav", "vegasdoor"),
        ("fx/drs/drs_antmound_close.wav", "antmound"),
        ("fx/drs/cave", "cave"),
    ] {
        assert_eq!(kind(file), name);
    }
    let mut table = Rebalance::for_game(SourceGame::Fallout3).openings;
    table.doors = [("iron", "Q("), ("reed", "-)"), ("oak", "EE")]
        .map(|(kind, row)| (kind.to_owned(), row.to_owned()))
        .into();
    table.door_meshes = [("gate", "iron"), ("gatereed", "reed")]
        .map(|(start, kind)| (start.to_owned(), kind.to_owned()))
        .into();
    let sound = |file, mesh| {
        let sound = table.sound(true, file, mesh);
        (sound.letter, sound.known)
    };
    assert_eq!(sound(Some("fx/drs/drs_oak_open.wav"), None), ('E', true));
    assert_eq!(
        sound(Some("fx/drs/oak/open"), Some("a/gate.nif")),
        ('E', true)
    );
    assert_eq!(sound(None, Some("Doors\\GateReed01.nif")), (')', true));
    assert_eq!(
        sound(Some("fx/none.wav"), Some("a/gate01.nif")),
        ('(', true)
    );
    assert_eq!(sound(None, Some("a/hatch.nif")), ('C', false));
    assert_eq!(sound(None, None), ('C', false));
    // A kind Fallout 2 has no sound for takes no files.
    assert_eq!(table.copied_letters(true), [('(', 'Q')].into());
    assert_eq!(table.problem(), None);
    for row in ["Q", "Q?", "CQ("] {
        table.doors.insert("bad".to_owned(), row.to_owned());
        assert!(table.problem().is_some(), "{row}");
    }
    table.doors.insert("bad".to_owned(), "L(".to_owned());
    assert!(table.problem().is_some(), "one letter, two meanings");
}

/// Every row names letters Fallout 2 has, or signs a file name may hold,
/// and every mesh names a kind.
#[test]
fn the_openings_of_both_games_are_in_order() {
    for game in [SourceGame::Fallout3, SourceGame::NewVegas] {
        let table = Rebalance::for_game(game).openings;
        assert_eq!(table.problem(), None);
        for (kinds, meshes, last) in [
            (&table.doors, &table.door_meshes, 'T'),
            (&table.containers, &table.container_meshes, 'E'),
        ] {
            for (kind, row) in kinds {
                let classic = row.chars().next().unwrap();
                assert!(('A'..=last).contains(&classic) || classic == '-', "{kind}");
                let own = row.chars().nth(1).unwrap();
                // A letter of Fallout 2's own stays what it is there.
                assert!(own == classic || !('A'..=last).contains(&own), "{kind}");
                assert!(!own.is_ascii_lowercase(), "{kind}");
            }
            assert!(meshes.values().all(|kind| kinds.contains_key(kind)));
        }
    }
}
