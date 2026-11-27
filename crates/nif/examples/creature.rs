//! Real-data look at one creature folder: its skeleton (bone tree, rest
//! heights), every mesh in it (primitives, skin bones, extents) and every
//! `.kf` (duration, loop, accumulation root, tracks, text keys, travel).
//! Prints tallies and names only; writes nothing.
//!
//! ```text
//! MOJAVE_MESHES_BSA=/path/to/meshes.bsa MOJAVE_CREATURE=meshes\\creatures\\protectron \
//!     cargo run -p nif --release --example creature
//! ```

use fnv_bsa::BsaArchive;
use nif::{Pose, extract_mesh, extract_skeleton, parse, parse_animation, pose};

fn main() {
    let archive = std::env::var("MOJAVE_MESHES_BSA").expect("MOJAVE_MESHES_BSA");
    let folder = std::env::var("MOJAVE_CREATURE")
        .expect("MOJAVE_CREATURE")
        .to_ascii_lowercase()
        .replace('/', "\\");
    let bones_only = std::env::var("MOJAVE_BONES").is_ok();
    let bsa = BsaArchive::open(std::path::Path::new(&archive)).expect("archive");
    let prefix = format!("{folder}\\");
    let entries: Vec<_> = bsa
        .entries()
        .iter()
        .filter(|e| e.path.starts_with(&prefix))
        .collect();
    println!("{} entries under {folder}", entries.len());
    let skeleton_path = format!("{folder}\\skeleton.nif");
    let skeleton = bsa
        .find(&skeleton_path)
        .and_then(|e| bsa.read(e).ok())
        .and_then(|b| parse(&b).ok())
        .and_then(|f| extract_skeleton(&f).ok());
    let Some(skeleton) = skeleton else {
        println!("no skeleton at {skeleton_path}");
        return;
    };
    let rest = Pose::rest(&skeleton);
    println!("skeleton: {} bones", skeleton.bones.len());
    for (i, bone) in skeleton.bones.iter().enumerate() {
        let m = rest.world[i];
        let depth = {
            let mut d = 0;
            let mut p = bone.parent;
            while let Some(q) = p {
                d += 1;
                p = skeleton.bones[q as usize].parent;
            }
            d
        };
        println!(
            "  {:>3} {}{} at ({:.1}, {:.1}, {:.1}) scale {:.3}",
            i,
            "  ".repeat(depth),
            bone.name,
            m[0][3],
            m[1][3],
            m[2][3],
            bone.local.scale
        );
    }
    if bones_only {
        return;
    }
    for entry in &entries {
        let Ok(bytes) = bsa.read(entry) else {
            println!("{}: unreadable", entry.path);
            continue;
        };
        if entry.path.ends_with(".nif") {
            if entry.path == skeleton_path {
                continue;
            }
            if let Ok(file) = parse(&bytes) {
                // The node tree: names, translations.
                let mut tree = Vec::new();
                for (i, e) in file.blocks.iter().enumerate() {
                    let (av, children) = match &e.block {
                        nif::Block::Node(n) => (&n.av, n.children.clone()),
                        nif::Block::TriShape(g) | nif::Block::TriStrips(g) => (&g.av, Vec::new()),
                        _ => continue,
                    };
                    tree.push(format!(
                        "#{i} {} {:?} t({:.1},{:.1},{:.1}) kids {:?}",
                        e.type_name,
                        av.net.name,
                        av.translation[0],
                        av.translation[1],
                        av.translation[2],
                        children
                    ));
                }
                println!("  nodes: {}", tree.join(" | "));
            }
            match parse(&bytes).and_then(|f| extract_mesh(&f)) {
                Ok(mesh) => {
                    println!("{}: {} primitives", entry.path, mesh.primitives.len());
                    for p in &mesh.primitives {
                        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
                        for v in &p.positions {
                            for k in 0..3 {
                                lo[k] = lo[k].min(v[k]);
                                hi[k] = hi[k].max(v[k]);
                            }
                        }
                        let bones: Vec<&str> = p
                            .skin
                            .as_ref()
                            .map(|s| s.bones.iter().map(|b| b.name.as_str()).collect())
                            .unwrap_or_default();
                        println!(
                            "    {:?} {} verts, x {:.0}..{:.0} y {:.0}..{:.0} z {:.0}..{:.0}, tex {:?}, skin bones {}: {}",
                            p.name,
                            p.positions.len(),
                            lo[0],
                            hi[0],
                            lo[1],
                            hi[1],
                            lo[2],
                            hi[2],
                            p.material.textures.first(),
                            bones.len(),
                            bones.join(", ")
                        );
                    }
                }
                Err(e) => println!("{}: {e}", entry.path),
            }
        } else if entry.path.ends_with(".kf") {
            match parse_animation(&bytes) {
                Ok(a) => {
                    let end = pose(&skeleton, &a, a.duration);
                    let keyed: usize = a.tracks.iter().filter(|t| !t.is_empty()).count();
                    let texts: Vec<String> = a
                        .text_keys
                        .iter()
                        .map(|(t, s)| format!("{t:.2}:{}", s.trim()))
                        .collect();
                    // The accumulation root's height path and lowest point.
                    let names: Vec<&str> = a
                        .tracks
                        .iter()
                        .filter(|t| !t.translations.is_empty())
                        .map(|t| t.bone.as_str())
                        .collect();
                    println!(
                        "{}: {:?} {:.2}s loop {} accum {:?} tracks {} ({} keyed) travel ({:.1}, {:.1}) texts [{}] moved [{}]",
                        entry.path,
                        a.name,
                        a.duration,
                        a.looping,
                        a.accum_root,
                        a.tracks.len(),
                        keyed,
                        end.travel[0],
                        end.travel[1],
                        texts.join(" "),
                        names.join(", ")
                    );
                }
                Err(e) => println!("{}: {e}", entry.path),
            }
        } else {
            println!("{}", entry.path);
        }
    }
}
