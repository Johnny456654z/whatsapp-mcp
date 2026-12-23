// Turns assets/whatsapp.png into the exe icon (all Windows sizes) and into
// ready-to-use RGBA pixels that src/icon.rs embeds for the window.

use std::io::Write;
use std::path::{Path, PathBuf};

const LOGO: &str = "assets/whatsapp.png";

/// The logo as a square RGBA image (padded to square, centred).
fn load_square() -> (Vec<u8>, u32) {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(LOGO).expect("open logo")));
    let mut reader = decoder.read_info().expect("read png");
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).expect("decode png");
    assert_eq!(info.color_type, png::ColorType::Rgba, "logo must be RGBA");
    assert_eq!(info.bit_depth, png::BitDepth::Eight, "logo must be 8-bit");
    let (w, h) = (info.width, info.height);
    let n = w.max(h);
    let (ox, oy) = ((n - w) / 2, (n - h) / 2);
    let mut sq = vec![0u8; (n * n * 4) as usize];
    for y in 0..h {
        let src = y as usize * info.line_size;
        let dst = (((y + oy) * n + ox) * 4) as usize;
        sq[dst..dst + (w * 4) as usize].copy_from_slice(&buf[src..src + (w * 4) as usize]);
    }
    (sq, n)
}

/// Area-average downscale with premultiplied alpha (no dark fringes).
fn resize(src: &[u8], n: u32, size: u32) -> Vec<u8> {
    let mut out = vec![0u8; (size * size * 4) as usize];
    let scale = n as f64 / size as f64;
    for y in 0..size {
        for x in 0..size {
            let (x0, x1) = (x as f64 * scale, (x + 1) as f64 * scale);
            let (y0, y1) = (y as f64 * scale, (y + 1) as f64 * scale);
            let mut acc = [0f64; 4];
            let mut area = 0.0;
            let mut sy = y0.floor() as u32;
            while (sy as f64) < y1 && sy < n {
                let wy = (y1.min(sy as f64 + 1.0) - y0.max(sy as f64)).max(0.0);
                let mut sx = x0.floor() as u32;
                while (sx as f64) < x1 && sx < n {
                    let wx = (x1.min(sx as f64 + 1.0) - x0.max(sx as f64)).max(0.0);
                    let wgt = wx * wy;
                    let i = ((sy * n + sx) * 4) as usize;
                    let a = src[i + 3] as f64 / 255.0;
                    acc[0] += src[i] as f64 * a * wgt;
                    acc[1] += src[i + 1] as f64 * a * wgt;
                    acc[2] += src[i + 2] as f64 * a * wgt;
                    acc[3] += a * wgt;
                    area += wgt;
                    sx += 1;
                }
                sy += 1;
            }
            let o = ((y * size + x) * 4) as usize;
            if acc[3] > 0.0 {
                out[o] = (acc[0] / acc[3]).round().min(255.0) as u8;
                out[o + 1] = (acc[1] / acc[3]).round().min(255.0) as u8;
                out[o + 2] = (acc[2] / acc[3]).round().min(255.0) as u8;
                out[o + 3] = (acc[3] / area * 255.0).round().min(255.0) as u8;
            }
        }
    }
    out
}

fn write_ico(path: &Path, src: &[u8], n: u32) -> std::io::Result<()> {
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 96, 128, 256];
    let images: Vec<Vec<u8>> = sizes.iter().map(|&s| dib(&resize(src, n, s), s)).collect();
    let mut f = std::fs::File::create(path)?;
    f.write_all(&[0, 0, 1, 0])?;
    f.write_all(&(sizes.len() as u16).to_le_bytes())?;
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (s, img) in sizes.iter().zip(&images) {
        let dim = if *s >= 256 { 0 } else { *s as u8 };
        f.write_all(&[dim, dim, 0, 0])?;
        f.write_all(&1u16.to_le_bytes())?; // planes
        f.write_all(&32u16.to_le_bytes())?; // bits per pixel
        f.write_all(&(img.len() as u32).to_le_bytes())?;
        f.write_all(&offset.to_le_bytes())?;
        offset += img.len() as u32;
    }
    for img in &images {
        f.write_all(img)?;
    }
    Ok(())
}

/// BITMAPINFOHEADER + bottom-up BGRA pixels + empty AND mask.
fn dib(rgba: &[u8], size: u32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(size as i32).to_le_bytes());
    out.extend_from_slice(&((size * 2) as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0u8; 24]);
    for y in (0..size).rev() {
        for x in 0..size {
            let i = ((y * size + x) * 4) as usize;
            out.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
        }
    }
    let mask_row = size.div_ceil(32) * 4;
    out.extend(std::iter::repeat_n(0u8, (mask_row * size) as usize));
    out
}

fn main() {
    println!("cargo:rerun-if-changed={LOGO}");
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let (sq, n) = load_square();

    // Pixels for the window: the big button and the title-bar icon.
    std::fs::write(out.join("logo_512.rgba"), resize(&sq, n, 512)).unwrap();
    std::fs::write(out.join("logo_64.rgba"), resize(&sq, n, 64)).unwrap();
    // The tray icon.
    std::fs::write(out.join("logo_32.rgba"), resize(&sq, n, 32)).unwrap();

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let ico = out.join("app.ico");
    write_ico(&ico, &sq, n).expect("write icon");
    let mut res = winresource::WindowsResource::new();
    res.set_icon(ico.to_str().unwrap())
        .set("ProductName", "WhatsApp MCP")
        .set("FileDescription", "WhatsApp MCP")
        .set("LegalCopyright", "");
    res.compile().expect("embed resources");
}
