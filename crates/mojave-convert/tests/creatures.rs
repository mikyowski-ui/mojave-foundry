//! A creature through the critter stage, on synthetic data: the mini
//! town's dog is replaced (loose files win over archives) by a made-up
//! four-legged beast whose bones have no human names, whose body is rigid
//! shapes riding the bones they name, and whose folder holds a stand, a
//! walk and a death but no hit, no attack and no knock-down.

mod common;

use std::path::Path;
use std::sync::Arc;

use mojave_convert::critters::{AnimationLevel, CritterOptions, DeathSampler, Fall};
use mojave_convert::{critters, pipeline};
use nif::fixture::{KfDesc, KfTrack, NodeDesc, box_shape, linear_rotations, linear_translations};
use nif::{CYCLE_CLAMP, NiTransformData, QuatTransform, Transform};
use vault_formats::frm::FrmArchive;

const FOLDER: &str = "meshes/minitown/creatures/dog";
const TEXTURE: &str = "textures\\minitown\\creatures\\dog.dds";
/// Height of the beast's body bone above the ground.
const HIP: f32 = 30.0;

fn write(data: &Path, relative: &str, bytes: &[u8]) {
    let path = data.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn at(t: [f32; 3]) -> Transform {
    Transform::from_translation(t)
}

/// The beast's skeleton: `Bip01` (stored at hip height, keyed at the
/// ground by the animations, as the source's skeletons do), a body, a
/// neck and snout, four legs ending in tips on the ground.
fn skeleton() -> Vec<u8> {
    let mut body = NodeDesc::new("NiNode", "Body").with_node(
        NodeDesc::new("NiNode", "Neck")
            .with_transform(at([0.0, 20.0, 5.0]))
            .with_node(NodeDesc::new("NiNode", "Snout").with_transform(at([0.0, 8.0, 0.0]))),
    );
    for (k, (x, y)) in [(-6.0, 15.0), (6.0, 15.0), (-6.0, -15.0), (6.0, -15.0)]
        .into_iter()
        .enumerate()
    {
        body = body.with_node(
            NodeDesc::new("NiNode", &format!("Leg{k}"))
                .with_transform(at([x, y, 0.0]))
                .with_node(
                    NodeDesc::new("NiNode", &format!("Leg{k} Tip"))
                        .with_transform(at([0.0, 0.0, -HIP])),
                ),
        );
    }
    NodeDesc::root("Beast Root")
        .with_node(
            NodeDesc::new("NiNode", "Bip01")
                .with_transform(at([0.0, 0.0, HIP]))
                .with_node(NodeDesc::new("NiNode", "Bip01 NonAccum").with_node(body)),
        )
        .to_nif()
}

/// The body: one rigid box per bone it names, legs hanging below their
/// bones, and a tail that names no bone.
fn body() -> Vec<u8> {
    let mut root = NodeDesc::root("Beast")
        .with_shape(box_shape("Body:0", [14.0, 36.0, 10.0], TEXTURE))
        .with_shape(box_shape("Snout:0", [6.0, 8.0, 6.0], TEXTURE))
        .with_shape(box_shape("Tail:0", [2.0, 10.0, 2.0], TEXTURE));
    for k in 0..4 {
        root = root.with_shape(
            box_shape(&format!("Leg{k}:0"), [4.0, 4.0, HIP], TEXTURE)
                .with_transform(at([0.0, 0.0, -HIP])),
        );
    }
    root.to_nif()
}

fn neck() -> Vec<u8> {
    NodeDesc::root("Neck")
        .with_shape(box_shape("Neck:0", [5.0, 5.0, 6.0], TEXTURE))
        .to_nif()
}

/// `Bip01` keyed at the ground (moving along +Y by `travel` over the
/// loop), `Bip01 NonAccum` lifted to the hips.
fn locomotion(name: &str, seconds: f32, travel: f32) -> Vec<u8> {
    KfDesc::new(name, seconds)
        .with_track(KfTrack::Keyed {
            bone: "Bip01".to_owned(),
            transform: QuatTransform::default(),
            data: Some(NiTransformData {
                translations: linear_translations(&[
                    (0.0, [0.0; 3]),
                    (seconds, [0.0, travel, 0.0]),
                ]),
                ..NiTransformData::default()
            }),
        })
        .with_track(KfTrack::Keyed {
            bone: "Bip01 NonAccum".to_owned(),
            transform: QuatTransform {
                translation: [0.0, 0.0, HIP],
                ..QuatTransform::default()
            },
            data: None,
        })
        .to_kf()
}

/// A one-shot death: the body sinks and rolls onto its side.
fn death() -> Vec<u8> {
    let (s, c) = (std::f32::consts::FRAC_PI_4).sin_cos();
    let mut desc = KfDesc::new("Death", 0.5)
        .with_track(KfTrack::Keyed {
            bone: "Bip01".to_owned(),
            transform: QuatTransform::default(),
            data: None,
        })
        .with_track(KfTrack::Keyed {
            bone: "Bip01 NonAccum".to_owned(),
            transform: QuatTransform::default(),
            data: Some(NiTransformData {
                translations: linear_translations(&[
                    (0.0, [0.0, 0.0, HIP]),
                    (0.5, [0.0, 0.0, 8.0]),
                ]),
                ..linear_rotations(&[(0.0, [1.0, 0.0, 0.0, 0.0]), (0.5, [c, 0.0, s, 0.0])])
            }),
        });
    desc.cycle_type = CYCLE_CLAMP;
    desc.to_kf()
}

/// No physics: every fall is refused, so the stage falls back to the
/// creature's own death.
struct NoFalls;

impl DeathSampler for NoFalls {
    fn fall(
        &self,
        _: &nif::Skeleton,
        _: &nif::Pose,
        _: Fall,
        _: u64,
        _: f32,
    ) -> Result<Vec<nif::Pose>, String> {
        Err("no physics here".to_owned())
    }

    fn name(&self) -> String {
        "none".to_owned()
    }
}

#[test]
fn a_beast_without_human_bones_becomes_a_full_combat_set() {
    let fixture = common::fixture();
    let data = &fixture.fnv;
    write(data, &format!("{FOLDER}/skeleton.nif"), &skeleton());
    write(data, &format!("{FOLDER}/dogbody.nif"), &body());
    write(data, &format!("{FOLDER}/dogtail.nif"), &neck());
    write(
        data,
        &format!("{FOLDER}/mtidle.kf"),
        &locomotion("Idle", 1.0, 0.0),
    );
    write(
        data,
        &format!("{FOLDER}/locomotion/mtforward.kf"),
        &locomotion("Forward", 1.0, 60.0),
    );
    write(data, &format!("{FOLDER}/death.kf"), &death());

    let inputs = fixture.inputs("out", 2);
    pipeline::extract(&inputs).expect("the extract runs");
    let store = mir::Mir::open(&inputs.mir_dir()).unwrap();
    let doc = store
        .actors()
        .filter_map(|e| store.actor(&e.form).unwrap())
        .find(|d| d.editor_id.as_deref() == Some("MTDog"))
        .expect("the dog has a document");
    assert!(doc.animations.is_some(), "{:?}", doc.notes);
    assert!(doc.animation_paths.contains_key("death"));

    let options = CritterOptions {
        level: AnimationLevel::Combat,
        only: vec!["MTDog".to_owned()],
        sampler: Arc::new(NoFalls),
        ..CritterOptions::default()
    };
    // At the minimal level a creature is still left out, as before.
    let minimal = CritterOptions {
        level: AnimationLevel::Minimal,
        ..options.clone()
    };
    critters::critters_with(&inputs, &minimal).expect("the minimal stage runs");
    let entry = critters::read_index(&inputs)
        .unwrap()
        .into_iter()
        .find(|e| e.editor_id.as_deref() == Some("MTDog"))
        .unwrap();
    assert_eq!(
        entry.error.as_deref(),
        Some("not a human: creatures are not rendered yet")
    );

    let summary = critters::critters_with(&inputs, &options).expect("the stage runs");
    assert_eq!(summary.failed, 0, "{:?}", summary);
    let entry = critters::read_index(&inputs)
        .unwrap()
        .into_iter()
        .find(|e| e.editor_id.as_deref() == Some("MTDog"))
        .unwrap();
    let key = entry.set.unwrap_or_else(|| panic!("{:?}", entry.error));
    let meta = critters::read_meta(&inputs, &key).unwrap();

    // The rig: the four leg tips are its feet; it has no head or hand.
    let rig = meta.rig.as_deref().expect("a creature set names its rig");
    assert!(
        rig.contains("feet [Leg0 Tip, Leg1 Tip, Leg2 Tip, Leg3 Tip]"),
        "{rig}"
    );
    assert!(rig.contains("NamedBone"), "{rig}");
    // What was made from what, said in the notes and the sources.
    assert!(
        meta.notes.iter().any(|n| n.contains("Tail:0")),
        "{:?}",
        meta.notes
    );
    assert!(
        meta.notes.iter().any(|n| n.starts_with("ao:")),
        "{:?}",
        meta.notes
    );
    assert!(
        meta.real["ao"].source.contains("stand"),
        "{:?}",
        meta.real["ao"]
    );
    assert!(meta.real["an"].source.contains("no dodge"));
    assert!(
        meta.real["ba"].source.contains("death"),
        "{:?}",
        meta.real["ba"]
    );
    assert!(meta.real["rb"].source.contains("last frame"));
    assert!(meta.placeholders.is_empty(), "{:?}", meta.placeholders);

    // Every animation a fight requires, six directions each.
    let files = critters::read_set(&inputs, &key).unwrap();
    for requirement in emit::animation::combat_requirements(&[]) {
        if requirement.need != emit::Need::Required {
            continue;
        }
        let suffix = requirement.suffix().unwrap();
        let frm = FrmArchive::parse(&files[&suffix]).unwrap_or_else(|e| panic!("{suffix}: {e}"));
        for direction in 0..6 {
            let frame = frm.frame(direction, 0).expect("a frame in every direction");
            assert!(
                frame.pixels().iter().any(|&p| p != 0),
                "{suffix} {direction} is drawn"
            );
        }
    }
    // The walk moves forward along each facing's hex step.
    let walk = FrmArchive::parse(&files[critters::WALK]).unwrap();
    for (direction, step) in emit::HEX_STEPS.iter().enumerate() {
        let mut total = [0i32; 2];
        for k in 0..walk.frame_count() {
            let d = walk.frame(direction, k).unwrap().displacement;
            total[0] += i32::from(d[0]);
            total[1] += i32::from(d[1]);
        }
        assert_eq!(
            total[0] * step[1],
            total[1] * step[0],
            "{direction}: {total:?}"
        );
        assert!(
            total[0] * step[0] + total[1] * step[1] > 0,
            "{direction}: {total:?}"
        );
    }

    // A second run reuses the set.
    let again = critters::critters_with(&inputs, &options).unwrap();
    assert_eq!((again.rendered, again.reused), (0, 1));
}

/// Two creatures that differ only in scale share the cache of rendered
/// animations: each must still be drawn at its own size, whichever was
/// rendered first.
#[test]
fn a_clip_cached_at_one_scale_is_not_taken_for_another() {
    let fixture = common::fixture();
    let data = &fixture.fnv;
    write(data, &format!("{FOLDER}/skeleton.nif"), &skeleton());
    write(data, &format!("{FOLDER}/dogbody.nif"), &body());
    write(data, &format!("{FOLDER}/dogtail.nif"), &neck());
    write(
        data,
        &format!("{FOLDER}/mtidle.kf"),
        &locomotion("Idle", 1.0, 0.0),
    );
    write(
        data,
        &format!("{FOLDER}/locomotion/mtforward.kf"),
        &locomotion("Forward", 1.0, 60.0),
    );
    write(data, &format!("{FOLDER}/death.kf"), &death());
    let options = CritterOptions {
        level: AnimationLevel::Combat,
        only: vec!["MTDog".to_owned()],
        sampler: Arc::new(NoFalls),
        ..CritterOptions::default()
    };
    // The stage with the dog's document at `scale`.
    let drawn = |inputs: &mojave_convert::Inputs, scale: f32| {
        let store = mir::Mir::open(&inputs.mir_dir()).unwrap();
        let mut doc = store
            .actors()
            .filter_map(|e| store.actor(&e.form).unwrap())
            .find(|d| d.editor_id.as_deref() == Some("MTDog"))
            .expect("the dog has a document");
        doc.creature.as_mut().expect("a creature").scale = scale;
        let path = actor_file(&inputs.mir_dir().join("actors"), "MTDog");
        std::fs::write(path, serde_json::to_string(&doc).unwrap()).unwrap();
        critters::critters_with(inputs, &options).expect("the stage runs");
        let entry = critters::read_index(inputs)
            .unwrap()
            .into_iter()
            .find(|e| e.editor_id.as_deref() == Some("MTDog"))
            .unwrap();
        let key = entry.set.unwrap_or_else(|| panic!("{:?}", entry.error));
        critters::read_set(inputs, &key).unwrap()
    };

    let shared = fixture.inputs("shared", 1);
    pipeline::extract(&shared).expect("the extract runs");
    let alone = fixture.inputs("alone", 1);
    pipeline::extract(&alone).expect("the extract runs");

    let small = drawn(&shared, 1.0);
    let after_the_small = drawn(&shared, 1.5);
    let by_itself = drawn(&alone, 1.5);
    assert_ne!(small[critters::WALK], by_itself[critters::WALK]);
    for (suffix, bytes) in &by_itself {
        assert!(
            after_the_small[suffix] == *bytes,
            "{suffix} depends on what was rendered before"
        );
    }
}

/// The MIR file of the actor with this editor id.
fn actor_file(dir: &Path, editor_id: &str) -> std::path::PathBuf {
    let named = format!("\"{editor_id}\"");
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains(&named)))
        .expect("the actor's file")
}

#[test]
fn rig_files_parse_by_skeleton_path() {
    let rigs = critters::parse_rigs(
        "['Meshes\\Creatures\\Beast\\Skeleton.nif']\nfeet = [\"Paw\"]\nrigid = \"named_bone\"\n",
    )
    .unwrap();
    let rig = &rigs["meshes\\creatures\\beast\\skeleton.nif"];
    assert_eq!(rig.feet, ["Paw"]);
    assert_eq!(rig.head, "Bip01 Head", "the rest is the human rig's");
    assert!(critters::parse_rigs("[x]\nwings = 2\n").is_err());
}

#[test]
fn a_beast_without_a_death_rolls_onto_its_side() {
    let fixture = common::fixture();
    let data = &fixture.fnv;
    write(data, &format!("{FOLDER}/skeleton.nif"), &skeleton());
    write(data, &format!("{FOLDER}/dogbody.nif"), &body());
    write(data, &format!("{FOLDER}/dogtail.nif"), &neck());
    write(
        data,
        &format!("{FOLDER}/mtidle.kf"),
        &locomotion("Idle", 1.0, 0.0),
    );
    write(
        data,
        &format!("{FOLDER}/locomotion/mtforward.kf"),
        &locomotion("Forward", 1.0, 60.0),
    );
    let inputs = fixture.inputs("out", 1);
    pipeline::extract(&inputs).expect("the extract runs");
    let options = CritterOptions {
        level: AnimationLevel::Combat,
        only: vec!["MTDog".to_owned()],
        ..CritterOptions::default()
    };
    critters::critters_with(&inputs, &options).expect("the stage runs");
    let entry = critters::read_index(&inputs)
        .unwrap()
        .into_iter()
        .find(|e| e.editor_id.as_deref() == Some("MTDog"))
        .unwrap();
    let key = entry.set.unwrap_or_else(|| panic!("{:?}", entry.error));
    let meta = critters::read_meta(&inputs, &key).unwrap();
    for suffix in ["ba", "bb"] {
        assert!(
            meta.real[suffix].source.contains("rolled onto its side"),
            "{suffix}: {:?}",
            meta.real[suffix]
        );
    }
    assert!(meta.notes.iter().any(|n| n.contains("rolls onto its side")));
    // The corpse lies lower than the beast stands, in every direction.
    let files = critters::read_set(&inputs, &key).unwrap();
    let stand = FrmArchive::parse(&files["aa"]).unwrap();
    let corpse = FrmArchive::parse(&files["ra"]).unwrap();
    for direction in 0..6 {
        let standing = stand.frame(direction, 0).unwrap().height;
        let lying = corpse.frame(direction, 0).unwrap().height;
        assert!(lying < standing, "{direction}: {lying} vs {standing}");
    }
}
