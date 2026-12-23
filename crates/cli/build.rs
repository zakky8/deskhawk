//! Gives `deskhawk.exe` its icon and its version details, which Explorer and
//! Task Manager show.
//!
//! The Microsoft linker takes a compiled resource file (`.res`) as input. This
//! script writes that file itself, so a build needs no resource compiler and
//! no further package. For every other target it does nothing.
//!
//! `assets/deskhawk.ico` is the project's logo, drawn once for each of its
//! seven sizes. It is made from the pixels of `docs/assets/brand/deskhawk.ico`
//! in the repository, with the six small sizes stored as plain bitmaps.
//!
//! `crates/cli` and `crates/pilot` each have a copy of this script and of the
//! icon, because a published package holds only files of its own folder. Keep
//! the copies the same but for the name in the first line and the two
//! constants below.

use std::path::PathBuf;

const PROGRAM: &str = "deskhawk";
const DESCRIPTION: &str = "DeskHawk engine and command line";

const ICON: &str = "assets/deskhawk.ico";

// Resource types, from winuser.h.
const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;

const US_ENGLISH: u16 = 0x0409;
const UNICODE: u16 = 1200;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={ICON}");
    let target = |name: &str| std::env::var(format!("CARGO_CFG_TARGET_{name}")).unwrap_or_default();
    if target("OS") != "windows" || target("ENV") != "msvc" {
        return;
    }
    let icon = std::fs::read(ICON).unwrap_or_else(|e| panic!("{ICON}: {e}"));
    // A .res file starts with an empty resource.
    let mut res = resource(0, 0, 0, &[]);
    res.extend(icon_resources(&icon).unwrap_or_else(|| panic!("{ICON} is not a whole icon file")));
    res.extend(resource(RT_VERSION, 1, US_ENGLISH, &version_info()));

    let out = PathBuf::from(cargo_var("OUT_DIR")).join(format!("{PROGRAM}.res"));
    std::fs::write(&out, res).unwrap_or_else(|e| panic!("{}: {e}", out.display()));
    println!("cargo:rustc-link-arg-bins={}", out.display());
}

fn cargo_var(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|e| panic!("{name}, which cargo sets: {e}"))
}

/// One resource of a `.res` file: the two lengths, type and name as numbers,
/// language, then the data, filled up to a multiple of four bytes.
fn resource(kind: u16, id: u16, language: u16, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(length(data.len()).to_le_bytes());
    out.extend(32u32.to_le_bytes()); // the length of this header
    push_words(&mut out, &[0xFFFF, kind, 0xFFFF, id]);
    out.extend([0; 4]); // data version
    push_words(&mut out, &[0, language]); // memory flags, which Windows ignores
    out.extend([0; 8]); // version and characteristics, free for the author
    out.extend(data);
    pad(&mut out);
    out
}

/// Every image of an icon file as a resource of its own, numbered from 1, and
/// the group that lists them. `None` when the file is no icon, is cut short,
/// lists no image, or lists a place where no image starts.
fn icon_resources(file: &[u8]) -> Option<Vec<u8>> {
    let header = file.get(..6)?;
    if header[..4] != [0, 0, 1, 0] {
        return None;
    }
    let count = u16::from_le_bytes([header[4], header[5]]);
    if count == 0 {
        return None;
    }
    let mut group = header.to_vec();
    let mut out = Vec::new();
    for id in 1..=count {
        let entry = file.get(6 + 16 * (usize::from(id) - 1)..)?.get(..16)?;
        let number = |at: usize| u32::from_le_bytes(entry[at..at + 4].try_into().unwrap()) as usize;
        let image = file.get(number(12)..)?.get(..number(8))?;
        // A PNG file, or the 40-byte header of a bitmap.
        if !image.starts_with(b"\x89PNG\r\n\x1a\n") && !image.starts_with(&[40, 0, 0, 0]) {
            return None;
        }
        // The same entry, with the image's number in place of its offset.
        group.extend(&entry[..12]);
        group.extend(id.to_le_bytes());
        out.extend(resource(RT_ICON, id, US_ENGLISH, image));
    }
    out.extend(resource(RT_GROUP_ICON, 1, US_ENGLISH, &group));
    Some(out)
}

/// The data of the version resource (`VS_VERSIONINFO`).
fn version_info() -> Vec<u8> {
    let version = cargo_var("CARGO_PKG_VERSION");
    // Cargo splits the version itself, so "1.2.3-rc.1" gives 1, 2 and 3.
    let [major, minor, patch] = ["MAJOR", "MINOR", "PATCH"].map(|part| {
        let text = cargo_var(&format!("CARGO_PKG_VERSION_{part}"));
        let number = text.parse::<u16>();
        number.unwrap_or_else(|_| panic!("Windows takes version numbers up to 65535, not {text}"))
    });
    let numbers = [minor, major, 0, patch];
    let mut fixed = Vec::new();
    push_words(&mut fixed, &[0x04BD, 0xFEEF, 0, 1]); // signature, layout 1.0
    push_words(&mut fixed, &numbers); // of the file
    push_words(&mut fixed, &numbers); // of the product
    for value in [0x3F, 0, 0x0004_0004, 1, 0, 0, 0] {
        // Valid flags, flags, Windows NT, a program, no subtype, no date.
        fixed.extend(u32::to_le_bytes(value));
    }

    let file_name = format!("{PROGRAM}.exe");
    let strings = [
        ("CompanyName", "DeskHawk contributors"),
        ("FileDescription", DESCRIPTION),
        ("FileVersion", &version),
        ("InternalName", PROGRAM),
        ("LegalCopyright", "Copyright (c) 2026 DeskHawk contributors"),
        ("OriginalFilename", &file_name),
        ("ProductName", "DeskHawk"),
        ("ProductVersion", &version),
    ]
    .map(|(name, text)| {
        let value = wide(text);
        block(name, 1, value.len() / 2, &value, &[])
    });
    let table = block(
        &format!("{US_ENGLISH:04X}{UNICODE:04X}"),
        1,
        0,
        &[],
        &strings,
    );
    let mut translation = Vec::new();
    push_words(&mut translation, &[US_ENGLISH, UNICODE]);
    let translation = block("Translation", 0, translation.len(), &translation, &[]);
    let children = [
        block("StringFileInfo", 1, 0, &[], &[table]),
        block("VarFileInfo", 1, 0, &[], &[translation]),
    ];
    block("VS_VERSION_INFO", 0, fixed.len(), &fixed, &children)
}

/// One block of the version resource: its length, the length of its value
/// (in characters for text, else in bytes), text or not, name, value and
/// inner blocks. Value and inner blocks start at a multiple of four bytes.
fn block(
    name: &str,
    text: u16,
    value_length: usize,
    value: &[u8],
    children: &[Vec<u8>],
) -> Vec<u8> {
    let mut out = Vec::new();
    push_words(&mut out, &[0, short(value_length), text]);
    out.extend(wide(name));
    if !value.is_empty() {
        pad(&mut out);
        out.extend(value);
    }
    for child in children {
        pad(&mut out);
        out.extend(child);
    }
    let whole = short(out.len());
    out[..2].copy_from_slice(&whole.to_le_bytes());
    out
}

/// UTF-16 with the zero that ends it.
fn wide(text: &str) -> Vec<u8> {
    let units = text.encode_utf16().chain([0]);
    units.flat_map(u16::to_le_bytes).collect()
}

fn push_words(out: &mut Vec<u8>, words: &[u16]) {
    out.extend(words.iter().flat_map(|word| word.to_le_bytes()));
}

fn pad(out: &mut Vec<u8>) {
    out.resize(out.len().next_multiple_of(4), 0);
}

fn length(bytes: usize) -> u32 {
    u32::try_from(bytes).expect("a resource is under 4 GB")
}

fn short(count: usize) -> u16 {
    u16::try_from(count).expect("a version block is under 64 KB")
}
