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
//! the style of formulas or as small capitals, the marks of kana and
//! Devanagari, characters that are not seen, and letters of other scripts that
//! look like Latin ones.

use std::sync::LazyLock;

use crate::closing::bare_name;
use crate::marks::{is_mark, unseen};
use crate::shown_as_space;

#[path = "risk_words.rs"]
mod risk_words;

use risk_words::{AGREE, ALONE, BESIDE, DELETE, DONE, DONE_AT_END, PAY, PUBLISH, SEND};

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
        beside: BESIDE.iter().map(|word| fold(word)).collect(),
        done: DONE.iter().map(|word| fold(word)).collect(),
        done_at_end: DONE_AT_END.iter().map(|word| fold(word)).collect(),
    }
});

struct Lists {
    kinds: Vec<(RiskKind, Vec<Entry>)>,
    alone: Vec<(RiskKind, Entry)>,
    agree: Vec<Entry>,
    beside: Vec<String>,
    done: Vec<String>,
    done_at_end: Vec<String>,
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
    let risk = named(name).or_else(|| if agrees(name) { named(title) } else { None })?;
    // Nearly every editor has a menu "Format", which formats no disk.
    let is_a_menu = role == "menuitem" && risk.word == "format";
    (!is_a_menu).then_some(risk)
}

/// The risk that this text names.
fn named(text: &str) -> Option<Risk> {
    let text: String = text.chars().map(plain_form).collect();
    // An "&" or a "_" can mark a key inside a word ("Se&nd") or stand between
    // two ("Save&Send"). Either reading counts.
    let bare = bare_name(&text);
    let mut readings = vec![Name::new(&fold(&bare)), Name::new(&fold(&text))];
    // So can what is not seen, and a hyphen.
    if text.contains(can_split) {
        readings.extend([Name::new(&fold_apart(&bare)), Name::new(&fold_apart(&text))]);
    }
    let listed = LISTS.kinds.iter().find_map(|(kind, entries)| {
        let mut entries = entries.iter();
        let entry = entries.find(|entry| readings.iter().any(|name| name.has(entry)))?;
        Some((kind, entry))
    });
    let alone = || {
        // Without the shortcut that a menu shows behind a name.
        if let Some((name, _)) = text.split_once('\t') {
            readings.push(Name::new(&fold(&bare_name(name))));
        }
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

/// Does the whole name only agree to something: "OK", "Yes, continue"? It is
/// made of nothing but entries of the list then.
fn agrees(name: &str) -> bool {
    let name: String = name.chars().map(plain_form).collect();
    let name = Name::new(&fold(&bare_name(&name)));
    if !name.words.is_empty() {
        let entries = LISTS.agree.iter().map(|entry| entry.words.as_slice());
        return is_made_of(&name.words, entries);
    }
    let of = |text: &str| -> Vec<char> { text.chars().filter(|c| is_unspaced(*c)).collect() };
    let entries: Vec<Vec<char>> = LISTS.agree.iter().map(|entry| of(&entry.text)).collect();
    is_made_of(&of(&name.joined), entries.iter().map(Vec::as_slice))
}

/// Is `whole` some of these parts, one after the other, and not empty?
fn is_made_of<'a, T: PartialEq + 'a>(
    whole: &[T],
    parts: impl Iterator<Item = &'a [T]> + Clone,
) -> bool {
    let mut ends = vec![false; whole.len() + 1];
    ends[0] = true;
    for at in 0..whole.len() {
        if ends[at] {
            for part in parts.clone().filter(|part| whole[at..].starts_with(part)) {
                ends[at + part.len()] = true;
            }
        }
    }
    !whole.is_empty() && ends[whole.len()]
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
    /// From a text that [`fold`] made.
    fn new(folded: &str) -> Self {
        let mut joined = String::new();
        if folded.contains(is_unspaced) {
            joined = folded.chars().filter(|c| !c.is_whitespace()).collect();
            for done in &LISTS.done {
                joined = joined.replace(done, " ");
            }
            for done in &LISTS.done_at_end {
                joined = without_at_end(&joined, done);
            }
        }
        Self {
            words: words(folded),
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

    /// Is the name this entry and nothing else but a number or a price?
    fn is(&self, entry: &Entry) -> bool {
        let number = |word: &str| word.chars().all(char::is_numeric);
        let words = self.words.iter();
        let words = words.filter(|word| !number(word) && !LISTS.beside.contains(word));
        words.eq(&entry.words)
            && if entry.words.is_empty() {
                let joined = self.joined.chars().filter(|c| is_unspaced(*c));
                joined.eq(entry.text.chars())
            } else {
                !self.joined.contains(is_unspaced)
            }
    }
}

/// The text with this word cut out where no character of Japanese or Chinese
/// follows it, which could be one word with its last one.
fn without_at_end(text: &str, word: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for (at, _) in text.match_indices(word) {
        let behind = at + word.len();
        if !text[behind..].starts_with(is_unspaced) {
            out.push_str(&text[from..at]);
            out.push(' ');
            from = behind;
        }
    }
    out.push_str(&text[from..]);
    out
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
/// form for what can be written in several. What is not seen is left out.
fn fold(text: &str) -> String {
    folded(text, false)
}

/// The same with a space for each sign that [`can_split`].
fn fold_apart(text: &str) -> String {
    folded(text, true)
}

fn folded(text: &str, apart: bool) -> String {
    let mut seen = String::with_capacity(text.len());
    for c in text.chars().map(plain_form) {
        if c.is_whitespace() || c.is_control() || (apart && can_split(c)) {
            seen.push(' ');
        } else if matches!(c, '\u{3099}' | '\u{309A}') {
            // The two marks of kana belong to the character before.
            if let Some(voiced) = seen.chars().last().and_then(|before| voiced(before, c)) {
                seen.pop();
                seen.push(voiced);
            }
        } else if !can_split(c) && !is_dropped(c, seen.chars().last()) {
            seen.push(c);
        }
    }
    let mut out = String::with_capacity(seen.len());
    let ends = |c: char| !c.is_alphanumeric() || is_unspaced(c);
    for part in seen.split_inclusive(ends) {
        let word = part.trim_end_matches(ends);
        match in_latin(word) {
            Some(latin) => out.push_str(&latin),
            None => lower(&mut out, word),
        }
        lower(&mut out, &part[word.len()..]);
    }
    out
}

/// Add a text in lower case and without accents.
fn lower(out: &mut String, text: &str) {
    // The dot that a Turkish capital leaves behind in lower case is a mark.
    let small = text.chars().flat_map(char::to_lowercase);
    small
        .filter(|c| *c != '\u{307}')
        .for_each(|c| push_base(out, c));
}

/// A word as it looks, when every letter of it looks like a Latin one: with
/// the letters of other scripts replaced.
fn in_latin(word: &str) -> Option<String> {
    let mut out = String::with_capacity(word.len());
    for c in word.chars() {
        match looks_like(c) {
            Some(latin) => out.push(latin),
            None => {
                let from = out.len();
                lower(&mut out, c.encode_utf8(&mut [0; 4]));
                if !out[from..].is_ascii() {
                    return None;
                }
            }
        }
    }
    Some(out)
}

/// Characters that are not seen, and hyphens that can stand inside a word that
/// is meant to stay whole. A name reads as one word over them, or as two.
fn can_split(c: char) -> bool {
    let seen = c.is_whitespace() || c.is_control();
    !seen && (shown_as_space(c) || unseen(c) || matches!(c, '\u{2010}' | '\u{2011}'))
}

/// The accents and other marks that stand behind their letter. Those of
/// Devanagari are vowels, and stay in a word of that script but for the dot:
/// "ख़" is written "ख" as well.
fn is_dropped(c: char, before: Option<char>) -> bool {
    let devanagari = |c: char| matches!(u32::from(c), 0x900..=0x97F);
    c == '\u{93C}' || (is_mark(c) && !(devanagari(c) && before.is_some_and(devanagari)))
}

/// The small Latin letter that a letter of another script looks like.
fn looks_like(c: char) -> Option<char> {
    #[rustfmt::skip]
    const LIKE: &[(char, &str)] = &[
        // Cyrillic, Greek, Armenian and Cherokee, in this order.
        ('a', "АаӐӑӒӓΑαΆάᎪ"), ('b', "ВвЬьΒβᏴᏏ"), ('c', "СсҪҫϹϲϾͼᏟ"), ('d', "ԀԁδᎠᏧ"),
        ('e', "ЕеЁёЀѐӖӗҼҽΕεΈέᎬ"), ('g', "ԌԍցᏀ"), ('h', "НнҺһҢңΗΉհᎻᏂ"),
        ('i', "ІіЇїӀӏΙιΊίΪϊΐᎥ"), ('j', "ЈјͿϳյᎫ"), ('k', "КкҚқΚκᏦ"), ('l', "ӀӏԼլᏞ"),
        ('m', "МмΜᎷ"), ('n', "ПпΝηήոռ"), ('o', "ОоӦӧΟοΌόσՕօ"), ('p', "РрΡρᏢ"),
        ('q', "ԚԛզԳ"), ('r', "ГгᎡᏒ"), ('s', "ЅѕՏᏚᏕ"), ('t', "ТтҬҭΤτᎢ"),
        ('u', "ՍսυύϋΰμԱ"), ('v', "ѴѵνᏙ"), ('w', "ԜԝωώᎳᏔ"), ('x', "ХхҲҳΧχ"),
        ('y', "УуҮүЎўӮӯΥΎΫγᎩᎽ"), ('z', "ΖᏃ"),
    ];
    if !matches!(u32::from(c), 0x370..=0x58F | 0x13A0..=0x13FF) {
        return None;
    }
    let like = LIKE.iter().find(|(_, letters)| letters.contains(c));
    like.map(|(latin, _)| *latin)
}

/// The ordinary character for one that is the same in another style or width.
fn plain_form(c: char) -> char {
    const NARROW: &str =
        "ヲァィゥェォャュョッーアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン";
    #[rustfmt::skip]
    const STYLED: &[(char, &str)] = &[
        ('a', "ᴀᵃᴬɑ"), ('b', "ʙᵇᴮℬ"), ('c', "ᴄᶜℂℭ"), ('d', "ᴅᵈᴰⅆⅅ"), ('e', "ᴇᵉᴱℯℰⅇ"),
        ('f', "ꜰᶠℱ"), ('g', "ɢᵍᴳɡℊ"), ('h', "ʜʰᴴℎℋℌℍ"), ('i', "ɪⁱᴵℐℑⅈɩ"), ('j', "ᴊʲᴶⅉ"),
        ('k', "ᴋᵏᴷ"), ('l', "ʟˡᴸℓℒ"), ('m', "ᴍᵐᴹℳ"), ('n', "ɴⁿᴺℕ"), ('o', "ᴏᵒᴼℴ"),
        ('p', "ᴘᵖᴾ℘ℙ"), ('q', "ꞯℚ"), ('r', "ʀʳᴿℛℜℝ"), ('s', "ꜱˢ"), ('t', "ᴛᵗᵀ"),
        ('u', "ᴜᵘᵁ"), ('v', "ᴠᵛⱽ"), ('w', "ᴡʷᵂ"), ('x', "ˣ"), ('y', "ʏʸ"), ('z', "ᴢᶻℤℨ"),
    ];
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
        // In brackets, and in squares.
        0x249C..=0x24B5 => Some(letter(code - 0x249C + 26)),
        0x1F130..=0x1F149 => Some(letter(code - 0x1F130)),
        0x1F150..=0x1F169 => Some(letter(code - 0x1F150)),
        0x1F170..=0x1F189 => Some(letter(code - 0x1F170)),
        // Small capitals, raised letters and some that stand for a unit or a
        // set of numbers.
        0x250..=0x2B8 | 0x1D00..=0x1DBF | 0x2071..=0x207F | 0x2100..=0x214F | 0xA720..=0xA7FF => {
            let found = STYLED.iter().find(|(_, styled)| styled.contains(c));
            found.map(|(plain, _)| *plain)
        }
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
        ("a", "àáâãäåāăąǎạảấầẩẫậắằẳẵặªǟǡǻȁȃȧḁẚ"), ("ae", "æǣǽ"), ("b", "ƀḃḅḇ"), ("c", "çćĉċčḉ"),
        ("d", "ďđðḋḍḏḑḓ"), ("dz", "ǆǳ"), ("e", "èéêëēĕėęěẹẻẽếềểễệȅȇȩḕḗḙḛḝ"), ("f", "ḟ"),
        ("ff", "ﬀ"), ("ffi", "ﬃ"), ("ffl", "ﬄ"), ("fi", "ﬁ"), ("fl", "ﬂ"), ("g", "ĝğġģǧǵḡ"),
        ("h", "ĥħȟḣḥḧḩḫẖ"), ("i", "ìíîïĩīĭįıǐỉịȉȋḭḯ"), ("ij", "ĳ"), ("j", "ĵǰ"), ("k", "ķĸǩḱḳḵ"),
        ("l", "ĺļľŀłḷḹḻḽ"), ("lj", "ǉ"), ("m", "ḿṁṃ"), ("n", "ñńņňŉŋǹṅṇṉṋ"), ("nj", "ǌ"),
        ("o", "òóôõöøōŏőǒọỏốồổỗộớờởỡợơºǫǭȍȏȫȭȯȱṍṏṑṓ"), ("oe", "œ"), ("p", "þṕṗ"),
        ("r", "ŕŗřȑȓṙṛṝṟ"), ("s", "śŝşšșſṡṣṥṧṩẛ"), ("ss", "ßẞ"), ("st", "ﬅﬆ"), ("t", "ţťŧțṫṭṯṱẗ"),
        ("u", "ùúûüũūŭůűųǔụủứừửữựưǖǘǚǜȕȗṳṵṷṹṻ"), ("v", "ṽṿ"), ("w", "ŵẁẃẅẇẉẘ"), ("x", "ẋẍ"),
        ("y", "ýÿŷỳỵỷỹȳẏẙ"), ("z", "źżžẑẓẕ"),
    ];
    if !matches!(u32::from(c), 0x80..=0x24F | 0x1E00..=0x1EFF | 0xFB00..=0xFB06) {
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
