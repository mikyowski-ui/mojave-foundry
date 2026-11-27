//! Target B: the objects of a written map as the engine places their art
//! (contracts 12.4, "Interaction"), for the backdrop's pick clearance and
//! the interaction check of `mojave-convert`.
//!
//! Each object of the map, parsed back through `vault-formats` over the
//! base files with the layer mounted on top (as [`crate::verify_layer`]),
//! with the frame its art shows at its orientation (frame 0 unless the
//! object stores another one that exists) placed as the engine places a
//! sprite: bottom centre at the hex centre (default grid, origin zero: map
//! screen space) plus the direction's shift and the object's displacement,
//! the left edge at half the width before it.

use std::collections::BTreeMap;

use vault_formats::map::MapFile;
use vault_formats::mod_manifest::MANIFEST;
use vault_formats::{
    ArtCatalog, Fid, FrmArchive, GameProfile, HexGrid, LocalPrototypeCatalog, Vfs,
};

use crate::BuildError;

/// The opaque pixels of one placed frame, in map screen space.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrawnSprite {
    pub left: i64,
    pub top: i64,
    pub width: u32,
    pub height: u32,
    /// Row-major, `width * height`: whether the pixel is drawn.
    pub mask: Vec<bool>,
}

impl DrawnSprite {
    /// Every drawn pixel's map screen point.
    pub fn points(&self) -> impl Iterator<Item = [i64; 2]> + '_ {
        let w = self.width as usize;
        self.mask
            .iter()
            .enumerate()
            .filter(|(_, m)| **m)
            .map(move |(i, _)| [self.left + (i % w) as i64, self.top + (i / w) as i64])
    }
    /// How many pixels are drawn.
    pub fn opaque(&self) -> usize {
        self.mask.iter().filter(|m| **m).count()
    }
}

/// One object of a written map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrawnObject {
    pub id: u32,
    pub pid: u32,
    pub elevation: u8,
    /// `None` for an object in an inventory or without a hex (not listed).
    pub hex: i32,
    /// The object's basic flags (hidden `0x1`, flat `0x8`).
    pub flags: u32,
    pub art_id: u32,
    /// `None` when the art does not resolve to a frame.
    pub sprite: Option<DrawnSprite>,
}

impl DrawnObject {
    pub fn hidden(&self) -> bool {
        self.flags & 0x1 != 0
    }
    pub fn flat(&self) -> bool {
        self.flags & 0x8 != 0
    }
    /// The PID's category: 0 item, 1 critter, 2 scenery, 3 wall, 5 misc.
    pub fn category(&self) -> u32 {
        self.pid >> 24
    }
}

/// Every top-level object with a hex of `maps/<map_file>` in `layer`
/// (mounted over `base_files`), in map order, each with its drawn frame.
pub fn drawn_objects(
    layer: &emit::ModLayer,
    base_files: &BTreeMap<String, Vec<u8>>,
    map_file: &str,
) -> Result<Vec<DrawnObject>, BuildError> {
    let vfs = crate::verify::mount(layer, base_files)?;
    let catalog = LocalPrototypeCatalog::for_game(&vfs, GameProfile::Fallout2);
    let mut art = ArtCatalog::load(&vfs).map_err(|e| BuildError::verify("art lists", e))?;
    art.register(&layer.manifest().art)
        .map_err(|e| BuildError::verify(MANIFEST, e))?;
    let path = format!("maps/{map_file}");
    let bytes = layer
        .files()
        .get(&path)
        .ok_or_else(|| BuildError::verify(&path, "missing"))?;
    let map = MapFile::parse_for(bytes, &catalog, GameProfile::Fallout2)
        .map_err(|e| BuildError::verify(&path, e))?;
    let grid = HexGrid::default();
    let mut frms: BTreeMap<String, Option<FrmArchive>> = BTreeMap::new();
    let mut out = Vec::new();
    for (e, objects) in map.objects.elevations.iter().enumerate() {
        for o in objects {
            let Some(hex) = o.hex else { continue };
            let sprite = art.path(Fid(o.art_id)).ok().and_then(|p| {
                let frm = frms
                    .entry(p.clone())
                    .or_insert_with(|| vfs.read(&p).ok().and_then(|b| FrmArchive::parse(&b).ok()))
                    .as_ref()?;
                let dir = usize::from(o.orientation);
                let frame = frm.frame(dir, o.frame).or_else(|| frm.frame(dir, 0))?;
                let shift = frm.shifts.get(dir).copied().unwrap_or([0, 0]);
                let centre = grid.hex_center(hex).ok()?;
                let x = centre[0] + i64::from(shift[0]) + i64::from(o.displacement[0]);
                let bottom = centre[1] + i64::from(shift[1]) + i64::from(o.displacement[1]);
                Some(DrawnSprite {
                    left: x - i64::from(frame.width / 2),
                    top: bottom - i64::from(frame.height) + 1,
                    width: u32::from(frame.width),
                    height: u32::from(frame.height),
                    mask: frame.pixels().iter().map(|p| *p != 0).collect(),
                })
            });
            out.push(DrawnObject {
                id: o.id,
                pid: o.pid,
                elevation: e as u8,
                hex,
                flags: o.flags.0,
                art_id: o.art_id,
                sprite,
            });
        }
    }
    Ok(out)
}
