//! Reads `assets/sprites/sprites.json` and writes the table that
//! `src/pack.rs` includes. `build.rs` runs it, and the pack's tests run it on
//! packs with faults. What the fields mean is written in `assets/README.md`.

use std::fmt::Write;
use std::path::Path;

use serde_json::Value;

/// The largest side of a PNG file, in pixels. `src/pack.rs` reads no larger one.
const MOST_SIDE: f64 = 2048.0;

const STATES: [&str; 7] = [
    "idle", "acting", "waiting", "paused", "stopped", "error", "refused",
];
const THEMES: [&str; 2] = ["dark", "light"];
/// What text stands on. These are stretched and need to say how.
const GROUNDS: [&str; 3] = ["panel", "tag", "keycap"];

/// Every sprite the overlay asks for by name.
pub fn required() -> Vec<String> {
    let mut names: Vec<String> = [
        "brow-steel",
        "brow-black",
        "result-confirmed",
        "result-nochange",
        "result-unverified",
        "result-refused",
        "result-failed",
    ]
    .map(String::from)
    .to_vec();
    names.extend(STATES.map(|state| format!("mark-{state}")));
    for theme in THEMES {
        names.extend(GROUNDS.map(|ground| format!("{ground}-{theme}")));
        names.extend(["shadow", "pointer", "pointer-write"].map(|what| format!("{what}-{theme}")));
        names.extend(STATES.map(|state| format!("tray-{state}-{theme}")));
    }
    names
}

/// The table for the pack in a folder, or what is wrong with it. The message
/// names the sprite with its field, and the PNG file when it is about one.
pub fn table(folder: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(folder.join("sprites.json")).map_err(|e| e.to_string())?;
    let json: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    if json["version"] != 1 {
        return Err("\"version\" has to be 1".into());
    }
    let sprites = json["sprites"]
        .as_object()
        .ok_or("\"sprites\" has to be an object")?;
    if let Some(name) = required().iter().find(|name| !sprites.contains_key(*name)) {
        return Err(format!("\"sprites\" has no \"{name}\""));
    }
    let mut table = String::from("&[\n");
    for (name, sprite) in sprites {
        let wrong = |e| format!("sprite \"{name}\": {e}");
        if !sprite.is_object() {
            return Err(wrong("it has to be an object".to_string()));
        }
        table.push_str(&entry(folder, name, sprite, sprites).map_err(wrong)?);
    }
    table.push_str("]\n");
    Ok(table)
}

fn entry(
    folder: &Path,
    name: &str,
    sprite: &Value,
    sprites: &serde_json::Map<String, Value>,
) -> Result<String, String> {
    let mut out = format!("Entry {{ name: {name:?}, ");
    let size = numbers::<2>(sprite, "size")?.ok_or("\"size\" is missing")?;
    if size.contains(&0.0) {
        return Err("\"size\" has to be above 0".into());
    }
    let anchor = numbers::<2>(sprite, "anchor")?.ok_or("\"anchor\" is missing")?;
    let slice = numbers::<4>(sprite, "slice")?;
    let margin = numbers::<4>(sprite, "margin")?.unwrap_or_default();
    let padding = numbers::<4>(sprite, "padding")?;
    let is_ground = GROUNDS.iter().any(|ground| {
        THEMES
            .iter()
            .any(|theme| name == format!("{ground}-{theme}"))
    });
    if is_ground {
        for field in ["slice", "padding", "text"] {
            if sprite[field].is_null() {
                return Err(format!("{field:?} is missing"));
            }
        }
    }
    let _ = write!(
        out,
        "size: {size:?}, anchor: {anchor:?}, slice: {slice:?}, margin: {margin:?}, \
         padding: {padding:?}, "
    );

    let text = &sprite["text"];
    if text.is_null() {
        out.push_str("text: None, ");
    } else {
        out.push_str("text: Some(TextColors { ");
        for role in ["main", "quiet"] {
            let color = color(&text[role], 255.0).map_err(|e| format!("\"text\", {role:?} {e}"))?;
            let _ = write!(out, "{role}: {color}, ");
        }
        out.push_str("}), ");
    }

    out.push_str("shadows: &[");
    let shadows = &sprite["shadows"];
    if !shadows.is_null() {
        let all = shadows
            .as_array()
            .ok_or("\"shadows\" has to be a list of shadows")?;
        for shadow in all {
            out.push_str(&one_shadow(shadow).map_err(|e| format!("\"shadows\", {e}"))?);
        }
    }
    out.push_str("], frames: &[");
    let frames = &sprite["frames"];
    if !frames.is_null() {
        let names = "\"frames\" has to be a list of names";
        for frame in frames.as_array().ok_or(names)? {
            let frame = frame.as_str().ok_or(names)?;
            let other = sprites
                .get(frame)
                .ok_or_else(|| format!("\"frames\": there is no sprite {frame:?}"))?;
            for field in ["size", "anchor"] {
                if numbers::<2>(other, field)? != numbers::<2>(sprite, field)? {
                    return Err(format!("\"frames\": {frame:?} has another {field:?}"));
                }
            }
            let _ = write!(out, "{frame:?}, ");
        }
    }
    out.push_str("], files: &[");
    let files = sprite["files"]
        .as_object()
        .ok_or("\"files\" has to be an object from scale to file name")?;
    let mut by_scale = Vec::new();
    for (scale, file) in files {
        let number: f64 = scale
            .parse()
            .ok()
            .filter(|v: &f64| v.is_finite() && *v > 0.0)
            .ok_or_else(|| format!("\"files\": {scale:?} is not a scale"))?;
        let file = file.as_str().ok_or("\"files\" has to hold file names")?;
        if file.contains(['/', '\\', ':']) || file.starts_with('.') {
            return Err(format!("\"files\": {file:?} is not a plain file name"));
        }
        by_scale.push((number, file));
    }
    by_scale.sort_by(|a, b| a.0.total_cmp(&b.0));
    if by_scale.is_empty() {
        return Err("\"files\" is empty".into());
    }
    if by_scale.windows(2).any(|two| two[0].0 == two[1].0) {
        return Err("\"files\" has one scale twice".into());
    }
    for (scale, file) in by_scale {
        let path = folder.join(file);
        let is = png_size(&path).map_err(|e| format!("\"files\", scale {scale}: {file} {e}"))?;
        let want = size.map(|v| v * scale);
        // Half a pixel may be rounded up or down.
        let fits = |(is, want): (u32, &f64)| (f64::from(is) - want).abs() <= 0.5;
        if !is.into_iter().zip(&want).all(fits) || want.iter().any(|side| *side > MOST_SIDE) {
            return Err(format!(
                "\"files\", scale {scale}: {file} is {} by {} pixels and has to be {} by {} \
                 (\"size\" times the scale) and at most {MOST_SIDE} on a side",
                is[0], is[1], want[0], want[1]
            ));
        }
        let path = path.display().to_string();
        let _ = write!(out, "({scale:?}, include_bytes!({path:?})), ");
    }
    out.push_str("] },\n");
    Ok(out)
}

/// One shadow as the source of a value.
fn one_shadow(shadow: &Value) -> Result<String, String> {
    let number = |field: &str, low: f64, high: f64| {
        shadow[field]
            .as_f64()
            .filter(|v| (low..=high).contains(v))
            .ok_or_else(|| format!("{field:?} has to be a number from {low} to {high}"))
    };
    let drop = number("dy", -100.0, 100.0)?;
    let blur = number("blur", 0.0, 100.0)?;
    let spread = number("spread", -100.0, 100.0)?;
    let alpha = number("opacity", 0.0, 1.0)? * 255.0;
    let color = color(&shadow["color"], alpha).map_err(|e| format!("\"color\" {e}"))?;
    Ok(format!(
        "Shadow {{ drop: {drop:?}, blur: {blur:?}, spread: {spread:?}, color: {color} }}, "
    ))
}

/// The width and height in the header of a PNG file.
fn png_size(path: &Path) -> Result<[u32; 2], String> {
    if !path.is_file() {
        return Err("is missing".into());
    }
    let bytes = std::fs::read(path).map_err(|e| format!("cannot be read: {e}"))?;
    // The signature, then the first chunk: its length, its name, its fields.
    let fields = bytes
        .strip_prefix(b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR")
        .and_then(|rest| rest.first_chunk::<8>())
        .ok_or("is not a PNG file")?;
    let [a, b, c, d, e, f, g, h] = *fields;
    Ok([
        u32::from_be_bytes([a, b, c, d]),
        u32::from_be_bytes([e, f, g, h]),
    ])
}

/// A list of `N` numbers that are not negative, or `None` without the field.
fn numbers<const N: usize>(sprite: &Value, field: &str) -> Result<Option<[f64; N]>, String> {
    let value = &sprite[field];
    if value.is_null() {
        return Ok(None);
    }
    let wrong = || format!("{field:?} has to be a list of {N} numbers from 0 to {MOST_SIDE}");
    let list = value.as_array().ok_or_else(wrong)?;
    let list: Option<Vec<f64>> = list
        .iter()
        .map(|v| v.as_f64().filter(|v| (0.0..=MOST_SIDE).contains(v)))
        .collect();
    let list = list.ok_or_else(wrong)?;
    list.try_into().map(Some).map_err(|_| wrong())
}

/// `"#RRGGBB"` as the source of a colour.
fn color(value: &Value, alpha: f64) -> Result<String, String> {
    let digits = value
        .as_str()
        .and_then(|text| text.strip_prefix('#'))
        .filter(|digits| digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit()))
        .and_then(|digits| u32::from_str_radix(digits, 16).ok())
        .ok_or("has to be a colour such as \"#14171D\"")?;
    let (r, g, b) = (digits >> 16, digits >> 8 & 0xFF, digits & 0xFF);
    Ok(format!("Color::rgba({r}, {g}, {b}, {})", alpha.round()))
}
