//! A rig: which bones of a skeleton play which part when a character is
//! posed and drawn (the feet, the hand that holds a weapon, the head
//! rigid pieces ride, where the upper body starts).
//!
//! The human rig ([`Rig::human`]) names the bones of the source's human
//! skeleton, and is what every human is rendered with. Any other skeleton
//! gets [`Rig::infer`]: the same names where it has them, else bones found
//! by name convention (a bone named like a foot, a head, a hand, a spine),
//! else bones found by shape (the lowest leaf bones are the feet). A rig
//! can also be stated outright, as TOML or JSON (every field optional,
//! unknown fields refused), and [`Rig::resolve`] turns it into bone
//! indexes, leaving out names the skeleton lacks.

use serde::{Deserialize, Serialize};

use crate::pose::Pose;
use crate::skeleton::Skeleton;

/// How a part without a skin follows the skeleton.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RigidRule {
    /// Every rigid part rides [`Rig::head`], modelled upright around the
    /// bone's origin (the bone's rest rotation undone): hair and hats.
    #[default]
    Head,
    /// Each rigid shape rides the bone its name names (the shape name
    /// without a `:<n>` suffix, any case), in that bone's own space, as
    /// a creature's attached pieces are modelled; a shape whose name names
    /// no bone is left out.
    NamedBone,
}

/// The parts bones play, by bone name. See the module notes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Rig {
    /// The bones that stand on the ground (feet, paws), for ground contact
    /// and the walk's foot-slide measure.
    pub feet: Vec<String>,
    /// The bone a held weapon rides, in order of preference.
    pub weapon: Vec<String>,
    /// The hand a drawn weapon is in: the source's parent switches name it.
    pub hand: String,
    /// The bone rigid head pieces ride ([`RigidRule::Head`]).
    pub head: String,
    /// The bone an upper-body overlay (aiming over a walk) starts at.
    pub upper_body: String,
    /// How parts without a skin follow the skeleton.
    pub rigid: RigidRule,
}

impl Default for Rig {
    fn default() -> Self {
        Self::human()
    }
}

/// The human skeleton's bones.
const HUMAN_FEET: [&str; 2] = ["Bip01 L Foot", "Bip01 R Foot"];
const HUMAN_WEAPON: [&str; 2] = ["Weapon", "Bip01 R Hand"];
const HUMAN_HAND: &str = "Bip01 R Hand";
const HUMAN_HEAD: &str = "Bip01 Head";
const HUMAN_UPPER_BODY: &str = "Bip01 Spine1";

/// A [`Rig`] as bone indexes of one skeleton.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ResolvedRig {
    pub feet: Vec<u32>,
    pub weapon: Option<u32>,
    pub hand: Option<u32>,
    pub head: Option<u32>,
    pub upper_body: Option<u32>,
}

impl Rig {
    /// The source's human skeleton: feet `Bip01 L Foot` and `Bip01 R
    /// Foot`, weapon `Weapon` then `Bip01 R Hand`, head `Bip01 Head`,
    /// upper body from `Bip01 Spine1`, rigid parts on the head.
    pub fn human() -> Self {
        Self {
            feet: HUMAN_FEET.iter().map(|s| (*s).to_owned()).collect(),
            weapon: HUMAN_WEAPON.iter().map(|s| (*s).to_owned()).collect(),
            hand: HUMAN_HAND.to_owned(),
            head: HUMAN_HEAD.to_owned(),
            upper_body: HUMAN_UPPER_BODY.to_owned(),
            rigid: RigidRule::Head,
        }
    }

    /// Whether this is [`Rig::human`].
    pub fn is_human(&self) -> bool {
        *self == Self::human()
    }

    /// The rig of a non-human skeleton, by convention; rigid parts ride
    /// the bones they name ([`RigidRule::NamedBone`]).
    ///
    /// - **Feet:** the human feet if the skeleton has both; else every
    ///   bone named like a foot, paw or hoof (`foot`, not `footsteps`);
    ///   else like a toe; else the leaf bones whose rest height is within
    ///   a tenth of the figure's height of the lowest bone.
    /// - **Head:** `Bip01 Head`, else the first bone named like a head.
    /// - **Hand:** `Bip01 R Hand`, else the first bone named like a right
    ///   hand, else like a hand, claw or jaw (what a creature attacks with).
    /// - **Weapon:** `Weapon` if present, then the hand.
    /// - **Upper body:** `Bip01 Spine1`, `Bip01 Spine`, `Bip01 Spine2`,
    ///   else the first bone named like a spine.
    ///
    /// A role nothing matches is left empty.
    pub fn infer(skeleton: &Skeleton) -> Self {
        let names: Vec<&str> = skeleton.bones.iter().map(|b| b.name.as_str()).collect();
        let lower: Vec<String> = names.iter().map(|n| n.to_ascii_lowercase()).collect();
        let has = |name: &str| skeleton.find(name).is_some();
        let first_like = |words: &[&str], not: &[&str]| -> Option<String> {
            words.iter().find_map(|word| {
                lower
                    .iter()
                    .position(|n| n.contains(word) && !not.iter().any(|x| n.contains(x)))
                    .map(|i| names[i].to_owned())
            })
        };
        let all_like = |words: &[&str], not: &[&str]| -> Vec<String> {
            lower
                .iter()
                .enumerate()
                .filter(|(_, n)| {
                    words.iter().any(|w| n.contains(w)) && !not.iter().any(|x| n.contains(x))
                })
                .map(|(i, _)| names[i].to_owned())
                .collect()
        };

        let feet = if HUMAN_FEET.iter().all(|f| has(f)) {
            HUMAN_FEET.iter().map(|s| (*s).to_owned()).collect()
        } else {
            let mut feet = all_like(&["foot", "paw", "hoof"], &["footstep"]);
            if feet.is_empty() {
                feet = all_like(&["toe"], &[]);
            }
            if feet.is_empty() {
                feet = lowest_leaves(skeleton);
            }
            feet
        };
        let head = if has(HUMAN_HEAD) {
            HUMAN_HEAD.to_owned()
        } else {
            first_like(&["head"], &[]).unwrap_or_default()
        };
        let hand = if has(HUMAN_HAND) {
            HUMAN_HAND.to_owned()
        } else {
            first_like(&["r hand", "rhand", "right hand"], &[])
                .or_else(|| first_like(&["hand", "claw", "jaw"], &[]))
                .unwrap_or_default()
        };
        let mut weapon = Vec::new();
        if has("Weapon") {
            weapon.push("Weapon".to_owned());
        }
        if !hand.is_empty() {
            weapon.push(hand.clone());
        }
        let upper_body = ["Bip01 Spine1", "Bip01 Spine", "Bip01 Spine2"]
            .iter()
            .find(|b| has(b))
            .map(|b| (*b).to_owned())
            .or_else(|| first_like(&["spine"], &[]))
            .unwrap_or_default();
        Self {
            feet,
            weapon,
            hand,
            head,
            upper_body,
            rigid: RigidRule::NamedBone,
        }
    }

    /// The rig as bone indexes; a name the skeleton lacks is left out.
    pub fn resolve(&self, skeleton: &Skeleton) -> ResolvedRig {
        let find = |name: &str| (!name.is_empty()).then(|| skeleton.find(name)).flatten();
        ResolvedRig {
            feet: self.feet.iter().filter_map(|f| find(f)).collect(),
            weapon: self.weapon.iter().find_map(|w| find(w)),
            hand: find(&self.hand),
            head: find(&self.head),
            upper_body: find(&self.upper_body),
        }
    }

    /// A one-line text of the rig, for cache keys and reports.
    pub fn key(&self) -> String {
        format!(
            "feet [{}] weapon [{}] hand {:?} head {:?} upper {:?} rigid {:?}",
            self.feet.join(", "),
            self.weapon.join(", "),
            self.hand,
            self.head,
            self.upper_body,
            self.rigid
        )
    }
}

/// The bone a rigid shape named `shape` rides under
/// [`RigidRule::NamedBone`]: the bone of that name, or of that name
/// without a trailing `:<digits>`, any case; else the one bone whose name
/// ends with it as a last word (a shape `Brain` on a bone `Bip01 Spine
/// Brain`). `None` when no bone, or several, match.
pub fn bone_of_shape(skeleton: &Skeleton, shape: &str) -> Option<u32> {
    let trimmed = match shape.rsplit_once(':') {
        Some((head, tail)) if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => shape,
    };
    let trimmed = trimmed.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(bone) = skeleton.find(trimmed) {
        return Some(bone);
    }
    let suffix = format!(" {}", trimmed.to_ascii_lowercase());
    let mut ends = skeleton
        .bones
        .iter()
        .enumerate()
        .filter(|(_, b)| b.name.to_ascii_lowercase().ends_with(&suffix));
    match (ends.next(), ends.next()) {
        (Some((i, _)), None) => Some(i as u32),
        _ => None,
    }
}

/// Leaf bones (no child) whose rest height is within a tenth of the
/// skeleton's height of its lowest bone, in bone order.
fn lowest_leaves(skeleton: &Skeleton) -> Vec<String> {
    let rest = Pose::rest(skeleton);
    let heights: Vec<f32> = rest.world.iter().map(|m| m[2][3]).collect();
    let mut has_child = vec![false; skeleton.bones.len()];
    for bone in &skeleton.bones {
        if let Some(p) = bone.parent.and_then(|p| has_child.get_mut(p as usize)) {
            *p = true;
        }
    }
    let leaves: Vec<usize> = (0..skeleton.bones.len())
        .filter(|&i| !has_child[i])
        .collect();
    let (low, high) = heights
        .iter()
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), &h| {
            (lo.min(h), hi.max(h))
        });
    if leaves.is_empty() || !low.is_finite() {
        return Vec::new();
    }
    let margin = ((high - low) * 0.1).max(1.0);
    let lowest_leaf = leaves
        .iter()
        .map(|&i| heights[i])
        .fold(f32::INFINITY, f32::min);
    leaves
        .into_iter()
        .filter(|&i| heights[i] <= lowest_leaf + margin)
        .map(|i| skeleton.bones[i].name.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skeleton::{Bone, BoneTransform};

    fn bone(name: &str, parent: Option<u32>, at: [f32; 3]) -> Bone {
        Bone {
            name: name.to_owned(),
            parent,
            local: BoneTransform {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                translation: at,
                scale: 1.0,
            },
        }
    }

    /// A made-up four-legged beast: root, body, neck and snout, four legs
    /// ending in unnamed tips.
    fn beast() -> Skeleton {
        let mut bones = vec![
            bone("Root", None, [0.0, 0.0, 30.0]),
            bone("Body", Some(0), [0.0, 0.0, 0.0]),
            bone("Neck", Some(1), [0.0, 20.0, 5.0]),
            bone("Snout", Some(2), [0.0, 8.0, 0.0]),
        ];
        for (k, (x, y)) in [(-6.0, 15.0), (6.0, 15.0), (-6.0, -15.0), (6.0, -15.0)]
            .into_iter()
            .enumerate()
        {
            let upper = bones.len() as u32;
            bones.push(bone(&format!("Leg{k}"), Some(1), [x, y, 0.0]));
            bones.push(bone(&format!("Leg{k} Tip"), Some(upper), [0.0, 0.0, -30.0]));
        }
        Skeleton { bones }
    }

    #[test]
    fn the_human_rig_is_the_default_and_names_the_human_bones() {
        let rig = Rig::default();
        assert!(rig.is_human());
        assert_eq!(rig.feet, ["Bip01 L Foot", "Bip01 R Foot"]);
        assert_eq!(rig.rigid, RigidRule::Head);
    }

    #[test]
    fn a_beast_without_named_feet_stands_on_its_lowest_leaves() {
        let skeleton = beast();
        let rig = Rig::infer(&skeleton);
        assert_eq!(rig.feet, ["Leg0 Tip", "Leg1 Tip", "Leg2 Tip", "Leg3 Tip"]);
        assert_eq!(rig.head, "");
        assert_eq!(rig.rigid, RigidRule::NamedBone);
        let resolved = rig.resolve(&skeleton);
        assert_eq!(resolved.feet, [5, 7, 9, 11]);
        assert_eq!(resolved.head, None);
        assert!(!rig.is_human());
    }

    #[test]
    fn named_bones_win_over_shape() {
        let mut skeleton = beast();
        skeleton.bones[3].name = "Beast Head".to_owned();
        skeleton.bones[5].name = "Beast LF Paw".to_owned();
        skeleton
            .bones
            .push(bone("Beast Spine", Some(1), [0.0, 0.0, 2.0]));
        skeleton
            .bones
            .push(bone("Beast Jaw", Some(3), [0.0, 2.0, -1.0]));
        let rig = Rig::infer(&skeleton);
        assert_eq!(rig.feet, ["Beast LF Paw"]);
        assert_eq!(rig.head, "Beast Head");
        assert_eq!(rig.hand, "Beast Jaw");
        assert_eq!(rig.weapon, ["Beast Jaw"]);
        assert_eq!(rig.upper_body, "Beast Spine");
    }

    #[test]
    fn a_stated_rig_reads_from_toml_like_json_and_keeps_the_rest_default() {
        let rig: Rig =
            serde_json::from_str(r#"{"feet": ["Leg0 Tip"], "rigid": "named_bone"}"#).unwrap();
        assert_eq!(rig.feet, ["Leg0 Tip"]);
        assert_eq!(rig.head, "Bip01 Head");
        assert_eq!(rig.rigid, RigidRule::NamedBone);
        assert!(serde_json::from_str::<Rig>(r#"{"toes": []}"#).is_err());
    }

    #[test]
    fn shapes_ride_the_bone_they_name() {
        let skeleton = beast();
        assert_eq!(bone_of_shape(&skeleton, "Snout:0"), Some(3));
        assert_eq!(bone_of_shape(&skeleton, "snout"), Some(3));
        assert_eq!(bone_of_shape(&skeleton, "Tail:1"), None);
        // A last word of one bone's name; of two, none.
        assert_eq!(bone_of_shape(&skeleton, "Tip"), None);
        assert_eq!(bone_of_shape(&skeleton, "Leg2 Tip:0"), Some(9));
        let mut named = skeleton.clone();
        named.bones[2].name = "Body Neck Plate".to_owned();
        assert_eq!(bone_of_shape(&named, "Plate:0"), Some(2));
        assert_eq!(bone_of_shape(&skeleton, ":0"), None);
    }
}
