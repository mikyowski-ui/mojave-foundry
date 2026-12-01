//! Crops a PNG and enlarges it, to inspect real previews.
//!
//! ```text
//! cargo run --release -p map-slicer --example png_crop -- in.png out.png x y width height [scale]
//! ```

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let n = |i: usize| a[i].parse::<i64>().expect("number");
    let image = foundry_gallery::decode_png(&std::fs::read(&a[0]).expect("read")).expect("png");
    let (x0, y0, w, h) = (n(2), n(3), n(4), n(5));
    let scale = a.get(6).map_or(1, |s| s.parse::<i64>().expect("scale"));
    let (iw, ih) = (i64::from(image.width), i64::from(image.height));
    let mut out = vec![0u8; (w * h * scale * scale * 4) as usize];
    for y in 0..h * scale {
        for x in 0..w * scale {
            let (sx, sy) = (x0 + x / scale, y0 + y / scale);
            if sx < 0 || sy < 0 || sx >= iw || sy >= ih {
                continue;
            }
            let s = ((sy * iw + sx) * 4) as usize;
            let d = ((y * w * scale + x) * 4) as usize;
            out[d..d + 4].copy_from_slice(&image.rgba[s..s + 4]);
        }
    }
    let png =
        foundry_gallery::encode_png(&out, (w * scale) as u32, (h * scale) as u32).expect("png");
    std::fs::write(&a[1], png).expect("write");
}
