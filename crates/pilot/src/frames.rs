//! Frames for the model: decode the engine's PNG, fit it to the configured
//! limit, encode it in a format the provider takes, and tell two identical
//! frames apart by a hash so the second is never sent.

use std::io::Cursor;

use crate::backend::FrameFormat;

/// The smallest and largest "longest side" a frame may be given.
pub const MIN_FRAME_PX: u32 = 16;
pub const MAX_FRAME_PX: u32 = 4096;

/// An 8-bit RGB picture, rows top to bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rgb {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// A frame ready to send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncodedFrame {
    pub mime: &'static str,
    pub data: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// FNV-1a, 64 bits. Not for security: only to notice that the screen did not
/// change between two captures.
pub fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Decode a PNG to 8-bit RGB. Alpha is dropped; grey becomes RGB.
pub fn decode_png(png_bytes: &[u8]) -> Result<Rgb, String> {
    let mut decoder = png::Decoder::new(Cursor::new(png_bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder
        .read_info()
        .map_err(|e| format!("frame is not a readable PNG: {e}"))?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| "frame is too large to decode".to_string())?;
    let mut buf = vec![0u8; size];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("frame PNG is damaged: {e}"))?;
    let (w, h) = (info.width, info.height);
    let pixels = (w as usize) * (h as usize);
    let src = &buf[..info.buffer_size()];
    let channels = match info.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => {
            return Err("frame PNG kept its palette after expansion".to_string())
        }
    };
    if src.len() < pixels * channels {
        return Err("frame PNG is shorter than its header says".to_string());
    }
    let mut data = Vec::with_capacity(pixels * 3);
    for px in src.chunks_exact(channels).take(pixels) {
        match channels {
            1 | 2 => data.extend_from_slice(&[px[0], px[0], px[0]]),
            _ => data.extend_from_slice(&px[..3]),
        }
    }
    Ok(Rgb {
        width: w,
        height: h,
        data,
    })
}

/// The size a `width` x `height` picture gets so its longest side is at most
/// `max_px`. Never enlarges.
pub fn fit(width: u32, height: u32, max_px: u32) -> (u32, u32) {
    let max_px = max_px.clamp(MIN_FRAME_PX, MAX_FRAME_PX);
    let longest = width.max(height);
    if longest <= max_px || longest == 0 {
        return (width, height);
    }
    let w = ((u64::from(width) * u64::from(max_px)) / u64::from(longest)).max(1) as u32;
    let h = ((u64::from(height) * u64::from(max_px)) / u64::from(longest)).max(1) as u32;
    (w, h)
}

/// Shrink with a box filter: every target pixel is the mean of the source
/// pixels it covers.
pub fn scale_down(img: &Rgb, dw: u32, dh: u32) -> Rgb {
    if dw == img.width && dh == img.height {
        return img.clone();
    }
    let (sw, sh) = (img.width as usize, img.height as usize);
    let (dw_u, dh_u) = (dw.max(1) as usize, dh.max(1) as usize);
    let mut data = Vec::with_capacity(dw_u * dh_u * 3);
    for dy in 0..dh_u {
        let y0 = dy * sh / dh_u;
        let y1 = (((dy + 1) * sh) / dh_u).max(y0 + 1).min(sh);
        for dx in 0..dw_u {
            let x0 = dx * sw / dw_u;
            let x1 = (((dx + 1) * sw) / dw_u).max(x0 + 1).min(sw);
            let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
            for y in y0..y1 {
                let row = y * sw * 3;
                for x in x0..x1 {
                    let i = row + x * 3;
                    r += u64::from(img.data[i]);
                    g += u64::from(img.data[i + 1]);
                    b += u64::from(img.data[i + 2]);
                    n += 1;
                }
            }
            let n = n.max(1);
            data.extend_from_slice(&[(r / n) as u8, (g / n) as u8, (b / n) as u8]);
        }
    }
    Rgb {
        width: dw_u as u32,
        height: dh_u as u32,
        data,
    }
}

pub fn encode_jpeg(img: &Rgb, quality: u8) -> Result<Vec<u8>, String> {
    if img.width == 0 || img.height == 0 {
        return Err("an empty frame cannot be encoded".to_string());
    }
    if img.width > u32::from(u16::MAX) || img.height > u32::from(u16::MAX) {
        return Err("frame is too large for JPEG".to_string());
    }
    let mut out = Vec::with_capacity(img.data.len() / 8 + 1024);
    let encoder = jpeg_encoder::Encoder::new(&mut out, quality.clamp(1, 100));
    encoder
        .encode(
            &img.data,
            img.width as u16,
            img.height as u16,
            jpeg_encoder::ColorType::Rgb,
        )
        .map_err(|e| format!("JPEG encoding failed: {e}"))?;
    Ok(out)
}

pub fn encode_png(img: &Rgb) -> Result<Vec<u8>, String> {
    if img.width == 0 || img.height == 0 {
        return Err("an empty frame cannot be encoded".to_string());
    }
    let mut out = Vec::with_capacity(img.data.len() / 4 + 1024);
    {
        let mut encoder = png::Encoder::new(&mut out, img.width, img.height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|e| format!("PNG encoding failed: {e}"))?;
        writer
            .write_image_data(&img.data)
            .map_err(|e| format!("PNG encoding failed: {e}"))?;
    }
    Ok(out)
}

/// Turn the engine's PNG into a frame for the provider: at most `max_px` on
/// its longest side, in `format`.
pub fn prepare(
    png_bytes: &[u8],
    max_px: u32,
    format: FrameFormat,
    jpeg_quality: u8,
) -> Result<EncodedFrame, String> {
    let img = decode_png(png_bytes)?;
    let (w, h) = fit(img.width, img.height, max_px);
    if format == FrameFormat::Png && (w, h) == (img.width, img.height) {
        // Already a PNG of the right size: send the engine's bytes as they are.
        return Ok(EncodedFrame {
            mime: format.mime(),
            data: png_bytes.to_vec(),
            width: w,
            height: h,
        });
    }
    let scaled = scale_down(&img, w, h);
    let data = match format {
        FrameFormat::Jpeg => encode_jpeg(&scaled, jpeg_quality)?,
        FrameFormat::Png => encode_png(&scaled)?,
    };
    Ok(EncodedFrame {
        mime: format.mime(),
        data,
        width: scaled.width,
        height: scaled.height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checker(w: u32, h: u32) -> Rgb {
        let mut data = Vec::with_capacity((w * h * 3) as usize);
        for y in 0..h {
            for x in 0..w {
                if (x / 8 + y / 8) % 2 == 0 {
                    data.extend_from_slice(&[240, 240, 240]);
                } else {
                    data.extend_from_slice(&[20, 60, 200]);
                }
            }
        }
        Rgb {
            width: w,
            height: h,
            data,
        }
    }

    #[test]
    fn fit_keeps_small_pictures_and_shrinks_large_ones() {
        assert_eq!(fit(640, 480, 1024), (640, 480));
        assert_eq!(fit(1920, 1080, 960), (960, 540));
        assert_eq!(fit(1080, 1920, 960), (540, 960));
        assert_eq!(fit(4000, 10, 100), (100, 1));
        // the limit itself is clamped
        assert_eq!(fit(100, 100, 1), (16, 16));
    }

    #[test]
    fn png_round_trip() {
        let img = checker(64, 48);
        let png_bytes = encode_png(&img).unwrap();
        assert_eq!(&png_bytes[..8], b"\x89PNG\r\n\x1a\n");
        let back = decode_png(&png_bytes).unwrap();
        assert_eq!(back, img);
    }

    #[test]
    fn scale_down_averages() {
        // 2x2 of black/white becomes one mid-grey pixel
        let img = Rgb {
            width: 2,
            height: 2,
            data: vec![0, 0, 0, 255, 255, 255, 255, 255, 255, 0, 0, 0],
        };
        let small = scale_down(&img, 1, 1);
        assert_eq!(small.data, vec![127, 127, 127]);
        assert_eq!((small.width, small.height), (1, 1));
    }

    #[test]
    fn prepare_makes_a_jpeg_within_the_limit() {
        let png_bytes = encode_png(&checker(320, 200)).unwrap();
        let frame = prepare(&png_bytes, 160, FrameFormat::Jpeg, 70).unwrap();
        assert_eq!(frame.mime, "image/jpeg");
        assert_eq!((frame.width, frame.height), (160, 100));
        assert_eq!(&frame.data[..3], &[0xFF, 0xD8, 0xFF], "JPEG start marker");
        assert_eq!(
            &frame.data[frame.data.len() - 2..],
            &[0xFF, 0xD9],
            "JPEG end marker"
        );
    }

    #[test]
    fn prepare_passes_a_fitting_png_through() {
        let png_bytes = encode_png(&checker(64, 48)).unwrap();
        let frame = prepare(&png_bytes, 1024, FrameFormat::Png, 70).unwrap();
        assert_eq!(frame.mime, "image/png");
        assert_eq!(frame.data, png_bytes);
    }

    #[test]
    fn prepare_rejects_garbage() {
        assert!(prepare(b"not a png", 512, FrameFormat::Jpeg, 70).is_err());
        assert!(prepare(&[], 512, FrameFormat::Png, 70).is_err());
    }

    #[test]
    fn hash_tells_frames_apart() {
        let a = encode_png(&checker(32, 32)).unwrap();
        let mut other = checker(32, 32);
        other.data[0] ^= 1;
        let b = encode_png(&other).unwrap();
        assert_eq!(hash_bytes(&a), hash_bytes(&a.clone()));
        assert_ne!(hash_bytes(&a), hash_bytes(&b));
    }
}
