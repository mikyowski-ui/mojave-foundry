//! The town map screen's art and labels (SPEC-019 §3.13, SPEC-014 §3.40).
//!
//! - [`label_width`]: a marker label's width in the label font, font 101,
//!   which is `font1.aaf` at the asset root (SPEC-002 §1: `.aaf` fonts
//!   `font0.aaf` to `font4.aaf` are font numbers 100 to 104). The engine
//!   cuts a label at [`LABEL_CUT`] pixels, so [`label_fits`] says whether
//!   one shows whole.
//! - [`town_picture_frm`]: the town picture, a single-frame interface FRM
//!   of 453 by 444 (the retail pictures' size) with the 450 by 442 image
//!   at the hole's place, columns 2 to 451 and rows 1 to 442: the engine
//!   copies the picture to (20, 20) and shows it through the frame's hole
//!   at (22, 21), so exactly that part is seen.
//! - [`add_town_picture`]: the picture as `art/intrface/twn<code>.frm`,
//!   registered with `[[art]]` in the interface category at the first free
//!   row at or above the base `intrface.lst`'s row count ([`list_rows`],
//!   the engine's own count).

use crate::frm::{FrmDirection, FrmFrameSpec, FrmSpec, write_frm};
use crate::{EmitError, ModLayer};
use vault_formats::{Font, LstKind, LstTable};

/// Font 101's file, at the asset root.
pub const LABEL_FONT_FILE: &str = "font1.aaf";
/// The width at which a marker label is cut.
pub const LABEL_CUT: u32 = 164;
/// The town picture FRM's size.
pub const PICTURE_SIZE: [u32; 2] = [453, 444];
/// The part of the picture the screen shows: origin and size.
pub const VISIBLE_ORIGIN: [u32; 2] = [2, 1];
pub const VISIBLE_SIZE: [u32; 2] = [450, 442];
/// The interface art category (`art/intrface/`).
pub const INTERFACE_CATEGORY: u8 = 6;
/// The interface art list.
pub const INTERFACE_LIST: &str = "art/intrface/intrface.lst";

/// The width in pixels of `text` drawn in the `.aaf` font `font` (the
/// bytes of [`LABEL_FONT_FILE`] for a town map label), as the engine
/// measures it: the sum of each byte's advance, its glyph width (the space
/// width for a space) plus the letter spacing.
pub fn label_width(font: &[u8], text: &str) -> Result<u32, EmitError> {
    let font = Font::parse_aaf(font)?;
    let width = font.text_width(text.as_bytes(), false);
    u32::try_from(width).map_err(|_| EmitError::Image(format!("label {text:?} is too wide")))
}

/// Whether `text` shows whole on a town map marker (at most
/// [`LABEL_CUT`] pixels wide in `font`).
pub fn label_fits(font: &[u8], text: &str) -> Result<bool, EmitError> {
    Ok(label_width(font, text)? <= LABEL_CUT)
}

/// The picture's list name for a town code of 1 to 5 lowercase ASCII
/// letters or digits: `twn<code>.frm`, 12 bytes at most.
pub fn town_picture_name(code: &str) -> Result<String, EmitError> {
    let ok = (1..=5).contains(&code.len())
        && code
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    if !ok {
        return Err(EmitError::Art(format!(
            "town code {code:?} is not 1 to 5 lowercase letters or digits"
        )));
    }
    Ok(format!("twn{code}.frm"))
}

/// The town picture FRM: `image` (450 by 442 palette indices, row-major)
/// placed at [`VISIBLE_ORIGIN`] in a [`PICTURE_SIZE`] frame filled with
/// `fill`; one direction, one frame, no shift, no displacement.
pub fn town_picture_frm(image: &[u8], fill: u8) -> Result<Vec<u8>, EmitError> {
    let [vw, vh] = VISIBLE_SIZE.map(|v| v as usize);
    if image.len() != vw * vh {
        return Err(EmitError::Image(format!(
            "a town picture is {vw} by {vh} ({} pixels), not {} pixels",
            vw * vh,
            image.len()
        )));
    }
    let [pw, ph] = PICTURE_SIZE.map(|v| v as usize);
    let [ox, oy] = VISIBLE_ORIGIN.map(|v| v as usize);
    let mut pixels = vec![fill; pw * ph];
    for y in 0..vh {
        let at = (oy + y) * pw + ox;
        pixels[at..at + vw].copy_from_slice(&image[y * vw..(y + 1) * vw]);
    }
    write_frm(&FrmSpec {
        fps: 0,
        action_frame: 0,
        directions: vec![FrmDirection {
            shift: [0, 0],
            frames: vec![FrmFrameSpec {
                width: pw as u16,
                height: ph as u16,
                displacement: [0, 0],
                pixels,
            }],
        }],
    })
}

/// The rows of an art list as the engine counts them (`LstTable`, art
/// rules): an unterminated last line is a row, a final line end starts
/// none.
pub fn list_rows(list: &[u8]) -> Result<usize, EmitError> {
    Ok(LstTable::parse(list, LstKind::Art)?.entries().len())
}

/// A registered town picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TownPicture {
    /// The list name, `twn<code>.frm`.
    pub file: String,
    /// Its layer path, under `art/intrface/`.
    pub path: String,
    /// Its interface row: `townmap_art_idx` in `city.txt`.
    pub row: u32,
}

/// Add the town picture of `image` ([`town_picture_frm`]) to `layer` as
/// `art/intrface/twn<code>.frm` and register it at the first interface row
/// at or above `base_list`'s row count (the base game's
/// `art/intrface/intrface.lst`) that the layer has not registered. Refused:
/// a bad code or image, a name the base list or the layer already has, and
/// a layer that ships its own interface list (the row would then need to be
/// past that list; replace the list or drop it).
pub fn add_town_picture(
    layer: &mut ModLayer,
    base_list: &[u8],
    code: &str,
    image: &[u8],
    fill: u8,
) -> Result<TownPicture, EmitError> {
    let file = town_picture_name(code)?;
    let path = format!("art/intrface/{file}");
    if layer.files().contains_key(INTERFACE_LIST) {
        return Err(EmitError::Art(format!(
            "the layer ships its own {INTERFACE_LIST}; register the picture against that list"
        )));
    }
    let table = LstTable::parse(base_list, LstKind::Art)?;
    let taken_name = table.entries().iter().any(|entry| {
        entry
            .name
            .as_deref()
            .is_some_and(|n| n.eq_ignore_ascii_case(file.as_bytes()))
    });
    if taken_name || layer.files().contains_key(&path) {
        return Err(EmitError::Art(format!(
            "{file} is already in the base interface list or the layer"
        )));
    }
    let base_rows = table.entries().len() as u32;
    let used: std::collections::BTreeSet<u32> = layer
        .manifest()
        .art
        .iter()
        .filter(|r| r.category == INTERFACE_CATEGORY)
        .map(|r| r.index)
        .collect();
    let row = (base_rows..)
        .find(|r| !used.contains(r))
        .ok_or_else(|| EmitError::Art("no free interface row".into()))?;
    let frm = town_picture_frm(image, fill)?;
    layer.insert(&path, frm)?;
    layer.register_art(INTERFACE_CATEGORY, &file, row)?;
    Ok(TownPicture { file, path, row })
}

#[cfg(test)]
mod tests {
    use super::*;
    use vault_formats::FrmArchive;

    /// A synthetic `.aaf`: height 9, spacing 1, space width 4; glyph `A`
    /// 5 wide, `i` 2 wide, everything else 0 wide.
    fn font() -> Vec<u8> {
        let mut out = b"AAFF".to_vec();
        for v in [9i16, 1, 4, 1] {
            out.extend_from_slice(&v.to_be_bytes());
        }
        let mut pixels = Vec::new();
        for code in 0..=255u8 {
            let (w, h) = match code {
                b'A' => (5i16, 9i16),
                b'i' => (2, 7),
                _ => (0, 0),
            };
            out.extend_from_slice(&w.to_be_bytes());
            out.extend_from_slice(&h.to_be_bytes());
            out.extend_from_slice(&(pixels.len() as i32).to_be_bytes());
            pixels.extend(std::iter::repeat_n(3u8, (w * h) as usize));
        }
        out.extend_from_slice(&pixels);
        out
    }

    #[test]
    fn label_width_sums_advances_with_the_space_width() {
        let f = font();
        assert_eq!(label_width(&f, "").unwrap(), 0);
        assert_eq!(label_width(&f, "A").unwrap(), 6);
        assert_eq!(label_width(&f, "A i").unwrap(), 6 + 5 + 3);
        // A zero-width glyph still advances by the spacing.
        assert_eq!(label_width(&f, "zz").unwrap(), 2);
        // 27 times `A` is 162 wide and fits; 28 is 168 and is cut.
        assert!(label_fits(&f, &"A".repeat(27)).unwrap());
        assert!(!label_fits(&f, &"A".repeat(28)).unwrap());
        assert!(label_width(b"AAFX", "A").is_err());
    }

    #[test]
    fn the_picture_is_placed_at_the_hole_and_reads_back() {
        let [vw, vh] = VISIBLE_SIZE.map(|v| v as usize);
        let image: Vec<u8> = (0..vw * vh).map(|i| (i % 200) as u8 + 1).collect();
        let bytes = town_picture_frm(&image, 0).unwrap();
        let frm = FrmArchive::parse(&bytes).unwrap();
        let frame = frm.frame(0, 0).unwrap();
        assert_eq!((frame.width, frame.height), (453, 444));
        let pixels = frame.pixels();
        assert_eq!(pixels[0], 0);
        assert_eq!(pixels[453 + 1], 0, "column 1 is outside the hole");
        assert_eq!(pixels[453 + 2], image[0]);
        assert_eq!(pixels[442 * 453 + 451], image[vw * vh - 1]);
        assert_eq!(pixels[443 * 453 + 451], 0, "row 443 is outside the hole");
        assert!(town_picture_frm(&image[1..], 0).is_err());
    }

    #[test]
    fn row_counts_follow_the_engine_list_rules() {
        assert_eq!(list_rows(b"").unwrap(), 0);
        assert_eq!(list_rows(b"a.frm\nb.frm\nc.frm").unwrap(), 3);
        assert_eq!(list_rows(b"a.frm\nb.frm\nc.frm\n").unwrap(), 3);
        assert_eq!(list_rows(b"a.frm\r\nb.frm\r\n").unwrap(), 2);
    }

    #[test]
    fn the_picture_takes_the_first_free_row_past_the_base_list() {
        let [vw, vh] = VISIBLE_SIZE.map(|v| v as usize);
        let image = vec![7u8; vw * vh];
        // The last base line is unterminated: still a row.
        let base = b"iface000.frm\niface001.frm\ntwnold.frm";
        let mut layer = ModLayer::new("hub-test", "Hub test", "1").unwrap();
        // Another tool already took row 3.
        layer
            .insert(
                "art/intrface/other.frm",
                town_picture_frm(&image, 0).unwrap(),
            )
            .unwrap();
        layer
            .register_art(INTERFACE_CATEGORY, "other.frm", 3)
            .unwrap();
        let picture = add_town_picture(&mut layer, base, "hubt", &image, 0).unwrap();
        assert_eq!(picture.file, "twnhubt.frm");
        assert_eq!(picture.path, "art/intrface/twnhubt.frm");
        assert_eq!(picture.row, 4);
        assert!(
            layer
                .manifest()
                .art
                .iter()
                .any(|r| r.category == 6 && r.index == 4 && r.file == "twnhubt.frm")
        );
        assert!(add_town_picture(&mut layer, base, "old", &image, 0).is_err());
        assert!(add_town_picture(&mut layer, base, "hubt", &image, 0).is_err());
        assert!(town_picture_name("toolong").is_err());
        assert!(town_picture_name("Up").is_err());
        assert_eq!(town_picture_name("mgtn5").unwrap().len(), 12);
        assert_eq!(vault_formats::fid::ART_DIRECTORIES[6], "intrface");
    }
}
