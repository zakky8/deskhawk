//! The built program carries the project's icon and its version details. The
//! test reads the program file itself; it starts nothing and opens no window.
//!
//! `crates/cli` and `crates/pilot` each have a copy of this test. Keep them the
//! same but for the three constants.
#![cfg(all(windows, target_env = "msvc"))]

const EXE: &str = env!("CARGO_BIN_EXE_deskhawk");
const PROGRAM: &str = "deskhawk";
const DESCRIPTION: &str = "DeskHawk engine and command line";

/// The icon file the program is built with.
const ICON: &[u8] = include_bytes!("../assets/deskhawk.ico");

const RT_ICON: u32 = 3;
const RT_GROUP_ICON: u32 = 14;
const RT_VERSION: u32 = 16;

const US_ENGLISH: u32 = 0x0409;

struct Resource {
    kind: u32,
    id: u32,
    language: u32,
    data: Vec<u8>,
}

fn u16_at(bytes: &[u8], at: usize) -> usize {
    u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap()).into()
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn offset_at(bytes: &[u8], at: usize) -> usize {
    u32_at(bytes, at) as usize
}

/// Every resource of the program, from its resource section.
fn resources() -> Vec<Resource> {
    let file = std::fs::read(EXE).expect("the built program");
    let pe = offset_at(&file, 0x3C);
    assert_eq!(&file[pe..pe + 4], b"PE\0\0");
    let optional = pe + 24;
    let directories = optional
        + match u16_at(&file, optional) {
            0x20B => 112, // 64-bit
            0x10B => 96,  // 32-bit
            other => panic!("optional header {other:#x}"),
        };
    let address = offset_at(&file, directories + 8 * 2);
    assert_ne!(address, 0, "the program has no resources");

    let sections = optional + u16_at(&file, pe + 20);
    let (start, raw) = (0..u16_at(&file, pe + 6))
        .map(|i| sections + 40 * i)
        .map(|at| (offset_at(&file, at + 12), at))
        .find(|&(start, at)| (start..start + offset_at(&file, at + 16)).contains(&address))
        .map(|(start, at)| (start, offset_at(&file, at + 20)))
        .expect("a section holds the resources");
    let tree = &file[raw + address - start..];

    // Three levels: type, name, language.
    let mut found = Vec::new();
    for (kind, names) in entries(tree, 0) {
        for (id, languages) in entries(tree, inner(names)) {
            for (language, leaf) in entries(tree, inner(languages)) {
                assert_eq!(leaf & 0x8000_0000, 0, "a fourth level");
                let leaf = leaf as usize;
                let at = raw + offset_at(tree, leaf) - start;
                let data = file[at..at + offset_at(tree, leaf + 4)].to_vec();
                found.push(Resource {
                    kind,
                    id,
                    language,
                    data,
                });
            }
        }
    }
    found
}

/// The number and the target of every entry of one directory of the tree.
fn entries(tree: &[u8], at: usize) -> Vec<(u32, u32)> {
    let count = u16_at(tree, at + 12) + u16_at(tree, at + 14);
    (0..count)
        .map(|i| at + 16 + 8 * i)
        .map(|entry| (u32_at(tree, entry), u32_at(tree, entry + 4)))
        .collect()
}

/// Where a directory below this one starts.
fn inner(target: u32) -> usize {
    assert_ne!(target & 0x8000_0000, 0, "a level is missing");
    (target & 0x7FFF_FFFF) as usize
}

fn of_kind(all: &[Resource], kind: u32) -> Vec<&Resource> {
    all.iter().filter(|r| r.kind == kind).collect()
}

#[test]
fn the_program_has_the_icon_in_seven_sizes() {
    let all = resources();
    let groups = of_kind(&all, RT_GROUP_ICON);
    assert_eq!(groups.len(), 1, "one icon group");
    let group = &groups[0].data;
    assert_eq!(groups[0].language, US_ENGLISH);
    assert_eq!(group[..4], [0, 0, 1, 0]);
    assert_eq!(group.len(), 6 + 14 * u16_at(group, 4));

    let images = of_kind(&all, RT_ICON);
    let mut sizes = Vec::new();
    for (i, entry) in group[6..].chunks(14).enumerate() {
        // One byte holds the side, and 0 stands for 256.
        let side = if entry[0] == 0 { 256 } else { entry[0].into() };
        assert_eq!(entry[1], entry[0], "square");
        let id = u16_at(entry, 12) as u32;
        let image = images.iter().find(|r| r.id == id);
        let image = image.unwrap_or_else(|| panic!("no image {id}"));
        assert_eq!(image.language, US_ENGLISH);
        let image = &image.data;
        assert_eq!(image.len(), offset_at(entry, 8), "length of {side}");
        // The picture itself, from the same place in the file's own list.
        let listed = 6 + 16 * i;
        let start = offset_at(ICON, listed + 12);
        let picture = &ICON[start..start + offset_at(ICON, listed + 8)];
        assert!(image == picture, "another picture at {side}");
        if side == 256 {
            assert_eq!(&image[..8], b"\x89PNG\r\n\x1a\n");
            assert_eq!(image[16..24], [0, 0, 1, 0, 0, 0, 1, 0], "256 by 256");
        } else {
            // A bitmap of 32 bits a pixel; its height counts the mask too.
            let header = [0, 4, 8].map(|at| offset_at(image, at));
            assert_eq!(header, [40, side, 2 * side]);
            assert_eq!(u16_at(image, 14), 32);
            let mask = side.div_ceil(32) * 4 * side;
            assert_eq!(image.len(), 40 + 4 * side * side + mask);
        }
        sizes.push(side);
    }
    assert_eq!(sizes, [16, 20, 24, 32, 48, 64, 256]);
    assert_eq!(images.len(), sizes.len(), "no image outside the group");
}

/// One block of the version resource.
struct Block {
    name: String,
    /// In bytes, whatever unit the block counts in.
    value: Vec<u8>,
    children: Vec<Block>,
}

impl Block {
    /// The block at this place, and where it ends.
    fn read(data: &[u8], at: usize) -> (Self, usize) {
        let end = at + u16_at(data, at);
        assert!(at + 6 < end && end <= data.len(), "a block of no length");
        let text = u16_at(data, at + 4) == 1;
        let length = u16_at(data, at + 2) * if text { 2 } else { 1 };
        let (name, after) = text_at(data, at + 6);
        let start = after.next_multiple_of(4);
        let value = if length == 0 {
            Vec::new()
        } else {
            data[start..start + length].to_vec()
        };
        let mut next = (start + length).next_multiple_of(4);
        let mut children = Vec::new();
        while next < end {
            let (child, child_end) = Self::read(data, next);
            children.push(child);
            next = child_end.next_multiple_of(4);
        }
        let block = Self {
            name,
            value,
            children,
        };
        (block, end)
    }

    fn child(&self, name: &str) -> &Self {
        let found = self.children.iter().find(|child| child.name == name);
        found.unwrap_or_else(|| panic!("no {name} in {}", self.name))
    }
}

/// UTF-16 text up to its zero, and where the zero ends.
fn text_at(data: &[u8], at: usize) -> (String, usize) {
    let units: Vec<u16> = data[at..]
        .chunks_exact(2)
        .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
        .take_while(|&unit| unit != 0)
        .collect();
    let end = at + 2 * units.len() + 2;
    (String::from_utf16(&units).expect("UTF-16"), end)
}

#[test]
fn the_program_has_the_version_details_of_the_package() {
    let all = resources();
    let versions = of_kind(&all, RT_VERSION);
    assert_eq!(versions.len(), 1, "one version resource");
    // Windows looks for it under the number 1.
    assert_eq!((versions[0].id, versions[0].language), (1, US_ENGLISH));
    let data = &versions[0].data;
    let (root, end) = Block::read(data, 0);
    assert_eq!((root.name.as_str(), end), ("VS_VERSION_INFO", data.len()));

    let fixed = &root.value;
    assert_eq!(fixed.len(), 52);
    assert_eq!(u32_at(fixed, 0), 0xFEEF_04BD);
    let number = |text: &str| text.parse::<usize>().expect("a number");
    let package = [
        number(env!("CARGO_PKG_VERSION_MAJOR")),
        number(env!("CARGO_PKG_VERSION_MINOR")),
        number(env!("CARGO_PKG_VERSION_PATCH")),
        0,
    ];
    // Each pair is stored with its second number first.
    let file = [10, 8, 14, 12].map(|at| u16_at(fixed, at));
    let product = [18, 16, 22, 20].map(|at| u16_at(fixed, at));
    assert_eq!((file, product), (package, package));
    // Valid flags, no flag set, Windows NT, a program.
    let kind = [24, 28, 32, 36].map(|at| u32_at(fixed, at));
    assert_eq!(kind, [0x3F, 0, 0x0004_0004, 1]);

    let strings: Vec<(&str, String)> = root
        .child("StringFileInfo")
        .child("040904B0")
        .children
        .iter()
        .map(|string| (string.name.as_str(), text_at(&string.value, 0).0))
        .collect();
    let version = env!("CARGO_PKG_VERSION");
    let expected = [
        ("CompanyName", "DeskHawk contributors"),
        ("FileDescription", DESCRIPTION),
        ("FileVersion", version),
        ("InternalName", PROGRAM),
        ("LegalCopyright", "Copyright (c) 2026 DeskHawk contributors"),
        ("OriginalFilename", &format!("{PROGRAM}.exe")),
        ("ProductName", "DeskHawk"),
        ("ProductVersion", version),
    ];
    assert_eq!(strings, expected.map(|(name, text)| (name, text.into())));

    let translation = &root.child("VarFileInfo").child("Translation").value;
    assert_eq!(translation[..], [0x09, 0x04, 0xB0, 0x04]);
}
