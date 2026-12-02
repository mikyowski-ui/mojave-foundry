//! Shows the exit-grid stamp (`foundry_render::ExitStamp`) in the owner's
//! Fallout 2 palette: one patch of exit hexes stamped over a dark rust-brown
//! metal floor and over pale dirt, each colour taken to the nearest palette
//! entry as the hub's stamp does, with the rim snapped to the palette
//! (`ExitStamp::with_palette`) and without. Writes a 4x PNG under the
//! workspace's ignored `out/`.
//!
//! ```text
//! cargo run --release -p map-slicer --example exit_stamp -- \
//!     --f2 <fallout 2> --out out/hub-v1.1/work-townmap
//! ```

use std::path::{Path, PathBuf};

use foundry_render::{ExitKind, ExitMark, ExitStamp};
use quantize::PaletteMap;
use vault_formats::geometry::HexGrid;
use vault_formats::{Dat2Archive, Palette, Vfs};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let get = |key: &str| {
        args.iter()
            .position(|a| a == key)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let f2 = PathBuf::from(get("--f2").expect("--f2"));
    let out = PathBuf::from(get("--out").expect("--out"));
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out_root = workspace.join("out").canonicalize().expect("out/");
    std::fs::create_dir_all(&out).expect("create output");
    let out = out.canonicalize().expect("output");
    assert!(out.starts_with(&out_root), "--out must sit under out/");
    let dat = Dat2Archive::open(f2.join("master.dat")).expect("master.dat");
    let palette = Palette::parse(&dat.read("color.pal").expect("color.pal")).expect("palette");
    let map = PaletteMap::try_new(&palette).expect("palette map");

    let grid = HexGrid::default();
    let hexes: Vec<i32> = vec![20_100, 20_101, 20_102, 20_301, 20_302, 20_500, 20_501];
    let marks = [ExitMark {
        hexes: hexes.clone(),
        kind: ExitKind::Town,
    }];
    let plain = ExitStamp::new(&marks);
    let snapped = ExitStamp::new(&marks).with_palette(|c| map.colour(map.nearest(c)));
    println!(
        "rim constants {:?}, snapped to the palette {:?}",
        plain.rim_colours(),
        snapped.rim_colours()
    );
    let mut b = [i32::MAX, i32::MAX, i32::MIN, i32::MIN];
    for &h in &hexes {
        let c = grid.hex_center(h).expect("centre");
        b = [
            b[0].min(c[0] as i32 - 30),
            b[1].min(c[1] as i32 - 22),
            b[2].max(c[0] as i32 + 30),
            b[3].max(c[1] as i32 + 22),
        ];
    }
    let (pw, ph) = ((b[2] - b[0]) as usize, (b[3] - b[1]) as usize);
    // Two floors: dark rust-brown metal and pale dirt, a little texture.
    let floors = [[78u8, 50, 36], [204, 182, 146]];
    let (w, h) = (pw * 2, ph * 2);
    let mut rgba = vec![0u8; w * h * 4];
    for (row, stamp) in [&plain, &snapped].iter().enumerate() {
        for (col, floor) in floors.iter().enumerate() {
            for y in 0..ph {
                for x in 0..pw {
                    let point = [b[0] + x as i32, b[1] + y as i32];
                    let grain = ((x * 7 + y * 13) % 5) as i16 * 3 - 6;
                    let base = floor.map(|c| (i16::from(c) + grain).clamp(0, 255) as u8);
                    let rgb = stamp.apply_rgb(base, point).unwrap_or(base);
                    let c = map.colour(map.nearest(rgb));
                    let at = ((row * ph + y) * w + col * pw + x) * 4;
                    rgba[at..at + 3].copy_from_slice(&c);
                    rgba[at + 3] = 255;
                }
            }
        }
    }
    let k = 4;
    let mut big = vec![0u8; w * h * k * k * 4];
    for y in 0..h * k {
        for x in 0..w * k {
            let s = ((y / k) * w + x / k) * 4;
            let d = (y * w * k + x) * 4;
            big[d..d + 4].copy_from_slice(&rgba[s..s + 4]);
        }
    }
    let png = foundry_gallery::encode_png(&big, (w * k) as u32, (h * k) as u32).expect("png");
    let path = out.join("exit-stamp-4x.png");
    std::fs::write(&path, png).expect("write");
    println!(
        "wrote {} (rows: constants, snapped; columns: metal, dirt)",
        path.display()
    );
}
