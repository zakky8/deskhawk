//! Pixel work that needs no operating system: colour names, the main
//! colours of an image, scaling down and PNG encoding. Unit-tested without a
//! desktop.

use deskhawk_core::{ColorShare, Error, Result};

/// A plain name for a colour: black, white, grey, red, orange, yellow,
/// green, teal, blue, purple, pink or brown, with `dark` and `light`
/// variants (black and white have none).
pub fn color_name(r: u8, g: u8, b: u8) -> String {
    let (rf, gf, bf) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let chroma = max - min;
    let light = (max + min) / 2.0;

    if light < 0.07 {
        return "black".to_string();
    }
    if light > 0.96 {
        return "white".to_string();
    }

    // Too little colour to name a hue.
    let saturation_hsv = if max > 0.0 { chroma / max } else { 0.0 };
    if chroma < 0.10 || saturation_hsv < 0.10 {
        return if light < 0.14 {
            "black"
        } else if light < 0.36 {
            "dark grey"
        } else if light < 0.70 {
            "grey"
        } else if light < 0.92 {
            "light grey"
        } else {
            "white"
        }
        .to_string();
    }

    let hue = {
        let h = if max == rf {
            60.0 * (((gf - bf) / chroma) % 6.0)
        } else if max == gf {
            60.0 * (((bf - rf) / chroma) + 2.0)
        } else {
            60.0 * (((rf - gf) / chroma) + 4.0)
        };
        if h < 0.0 {
            h + 360.0
        } else {
            h
        }
    };
    let saturation_hsl = chroma / (1.0 - (2.0 * light - 1.0).abs()).max(1e-6);

    // Brown is dark or dull orange.
    if (10.0..50.0).contains(&hue) {
        if light < 0.20 {
            return "dark brown".to_string();
        }
        if light < 0.42 {
            return "brown".to_string();
        }
        if light < 0.78 && saturation_hsl < 0.50 {
            return "light brown".to_string();
        }
    }
    // Pink is light red.
    if !(15.0..345.0).contains(&hue) && light > 0.70 {
        return if light > 0.90 { "light pink" } else { "pink" }.to_string();
    }

    let base = if !(15.0..345.0).contains(&hue) {
        "red"
    } else if hue < 45.0 {
        "orange"
    } else if hue < 70.0 {
        "yellow"
    } else if hue < 165.0 {
        "green"
    } else if hue < 190.0 {
        "teal"
    } else if hue < 260.0 {
        "blue"
    } else if hue < 320.0 {
        "purple"
    } else {
        "pink"
    };
    if light < 0.25 {
        format!("dark {base}")
    } else if light > 0.72 {
        format!("light {base}")
    } else {
        base.to_string()
    }
}

/// The `limit` largest colours of an RGB image (3 bytes per pixel), largest
/// share first. Colours are grouped by their top 4 bits per channel; the hex
/// code of a group is the average of the pixels in it.
pub fn main_colors(rgb: &[u8], limit: usize) -> Vec<ColorShare> {
    let pixels = rgb.len() / 3;
    if pixels == 0 || limit == 0 {
        return Vec::new();
    }
    // Per bucket: count and channel sums.
    let mut buckets = vec![[0u64; 4]; 4096];
    for px in rgb.chunks_exact(3) {
        let key =
            ((px[0] as usize >> 4) << 8) | ((px[1] as usize >> 4) << 4) | (px[2] as usize >> 4);
        let b = &mut buckets[key];
        b[0] += 1;
        b[1] += px[0] as u64;
        b[2] += px[1] as u64;
        b[3] += px[2] as u64;
    }
    let mut used: Vec<&[u64; 4]> = buckets.iter().filter(|b| b[0] > 0).collect();
    used.sort_by(|a, b| b[0].cmp(&a[0]));
    used.into_iter()
        .take(limit)
        .map(|b| {
            let (r, g, bl) = (
                (b[1] / b[0]) as u8,
                (b[2] / b[0]) as u8,
                (b[3] / b[0]) as u8,
            );
            ColorShare {
                hex: format!("#{r:02X}{g:02X}{bl:02X}"),
                name: color_name(r, g, bl),
                share: b[0] as f32 / pixels as f32,
            }
        })
        .collect()
}

/// The size an image gets when its longest side is cut down to `max_px`.
/// Never scales up and never returns a zero side.
pub fn scaled_size(width: u32, height: u32, max_px: u32) -> (u32, u32) {
    let longest = width.max(height);
    if longest <= max_px || max_px == 0 {
        return (width, height);
    }
    let scale = max_px as f64 / longest as f64;
    let w = ((width as f64 * scale).round() as u32).clamp(1, max_px);
    let h = ((height as f64 * scale).round() as u32).clamp(1, max_px);
    (w, h)
}

/// Scale an RGB image down by averaging the source pixels under each
/// output pixel. Returns the input unchanged when the sizes are equal.
pub fn downscale(rgb: &[u8], width: u32, height: u32, out_w: u32, out_h: u32) -> Vec<u8> {
    if (out_w == width && out_h == height) || width == 0 || height == 0 || out_w == 0 || out_h == 0
    {
        return rgb.to_vec();
    }
    let (w, h, ow, oh) = (
        width as usize,
        height as usize,
        out_w as usize,
        out_h as usize,
    );
    let mut out = vec![0u8; ow * oh * 3];
    // Column sums of each band of source rows, then box sums across columns.
    let x_edges: Vec<usize> = (0..=ow).map(|x| x * w / ow).collect();
    let mut sums = vec![[0u32; 3]; w];
    for oy in 0..oh {
        let y0 = oy * h / oh;
        let y1 = ((oy + 1) * h / oh).max(y0 + 1).min(h);
        for s in sums.iter_mut() {
            *s = [0; 3];
        }
        for y in y0..y1 {
            let row = &rgb[y * w * 3..(y + 1) * w * 3];
            for (s, px) in sums.iter_mut().zip(row.chunks_exact(3)) {
                s[0] += px[0] as u32;
                s[1] += px[1] as u32;
                s[2] += px[2] as u32;
            }
        }
        let rows = (y1 - y0) as u32;
        for ox in 0..ow {
            let x0 = x_edges[ox];
            let x1 = x_edges[ox + 1].max(x0 + 1).min(w);
            let mut acc = [0u32; 3];
            for s in &sums[x0..x1] {
                acc[0] += s[0];
                acc[1] += s[1];
                acc[2] += s[2];
            }
            let n = rows * (x1 - x0) as u32;
            let o = (oy * ow + ox) * 3;
            out[o] = ((acc[0] + n / 2) / n) as u8;
            out[o + 1] = ((acc[1] + n / 2) / n) as u8;
            out[o + 2] = ((acc[2] + n / 2) / n) as u8;
        }
    }
    out
}

/// Encode an RGB image as a PNG.
pub fn encode_png(rgb: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    if width == 0 || height == 0 || rgb.len() != width as usize * height as usize * 3 {
        return Err(Error::invalid("image size does not match its pixels"));
    }
    let mut out = Vec::with_capacity(rgb.len() / 4 + 256);
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder
            .write_header()
            .map_err(|e| Error::os(format!("png header: {e}")))?;
        writer
            .write_image_data(rgb)
            .map_err(|e| Error::os(format!("png data: {e}")))?;
        writer
            .finish()
            .map_err(|e| Error::os(format!("png end: {e}")))?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_colours_get_plain_names() {
        for (rgb, name) in [
            ((0, 0, 0), "black"),
            ((255, 255, 255), "white"),
            ((128, 128, 128), "grey"),
            ((255, 0, 0), "red"),
            ((255, 165, 0), "orange"),
            ((255, 255, 0), "yellow"),
            ((0, 128, 0), "green"),
            ((0, 200, 0), "green"),
            ((0, 128, 128), "teal"),
            ((0, 0, 255), "blue"),
            ((0, 120, 215), "blue"),
            ((128, 0, 128), "purple"),
            ((255, 105, 180), "pink"),
            ((139, 69, 19), "brown"),
        ] {
            assert_eq!(color_name(rgb.0, rgb.1, rgb.2), name, "{rgb:?}");
        }
    }

    #[test]
    fn dark_and_light_variants() {
        for (rgb, name) in [
            ((64, 64, 64), "dark grey"),
            ((211, 211, 211), "light grey"),
            ((243, 243, 243), "white"),
            ((20, 20, 20), "black"),
            ((0, 0, 100), "dark blue"),
            ((173, 216, 230), "light blue"),
            ((0, 100, 0), "dark green"),
            ((144, 238, 144), "light green"),
            ((100, 0, 0), "dark red"),
            ((255, 192, 203), "pink"),
            ((255, 228, 232), "light pink"),
            ((255, 255, 160), "light yellow"),
            ((60, 0, 60), "dark purple"),
            ((45, 22, 5), "dark brown"),
            ((210, 180, 140), "light brown"),
            ((255, 200, 120), "light orange"),
            ((0, 60, 60), "dark teal"),
        ] {
            assert_eq!(color_name(rgb.0, rgb.1, rgb.2), name, "{rgb:?}");
        }
    }

    #[test]
    fn every_colour_gets_a_name_from_the_list() {
        let bases = [
            "black", "white", "grey", "red", "orange", "yellow", "green", "teal", "blue", "purple",
            "pink", "brown",
        ];
        for r in (0..=255u16).step_by(17) {
            for g in (0..=255u16).step_by(17) {
                for b in (0..=255u16).step_by(17) {
                    let name = color_name(r as u8, g as u8, b as u8);
                    let base = name
                        .strip_prefix("dark ")
                        .or_else(|| name.strip_prefix("light "))
                        .unwrap_or(&name);
                    assert!(bases.contains(&base), "{name} for {r},{g},{b}");
                    assert!(
                        name != "dark black"
                            && name != "light white"
                            && name != "dark white"
                            && name != "light black"
                    );
                }
            }
        }
    }

    #[test]
    fn main_colors_are_ordered_by_share() {
        // 6 white, 3 red, 1 blue.
        let mut rgb = Vec::new();
        for _ in 0..6 {
            rgb.extend_from_slice(&[255, 255, 255]);
        }
        for _ in 0..3 {
            rgb.extend_from_slice(&[250, 0, 0]);
        }
        rgb.extend_from_slice(&[0, 0, 255]);
        let colors = main_colors(&rgb, 5);
        assert_eq!(colors.len(), 3);
        assert_eq!(
            (colors[0].hex.as_str(), colors[0].name.as_str()),
            ("#FFFFFF", "white")
        );
        assert!((colors[0].share - 0.6).abs() < 1e-6);
        assert_eq!(
            (colors[1].hex.as_str(), colors[1].name.as_str()),
            ("#FA0000", "red")
        );
        assert!((colors[1].share - 0.3).abs() < 1e-6);
        assert_eq!(colors[2].name, "blue");
        assert_eq!(main_colors(&rgb, 2).len(), 2);
        assert!(main_colors(&[], 5).is_empty());
    }

    #[test]
    fn near_colours_share_a_group_and_report_their_average() {
        let rgb = [16, 32, 48, 18, 34, 50, 20, 36, 52];
        let colors = main_colors(&rgb, 5);
        assert_eq!(colors.len(), 1);
        assert_eq!(colors[0].hex, "#122232");
        assert!((colors[0].share - 1.0).abs() < 1e-6);
    }

    #[test]
    fn scaled_size_keeps_the_shape_and_never_grows() {
        assert_eq!(scaled_size(2560, 1440, 1024), (1024, 576));
        assert_eq!(scaled_size(1440, 2560, 1024), (576, 1024));
        assert_eq!(scaled_size(800, 600, 1024), (800, 600));
        assert_eq!(scaled_size(5000, 2, 100), (100, 1));
        assert_eq!(scaled_size(10, 10, 0), (10, 10));
    }

    #[test]
    fn downscale_averages_blocks() {
        // 4x2: left half black, right half white.
        let mut rgb = Vec::new();
        for _ in 0..2 {
            rgb.extend_from_slice(&[0, 0, 0, 0, 0, 0, 255, 255, 255, 255, 255, 255]);
        }
        let out = downscale(&rgb, 4, 2, 2, 1);
        assert_eq!(out, [0, 0, 0, 255, 255, 255]);
        let out = downscale(&rgb, 4, 2, 1, 1);
        assert_eq!(out, [128, 128, 128]);
        assert_eq!(downscale(&rgb, 4, 2, 4, 2), rgb);
    }

    #[test]
    fn downscale_handles_sizes_that_do_not_divide() {
        let (w, h) = (7u32, 5u32);
        let rgb: Vec<u8> = (0..w * h * 3).map(|i| (i % 251) as u8).collect();
        let out = downscale(&rgb, w, h, 3, 2);
        assert_eq!(out.len(), 3 * 2 * 3);
    }

    #[test]
    fn png_round_trip() {
        let (w, h) = (5u32, 3u32);
        let rgb: Vec<u8> = (0..w * h * 3).map(|i| (i * 7 % 256) as u8).collect();
        let png_bytes = encode_png(&rgb, w, h).unwrap();
        assert_eq!(&png_bytes[..8], b"\x89PNG\r\n\x1a\n");
        let decoder = png::Decoder::new(std::io::Cursor::new(&png_bytes));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0u8; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (w, h));
        assert_eq!(&buf[..info.buffer_size()], &rgb[..]);
        assert!(encode_png(&rgb, w, h + 1).is_err());
    }
}
