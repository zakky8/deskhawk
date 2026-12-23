use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::*;
use crate::style;

/// What `build.rs` makes the table with.
#[path = "../build_table.rs"]
mod build_table;

const MOST_BYTES: u64 = 400 * 1024;

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/sprites")
}

/// Every name the overlay asks for.
fn wanted() -> BTreeSet<String> {
    let marks = style::STATES.map(style::mark_name);
    let mut names: BTreeSet<String> = marks.iter().map(|mark| format!("mark-{mark}")).collect();
    names.extend(style::OUTCOMES.map(|end| style::outcome_name(end).to_string()));
    names.extend(["brow-steel", "brow-black"].map(String::from));
    for theme in ["dark", "light"] {
        for ground in [&style::PANEL, &style::TAG, &style::KEYCAP] {
            names.insert(format!("{}-{theme}", ground.name));
        }
        names.extend(["shadow", "pointer", "pointer-write"].map(|what| format!("{what}-{theme}")));
        names.extend(marks.iter().map(|mark| format!("tray-{mark}-{theme}")));
    }
    names
}

/// What is wrong with the pack in a folder, one line for each thing.
fn problems(folder: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let text = std::fs::read_to_string(folder.join("sprites.json")).expect("sprites.json");
    let json: Value = serde_json::from_str(&text).expect("sprites.json is JSON");
    let sprites = json["sprites"].as_object().expect("\"sprites\"");
    let pair = |sprite: &Value, field: &str| {
        [0, 1].map(|i| sprite[field][i].as_f64().expect("two numbers"))
    };

    for name in wanted() {
        if !sprites.contains_key(&name) {
            found.push(format!("sprites.json has no sprite \"{name}\""));
        }
    }
    let mut named = BTreeSet::from(["sprites.json".to_string()]);
    for (name, sprite) in sprites {
        let files = sprite["files"].as_object().expect("\"files\"");
        let scales: &[&str] = if name.starts_with("tray-") {
            &["1", "1.25", "1.5", "2"]
        } else {
            &["1", "1.5", "2", "3"]
        };
        for scale in scales.iter().filter(|scale| !files.contains_key(**scale)) {
            found.push(format!("\"{name}\" has no file for scale {scale}"));
        }
        for (scale, file) in files {
            let file = file.as_str().expect("a file name");
            named.insert(file.to_string());
            let Ok(bytes) = std::fs::read(folder.join(file)) else {
                found.push(format!("{file}, scale {scale} of \"{name}\", is missing"));
                continue;
            };
            let Some(picture) = decode(&bytes) else {
                found.push(format!("{file} is not a PNG file that can be read"));
                continue;
            };
            let scale: f64 = scale.parse().expect("a scale");
            let want = pair(sprite, "size").map(|v| v * scale);
            let is = [picture.w, picture.h];
            // Half a pixel may be rounded up or down.
            let off = |i: usize| (f64::from(is[i]) - want[i]).abs() > 0.5;
            if off(0) || off(1) {
                found.push(format!(
                    "{file} is {} by {} pixels and has to be {} by {}: \"size\" times {scale}",
                    is[0], is[1], want[0], want[1]
                ));
            }
        }
        for frame in sprite["frames"].as_array().into_iter().flatten() {
            let frame = frame.as_str().expect("a sprite's name");
            let same =
                |field| sprites.get(frame).map(|other| &other[field]) == Some(&sprite[field]);
            if !same("size") || !same("anchor") {
                found.push(format!(
                    "\"{frame}\", a frame of \"{name}\", has to be a sprite of the same size and anchor"
                ));
            }
        }
        let ground = ["panel-", "tag-", "keycap-"];
        if ground.iter().any(|g| name.starts_with(g)) {
            for field in ["slice", "padding", "text"] {
                if sprite[field].is_null() {
                    found.push(format!("\"{name}\" has no \"{field}\""));
                }
            }
            let slice: Vec<f64> = (0..4).filter_map(|i| sprite["slice"][i].as_f64()).collect();
            let [w, h] = pair(sprite, "size");
            if slice.len() == 4 && (slice[1] + slice[3] >= w || slice[0] + slice[2] >= h) {
                found.push(format!("the \"slice\" of \"{name}\" leaves no middle"));
            }
        }
    }
    let mut bytes = 0;
    for file in std::fs::read_dir(folder).expect("the folder") {
        let file = file.expect("a file");
        bytes += file.metadata().expect("its size").len();
        let name = file.file_name().to_string_lossy().into_owned();
        if !named.contains(&name) {
            found.push(format!("{name} is in the folder and not in sprites.json"));
        }
    }
    if bytes > MOST_BYTES {
        found.push(format!(
            "the folder has {bytes} bytes and may have {MOST_BYTES}"
        ));
    }
    found
}

#[test]
fn the_pack_is_complete() {
    let found = problems(&folder());
    assert!(
        found.is_empty(),
        "the sprite pack in {} is not right (see assets/README.md):\n  {}",
        folder().display(),
        found.join("\n  ")
    );
}

/// A copy of the pack to break.
fn copy_of_the_pack(name: &str) -> PathBuf {
    let copy = std::env::temp_dir().join(format!("deskhawk-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&copy).expect("a folder");
    for file in std::fs::read_dir(folder()).expect("the folder") {
        let file = file.expect("a file");
        std::fs::copy(file.path(), copy.join(file.file_name())).expect("a copy");
    }
    copy
}

#[test]
fn the_build_asks_for_every_sprite_the_overlay_does() {
    let required: BTreeSet<String> = build_table::required().into_iter().collect();
    assert_eq!(required, wanted());
}

#[test]
fn a_broken_pack_stops_the_build() {
    let copy = copy_of_the_pack("build");
    let text = std::fs::read_to_string(copy.join("sprites.json")).expect("text");
    let good: Value = serde_json::from_str(&text).expect("JSON");
    let build = |json: &str| {
        std::fs::write(copy.join("sprites.json"), json).expect("written");
        build_table::table(&copy)
    };
    assert!(build(&text).is_ok());
    let mut missed = Vec::new();
    let mut fails = |json: String, parts: &[&str]| match build(&json) {
        Ok(_) => missed.push(format!("accepted: {parts:?}")),
        Err(e) if parts.iter().all(|part| e.contains(part)) => {}
        Err(e) => missed.push(format!("{parts:?} not in: {e}")),
    };

    for (sprite, field, value, part) in [
        ("mark-acting", "frames", r#""mark-idle""#, "list of names"),
        ("mark-acting", "frames", "[7]", "list of names"),
        (
            "mark-acting",
            "frames",
            r#"["mark-dancing"]"#,
            "mark-dancing",
        ),
        (
            "mark-acting",
            "frames",
            r#"["pointer-dark"]"#,
            "\"pointer-dark\" has another",
        ),
        ("pointer-dark", "size", r#""large""#, "list of 2 numbers"),
        ("pointer-dark", "size", "[0, 0]", "above 0"),
        ("pointer-dark", "anchor", "[1]", "list of 2 numbers"),
        ("pointer-dark", "anchor", "[-1, 2]", "list of 2 numbers"),
        ("pointer-dark", "margin", "true", "list of 4 numbers"),
        ("pointer-dark", "files", "[]", "from scale to file name"),
        ("pointer-dark", "files", "{}", "empty"),
        (
            "pointer-dark",
            "files",
            r#"{"inf": "pointer-dark@1x.png"}"#,
            "not a scale",
        ),
        (
            "pointer-dark",
            "files",
            r#"{"NaN": "pointer-dark@1x.png"}"#,
            "not a scale",
        ),
        (
            "pointer-dark",
            "files",
            r#"{"1": "nowhere.png"}"#,
            "nowhere.png is missing",
        ),
        (
            "pointer-dark",
            "files",
            r#"{"1": "sprites.json"}"#,
            "not a PNG file",
        ),
        (
            "pointer-dark",
            "files",
            r#"{"2": "pointer-dark@1x.png"}"#,
            "has to be",
        ),
        ("tag-dark", "slice", "null", "missing"),
        ("tag-dark", "text", r##"{"main": "#+12345"}"##, "colour"),
        (
            "tag-dark",
            "shadows",
            r##"[{"dy": "1", "blur": 1, "spread": 0, "color": "#000000", "opacity": 1}]"##,
            "dy",
        ),
        (
            "tag-dark",
            "shadows",
            r##"[{"dy": 1, "blur": -1, "spread": 0, "color": "#000000", "opacity": 1}]"##,
            "blur",
        ),
        (
            "tag-dark",
            "shadows",
            r##"[{"dy": 1, "blur": 1, "color": "#000000", "opacity": 1}]"##,
            "spread",
        ),
        (
            "tag-dark",
            "shadows",
            r##"{"dy": 1, "blur": 1, "spread": 0, "color": "#000000", "opacity": 1}"##,
            "list of shadows",
        ),
    ] {
        let mut json = good.clone();
        json["sprites"][sprite][field] = serde_json::from_str(value).expect("JSON");
        fails(json.to_string(), &[sprite, field, part]);
    }
    for name in wanted() {
        let mut json = good.clone();
        json["sprites"]
            .as_object_mut()
            .expect("sprites")
            .remove(&name);
        fails(json.to_string(), &[&format!("no \"{name}\"")]);
    }
    // A number too large to be one.
    fails(text.replacen("[20, 20]", "[1e999, 20]", 1), &["number"]);
    std::fs::remove_dir_all(&copy).expect("the copy is removed");
    assert!(missed.is_empty(), "{missed:#?}");
}

#[test]
fn a_pack_with_faults_is_told_apart() {
    let copy = copy_of_the_pack("pack");
    let json: Value =
        serde_json::from_str(&std::fs::read_to_string(copy.join("sprites.json")).expect("text"))
            .expect("JSON");
    let file = |name: &str, scale: &str| {
        let file = &json["sprites"][name]["files"][scale];
        copy.join(file.as_str().expect("a file name"))
    };
    std::fs::remove_file(file("pointer-dark", "2")).expect("removed");
    std::fs::copy(file("mark-idle", "1"), file("mark-idle", "2")).expect("replaced");
    std::fs::write(copy.join("spare.bin"), vec![0; MOST_BYTES as usize]).expect("written");
    let found = problems(&copy).join("\n");
    std::fs::remove_dir_all(&copy).expect("the copy is removed");
    for part in [
        "scale 2 of \"pointer-dark\", is missing",
        "pixels and has to be",
        "spare.bin is in the folder and not in",
        "and may have 409600",
    ] {
        assert!(found.contains(part), "{part}: {found}");
    }
}

#[test]
fn the_table_in_the_binary_is_the_pack() {
    for name in wanted() {
        let entry = entry(&name).unwrap_or_else(|| panic!("{name} is not in the table"));
        assert!(!entry.files.is_empty(), "{name}");
        assert!(entry.files.windows(2).all(|two| two[0].0 < two[1].0));
    }
    let loop_of = entry("mark-acting").map_or(0, |entry| entry.frames.len());
    assert!((2..=4).contains(&loop_of), "two to four frames: {loop_of}");
}

/// No channel is above its alpha, so nothing glows at an edge.
fn is_clean(sprite: &Sprite) -> bool {
    sprite.px.iter().all(|p| {
        let a = p >> 24;
        [16, 8, 0].iter().all(|shift| p >> shift & 0xFF <= a)
    })
}

#[test]
fn a_sprite_has_its_size_at_every_scale() {
    let pack = Pack::default();
    for dpi in [96, 120, 144, 168, 192, 240, 288, 384] {
        let mark = pack.sprite("mark-acting", dpi).expect("the mark");
        let [w, h] = entry("mark-acting").expect("an entry").size;
        assert_eq!((mark.w, mark.h), (dp(w, dpi), dp(h, dpi)), "{dpi}");
        assert!(is_clean(&mark), "{dpi}");
        let solid = mark.px.iter().filter(|p| **p >> 24 == 255).count();
        assert!(solid * 4 > mark.px.len(), "it is there at {dpi}");
    }
    assert!(pack.sprite("no-such-sprite", 96).is_none());
    // At the scales with a file of their own that very file is shown.
    let entry = entry("mark-acting").expect("an entry");
    for (i, dpi) in [96, 144, 192, 288].into_iter().enumerate() {
        let file = decode(entry.files[i].1).expect("a picture");
        assert_eq!(pack.sprite("mark-acting", dpi).expect("it").px, file.px);
    }
}

#[test]
fn a_file_with_its_half_pixel_rounded_down_is_shown_as_it_is() {
    let pack = Pack::default();
    // 31 times 1.5 is 46.5.
    let made = pack.sprite("pointer-dark", 144).expect("the pointer");
    let entry = entry("pointer-dark").expect("an entry");
    let file = decode(entry.files[1].1).expect("a picture");
    assert_eq!((made.w, made.h, &made.px), (file.w, file.h, &file.px));
    assert_eq!(made.hot, (12, 33));
}

#[test]
fn an_icon_is_a_file_of_its_very_size_or_none() {
    let entry = entry("tray-acting-dark").expect("an entry");
    for side in 10..70 {
        let made = exact(entry, side);
        assert_eq!(made.is_some(), [16, 20, 24, 32].contains(&side), "{side}");
        assert!(made.is_none_or(|s| (s.w, s.h) == (side, side) && is_clean(&s)));
    }
}

#[test]
fn upside_down_twice_is_the_picture() {
    let mut from = even(3, 4, 0);
    from.px[1] = 7;
    from.hot = (1, 0);
    let to = flipped(&from);
    assert_eq!((to.px[10], to.hot), (7, (1, 3)));
    assert_eq!(flipped(&to), from);
}

#[test]
fn only_the_sizes_in_use_are_kept() {
    let pack = Pack::default();
    pack.prepare(&[96, 144]);
    let first = pack.made.borrow().len();
    pack.prepare(&[144]);
    assert_eq!(pack.made.borrow().len(), first / 2);
    assert!(pack.made.borrow().iter().all(|made| made.dpi == 144));
    let bytes: usize = pack
        .made
        .borrow()
        .iter()
        .filter_map(|made| made.picture.as_ref().map(|p| p.px.len() * 4))
        .sum();
    assert!(bytes < 1024 * 1024, "{bytes}");
}

fn even(w: i32, h: i32, pixel: u32) -> Sprite {
    Sprite {
        w,
        h,
        px: vec![pixel; (w * h) as usize],
        body: Rect::new(0, 0, w, h),
        hot: (w / 2, h / 2),
    }
}

#[test]
fn another_size_keeps_the_colour_and_the_hot_spot() {
    let from = even(30, 20, 0x8040_2010);
    for (w, h) in [(30, 20), (25, 17), (10, 5), (45, 41), (1, 1)] {
        let to = resized(&from, w, h);
        assert_eq!((to.w, to.h, to.px.len()), (w, h, (w * h) as usize));
        assert!(to.px.iter().all(|p| *p == 0x8040_2010), "{w} by {h}");
        assert!((to.hot.0 - w / 2).abs() <= 1 && (to.hot.1 - h / 2).abs() <= 1);
    }
    // A solid square on nothing: no dark or light line around it.
    let mut square = even(40, 40, 0);
    for y in 10..30 {
        for x in 10..30 {
            square.px[y * 40 + x] = 0xFFFF_FFFF;
        }
    }
    let small = resized(&square, 33, 33);
    assert!(is_clean(&small));
    for p in &small.px {
        assert!(
            (p >> 24).abs_diff(p & 0xFF) <= 1,
            "white stays white: {p:#x}"
        );
    }
}

#[test]
fn a_mirror_turns_the_picture_and_its_hot_spot() {
    let mut from = even(5, 2, 0);
    from.px[1] = 7;
    from.hot = (1, 0);
    let to = mirrored(&from);
    assert_eq!((to.px[3], to.hot), (7, (3, 0)));
    assert_eq!(mirrored(&to), from);
}

#[test]
fn a_mix_starts_and_ends_at_its_two_pictures() {
    let (a, b) = (even(3, 3, 0xFF00_40FF), even(3, 3, 0x8080_0000));
    assert_eq!(mixed(&a, &b, 0.0), a);
    assert_eq!(mixed(&a, &b, 1.0), b);
    let half = mixed(&a, &b, 0.5);
    assert!((half.px[0] >> 24).abs_diff(0xC0) <= 1 && is_clean(&half));
    assert_eq!(mixed(&even(2, 2, 1), &b, 0.0), b, "another size");
}

#[test]
fn a_stretched_sprite_keeps_its_corners_and_has_no_seams() {
    // A picture whose colour runs evenly down, with a mark in each corner.
    let mut art = even(24, 24, 0);
    for y in 0..24u32 {
        for x in 0..24 {
            let v = 40 + y * 6;
            art.px[(y * 24 + x) as usize] = 0xFF00_0000 | v << 16 | v << 8 | v;
        }
    }
    for at in [0, 23, 23 * 24, 23 * 24 + 23] {
        art.px[at] = 0xFFFF_0000;
    }
    for (w, h) in [(24, 24), (200, 24), (31, 90), (173, 61)] {
        let mut px = vec![0; (w * h) as usize];
        let mut canvas = Canvas::new(&mut px, w, h).expect("a canvas");
        nine_slice(&mut canvas, Rect::new(0, 0, w, h), &art, [8, 8, 8, 8]);
        let at = |x: i32, y: i32| px[(y * w + x) as usize];
        for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
            assert_eq!(at(x, y), 0xFFFF_0000, "{w} by {h}");
        }
        for y in 1..h {
            for x in 2..w - 2 {
                assert_eq!(at(x, y), at(2, y), "even across, {w} by {h}");
            }
            let step = (at(2, y) & 0xFF) as i32 - (at(2, y - 1) & 0xFF) as i32;
            assert!((0..=6).contains(&step), "no jump at row {y}: {step}");
        }
    }
    // Smaller than its corners: cut, no panic.
    let mut px = vec![0; 100];
    let mut canvas = Canvas::new(&mut px, 10, 10).expect("a canvas");
    nine_slice(&mut canvas, Rect::new(0, 0, 10, 10), &art, [8, 8, 8, 8]);
    assert!(px.iter().all(|p| *p != 0));
}
