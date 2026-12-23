//! Does the name of a control say that a press on it sends, deletes, pays or
//! publishes something?
//!
//! The engine host asks the person before such a press when they turned that
//! on with `deskhawk confirm on`. The name is all there is to go by, so this
//! can say "no" about a control that does send: one with a picture and no
//! name, one named in a language that has no list in `risk_words.rs`, or one
//! that a program or a page gives another name. It can also say "yes" about
//! one that does no harm, such as "Send to Back".
//!
//! A name is compared after a normalisation of its own ([`fold`]), because
//! this crate has no table of Unicode. It covers what the lists need: letters
//! with accents in one or two characters, wide and narrow forms, letters in
//! the style of formulas, the marks of kana and Devanagari, and characters
//! that are not seen.

use std::sync::LazyLock;

use crate::closing::bare_name;
use crate::shown_as_space;

#[path = "risk_words.rs"]
mod risk_words;

use risk_words::{AGREE, ALONE, DELETE, DONE, PAY, PUBLISH, SEND};

/// What a press would do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RiskKind {
    Send,
    Delete,
    Pay,
    Publish,
}

impl RiskKind {
    /// The kind as the audit log and the replies name it.
    pub fn word(self) -> &'static str {
        match self {
            Self::Send => "send",
            Self::Delete => "delete",
            Self::Pay => "pay",
            Self::Publish => "publish",
        }
    }
}

/// Why a control counts as risky.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Risk {
    pub kind: RiskKind,
    /// The entry of the list that fits. It is a word of ours and never a text
    /// from the screen.
    pub word: &'static str,
}

/// The roles that can be pressed. A text or a field that says "Send" does
/// nothing.
const ROLES: &[&str] = &["button", "menuitem", "link", "splitbutton"];

/// The kinds with their lists, in the order in which they are looked at.
/// "Send money" pays, and "Delete post" deletes.
const KINDS: &[(RiskKind, &[&str])] = &[
    (RiskKind::Pay, PAY),
    (RiskKind::Delete, DELETE),
    (RiskKind::Send, SEND),
    (RiskKind::Publish, PUBLISH),
];

/// The lists as they are compared, made once.
static LISTS: LazyLock<Lists> = LazyLock::new(|| {
    let entries = |words: &[&'static str]| words.iter().map(|word| Entry::new(word)).collect();
    let kinds = KINDS.iter().map(|(kind, words)| (*kind, entries(words)));
    let alone = ALONE.iter().map(|(kind, word)| (*kind, Entry::new(word)));
    Lists {
        kinds: kinds.collect(),
        alone: alone.collect(),
        agree: entries(AGREE),
        done: DONE.iter().map(|word| fold(word)).collect(),
    }
});

struct Lists {
    kinds: Vec<(RiskKind, Vec<Entry>)>,
    alone: Vec<(RiskKind, Entry)>,
    agree: Vec<Entry>,
    done: Vec<String>,
}

/// Can a control with this role be pressed, as [`risk_of`] means it?
pub fn can_be_pressed(role: &str) -> bool {
    ROLES.contains(&role)
}

/// What a press on this control would do, going by its role, its name and the
/// title of its window. `None` when nothing says that it sends, deletes, pays
/// or publishes.
///
/// The title counts only for a control whose whole name agrees to something,
/// such as "OK": then the title says to what. For every other name it says
/// nothing about this one control.
pub fn risk_of(role: &str, name: &str, title: &str) -> Option<Risk> {
    if !can_be_pressed(role) {
        return None;
    }
    named(name).or_else(|| if agrees(name) { named(title) } else { None })
}

/// The risk that this text names.
fn named(text: &str) -> Option<Risk> {
    // An "&" or a "_" can mark a key inside a word ("Se&nd") or stand between
    // two ("Save&Send"). Either reading counts.
    let readings = [Name::new(&bare_name(text)), Name::new(text)];
    let listed = LISTS.kinds.iter().find_map(|(kind, entries)| {
        let mut entries = entries.iter();
        let entry = entries.find(|entry| readings.iter().any(|name| name.has(entry)))?;
        Some((kind, entry))
    });
    let alone = || {
        let mut alone = LISTS.alone.iter();
        let (kind, entry) = alone.find(|(_, entry)| readings.iter().any(|name| name.is(entry)))?;
        Some((kind, entry))
    };
    let (kind, entry) = listed.or_else(alone)?;
    Some(Risk {
        kind: *kind,
        word: entry.word,
    })
}

/// Does the whole name only agree to something: "OK", "Yes, continue"?
fn agrees(name: &str) -> bool {
    let name = Name::new(&bare_name(name));
    let known = |word: &String| {
        let mut agree = LISTS.agree.iter();
        agree.any(|entry| entry.words.as_slice() == std::slice::from_ref(word))
    };
    LISTS.agree.iter().any(|entry| name.is(entry))
        || (!name.words.is_empty() && name.words.iter().all(known))
}

/// An entry of the lists.
struct Entry {
    word: &'static str,
    /// Its words. None for an entry in Japanese or Chinese, which is looked
    /// for as `text`.
    words: Vec<String>,
    text: String,
}

impl Entry {
    fn new(word: &'static str) -> Self {
        let text = fold(word);
        Self {
            word,
            words: words(&text),
            text,
        }
    }
}

/// The words of a folded text, without those of Japanese and Chinese.
fn words(folded: &str) -> Vec<String> {
    let words = folded.split(|c: char| !in_a_word(c) || is_unspaced(c));
    let words = words.filter(|word| !word.is_empty());
    words.map(str::to_string).collect()
}

/// A name in the two forms in which entries are looked for in it.
struct Name {
    words: Vec<String>,
    /// Japanese and Chinese: the whole name without its spaces, which some
    /// programs put between the characters to make a button wider. Words that
    /// say that something is done are cut out of it. Empty for a name in
    /// other scripts.
    joined: String,
}

impl Name {
    fn new(text: &str) -> Self {
        let folded = fold(text);
        let mut joined = String::new();
        if folded.contains(is_unspaced) {
            joined = folded.chars().filter(|c| !c.is_whitespace()).collect();
            for done in &LISTS.done {
                joined = joined.replace(done, " ");
            }
        }
        Self {
            words: words(&folded),
            joined,
        }
    }

    /// Does the name have this entry in it?
    fn has(&self, entry: &Entry) -> bool {
        if entry.words.is_empty() {
            return self.joined.contains(&entry.text);
        }
        let mut places = self.words.windows(entry.words.len());
        places.any(|words| words == entry.words)
    }

    /// Is the name this entry and nothing else?
    fn is(&self, entry: &Entry) -> bool {
        if entry.words.is_empty() {
            return self.joined == entry.text;
        }
        self.joined.is_empty() && self.words == entry.words
    }
}

/// Is this a character of kana, or a Chinese one: of a script that puts
/// nothing between its words?
fn is_unspaced(c: char) -> bool {
    matches!(u32::from(c), 0x3005..=0x3007 | 0x3041..=0x30FF | 0x31F0..=0x31FF
        | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x323AF)
}

/// Is this a part of a word? The sign that joins two consonants of Devanagari
/// is no letter, and stands inside words all the same.
fn in_a_word(c: char) -> bool {
    c.is_alphanumeric() || c == '\u{94D}'
}

/// A text as it is compared: in lower case, without accents, and with one
/// form for what can be written in several.
fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars().map(plain_form) {
        if c.is_whitespace() || c.is_control() {
            out.push(' ');
        } else if matches!(c, '\u{3099}' | '\u{309A}') {
            // The two marks of kana belong to the character before.
            if let Some(voiced) = out.chars().last().and_then(|before| voiced(before, c)) {
                out.pop();
                out.push(voiced);
            }
        } else if !is_dropped(c) {
            c.to_lowercase().for_each(|c| push_base(&mut out, c));
        }
    }
    out
}

/// Characters that are not seen, and the accents that stand behind their
/// letter. The dot of Devanagari is one of these: "ख़" is written "ख" as well.
fn is_dropped(c: char) -> bool {
    shown_as_space(c)
        || matches!(
            u32::from(c),
            0xAD | 0x34F | 0x93C | 0x300..=0x34E | 0x350..=0x36F | 0xFE00..=0xFE0F
        )
}

/// The ordinary character for one that is the same in another style or width.
fn plain_form(c: char) -> char {
    const NARROW: &str =
        "ヲァィゥェォャュョッーアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン";
    let code = u32::from(c);
    let letter = |at: u32| {
        let at = u8::try_from(at % 52).unwrap_or_default();
        char::from(if at < 26 { b'A' + at } else { b'a' + at - 26 })
    };
    let plain = match code {
        // Wide letters, digits and signs.
        0xFF01..=0xFF5E => char::from_u32(code - 0xFEE0),
        0xFF66..=0xFF9D => NARROW.chars().nth((code - 0xFF66) as usize),
        0xFF9E => Some('\u{3099}'),
        0xFF9F => Some('\u{309A}'),
        // Letters for formulas and in circles, as some use them in a name.
        0x1D400..=0x1D6A3 => Some(letter(code - 0x1D400)),
        0x24B6..=0x24E9 => Some(letter(code - 0x24B6)),
        0x210E => Some('h'),
        // Devanagari: letters that have the dot in them, and the two marks
        // for a nasal, which are used for each other.
        0x958..=0x95F => "कखगजडढफय".chars().nth((code - 0x958) as usize),
        0x901 => Some('\u{902}'),
        _ => None,
    };
    plain.unwrap_or(c)
}

/// The one character for a kana and the mark behind it.
fn voiced(before: char, mark: char) -> Option<char> {
    const BOTH: &str = "はひふへほハヒフヘホ";
    const ONE: &str = "かきくけこさしすせそたちつてとカキクケコサシスセソタチツテト";
    let up = |by: u32| char::from_u32(u32::from(before) + by);
    match (before, mark) {
        ('う', '\u{3099}') => Some('ゔ'),
        ('ウ', '\u{3099}') => Some('ヴ'),
        (_, '\u{3099}') if BOTH.contains(before) || ONE.contains(before) => up(1),
        (_, '\u{309A}') if BOTH.contains(before) => up(2),
        _ => None,
    }
}

/// Add a lower case letter without its accent.
fn push_base(out: &mut String, c: char) {
    #[rustfmt::skip]
    const BASES: &[(&str, &str)] = &[
        ("a", "àáâãäåāăąǎạảấầẩẫậắằẳẵặ"), ("ae", "æ"), ("c", "çćĉċč"), ("d", "ďđ"),
        ("e", "èéêëēĕėęěẹẻẽếềểễệ"), ("ff", "ﬀ"), ("ffi", "ﬃ"), ("ffl", "ﬄ"), ("fi", "ﬁ"),
        ("fl", "ﬂ"), ("g", "ĝğġģ"), ("h", "ĥħ"), ("i", "ìíîïĩīĭįıǐỉị"), ("ij", "ĳ"),
        ("j", "ĵ"), ("k", "ķ"), ("l", "ĺļľŀł"), ("n", "ñńņňŉ"),
        ("o", "òóôõöøōŏőǒọỏốồổỗộớờởỡợơ"), ("oe", "œ"), ("r", "ŕŗř"), ("s", "śŝşšșſ"),
        ("ss", "ß"), ("t", "ţťŧț"), ("u", "ùúûüũūŭůűųǔụủứừửữựư"), ("w", "ŵ"),
        ("y", "ýÿŷỳỵỷỹ"), ("z", "źżž"),
    ];
    if c.is_ascii() {
        return out.push(c);
    }
    match BASES.iter().find(|(_, accented)| accented.contains(c)) {
        Some((base, _)) => out.push_str(base),
        None => out.push(c),
    }
}

#[cfg(test)]
#[path = "risk_tests.rs"]
mod tests;
