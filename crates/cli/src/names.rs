//! Which names of controls say that a control holds a secret.
//!
//! Not every program tells the system that a field is a password field, so
//! presence shows no value of a control with such a name. The names are
//! English, with the common words for a password in German, Spanish, French,
//! Portuguese and Dutch, and the list cannot be complete. It says yes too often rather than
//! too seldom, because then only a value is left out of the badge.

use deskhawk_core::marks::is_mark;

use crate::presence::one_line;

/// Found anywhere in a name, whatever stands between its letters: "Pass
/// word", "pass_word" and "newPassword2" all hold the first one. They are
/// written without accents: see [`plain_letter`].
const STEMS: &[&str] = &[
    "password",
    "passwd",
    "passcode",
    "passphrase",
    "passkey",
    "secret",
    "token",
    "credential",
    "onetime",
    "securitycode",
    "securityanswer",
    "securityquestion",
    "verificationcode",
    "confirmationcode",
    "authenticationcode",
    "authenticatorcode",
    "authcode",
    "accesscode",
    "logincode",
    "recoverycode",
    "backupcode",
    "smscode",
    "apikey",
    "accesskey",
    "privatekey",
    "encryptionkey",
    "recoverykey",
    "signingkey",
    "sshkey",
    "masterkey",
    "seedphrase",
    "recoveryphrase",
    "cardnumber",
    "creditcard",
    "licensekey",
    "licencekey",
    "socialsecurity",
    // German. The second one is the old spelling, whose double s is one
    // letter. The last one is also Dutch.
    "passwort",
    "paswort",
    "kennwort",
    "geheim",
    // Spanish, the second one also Portuguese.
    "contrasena",
    "clave",
    // French.
    "motdepasse",
    "motsdepasse",
    // Portuguese.
    "senha",
    "palavrapasse",
    "palavraspasse",
    // Dutch.
    "wachtwoord",
];

/// Too short for that: "pin" is in "opinion". They count at the start and at
/// the end of a word.
const SHORT: &[&str] = &[
    "pin", "otp", "pwd", "cvv", "cvc", "cvn", "csc", "ssn", "2fa", "mfa",
];

/// Words with a short one at an end that say nothing of a secret.
const ORDINARY: &[&str] = &[
    "backspin",
    "bobbypin",
    "chopin",
    "clothespin",
    "crankpin",
    "hairpin",
    "kingpin",
    "linchpin",
    "pinball",
    "pinboard",
    "pinch",
    "pinched",
    "pincushion",
    "pine",
    "pineapple",
    "ping",
    "pinged",
    "pinging",
    "pinhole",
    "pinion",
    "pink",
    "pinkish",
    "pinky",
    "pinnacle",
    "pinned",
    "pinning",
    "pinot",
    "pinpoint",
    "pinstripe",
    "pint",
    "pinterest",
    "pinto",
    "pinwheel",
    "pinyin",
    "pushpin",
    "sidespin",
    "spin",
    "tailspin",
    "topspin",
    "underpin",
];

/// The same for "pass", which counts as a word and at the end of one.
const PASSES: &[&str] = &[
    "bypass",
    "compass",
    "encompass",
    "overpass",
    "surpass",
    "trespass",
    "underpass",
];

/// Latin letters with an accent or a stroke, by the letter they are read as.
const ACCENTED: &[(char, &str)] = &[
    ('a', "ªàáâãäåæāăąǎǟǡǻȁȃȧḁẚạảấầẩẫậắằẳẵặ"),
    ('b', "ƀḃḅḇ"),
    ('c', "çćĉċčḉ"),
    ('d', "ðďđǆǳḋḍḏḑḓ"),
    ('e', "èéêëēĕėęěȅȇȩḕḗḙḛḝẹẻẽếềểễệ"),
    ('f', "ḟ"),
    ('g', "ĝğġģǧǵḡ"),
    ('h', "ĥħȟḣḥḧḩḫẖ"),
    ('i', "ìíîïĩīĭįıĳǐȉȋḭḯỉị"),
    ('j', "ĵǰ"),
    ('k', "ķĸǩḱḳḵ"),
    ('l', "ĺļľŀłǉḷḹḻḽ"),
    ('m', "ḿṁṃ"),
    ('n', "ñńņňŋǌǹṅṇṉṋ"),
    ('o', "ºòóôõöøōŏőœơǒǫǭȍȏȫȭȯȱṍṏṑṓọỏốồổỗộớờởỡợ"),
    ('p', "þṕṗ"),
    ('r', "ŕŗřȑȓṙṛṝṟ"),
    ('s', "ßśŝşšſșṡṣṥṧṩẛ"),
    ('t', "ţťŧțṫṭṯṱẗ"),
    ('u', "ùúûüũūŭůűųưǔǖǘǚǜȕȗṳṵṷṹṻụủứừửữự"),
    ('v', "ṽṿ"),
    ('w', "ŵẁẃẅẇẉẘ"),
    ('x', "ẋẍ"),
    ('y', "ýÿŷȳẏẙỳỵỷỹ"),
    ('z', "źżžẑẓẕ"),
];

/// Does the name of a control say that it holds a secret?
pub fn names_a_secret(name: &str) -> bool {
    // Characters that are not seen, and marks, do not split or hide a word.
    let name: String = one_line(name, usize::MAX)
        .chars()
        .filter(|c| !is_mark(*c))
        .map(plain_letter)
        .collect();
    if name.chars().any(is_styled) || mixes_scripts(&name) {
        return true;
    }
    // These hyphens can stand inside a word that is meant to stay whole.
    let joined = name.replace(['\u{2010}', '\u{2011}'], "");
    says_secret(&name) || (joined != name && says_secret(&joined))
}

fn says_secret(name: &str) -> bool {
    let lower = name.to_lowercase();
    let squeezed: String = lower.chars().filter(|c| c.is_alphanumeric()).collect();
    if STEMS.iter().any(|stem| squeezed.contains(stem)) {
        return true;
    }
    let parts = parts_of(name);
    name.split(|c: char| !c.is_alphanumeric())
        .any(|word| is_short_word(&word.to_lowercase()) || has_short_run(word) || is_joined(word))
        || parts
            .iter()
            .any(|part| is_short_word(part) || is_in_word(part))
        || is_spelled_out(&parts)
}

/// A word without the digits behind it.
fn bare(word: &str) -> &str {
    word.trim_end_matches(|c: char| c.is_ascii_digit())
}

/// Is this one of the short words itself, or more than one of it?
fn is_short_word(word: &str) -> bool {
    let word = bare(word);
    SHORT.contains(&word) || word.strip_suffix('s').is_some_and(|w| SHORT.contains(&w))
}

/// Does this word start or end with one of the short ones: `userpwd`,
/// `pincode`?
fn is_in_word(word: &str) -> bool {
    let word = bare(word);
    let one = word.strip_suffix('s').unwrap_or(word);
    let known = |words: &[&str]| words.contains(&word) || words.contains(&one);
    let short = SHORT
        .iter()
        .any(|s| word.starts_with(s) || word.ends_with(s) || one.ends_with(s));
    (short && !known(ORDINARY)) || (word.ends_with("pass") && !known(PASSES))
}

/// Does a run of capitals and digits, which ends where small letters begin,
/// end with a short word: `PINcode`, `ATMPINcode`, `2FAcode`? It is not known
/// whether its last capital belongs to what follows, as in `PINCode`, so this
/// counts besides the parts of the word.
fn has_short_run(word: &str) -> bool {
    word.split(char::is_lowercase)
        .map(str::to_lowercase)
        .any(|run| SHORT.iter().any(|s| run.ends_with(s)))
}

/// Does a word that was written together start or end with a short one, for
/// all its capitals: `pInCode`? Not where that is an ordinary word of it, as
/// in `PinnedItems`.
fn is_joined(word: &str) -> bool {
    let parts = parts_of(word);
    let ordinary = |part: Option<&String>| part.is_some_and(|p| ORDINARY.contains(&bare(p)));
    let whole = word.to_lowercase();
    let whole = bare(&whole);
    parts.len() > 1
        && SHORT.iter().any(|s| {
            (whole.starts_with(s) && !ordinary(parts.first()))
                || (whole.ends_with(s) && !ordinary(parts.last()))
        })
}

/// Are the letters of a short word written one by one: "P.I.N."?
fn is_spelled_out(parts: &[String]) -> bool {
    parts
        .split(|part| part.chars().count() != 1)
        .map(|letters| letters.concat())
        .any(|run| SHORT.iter().any(|s| run.contains(s)))
}

/// A letter as it is read: without the width of a letter that is as wide as a
/// Chinese one, and without its accent.
fn plain_letter(c: char) -> char {
    let c = match u32::from(c) {
        wide @ 0xFF01..=0xFF5E => char::from_u32(wide - 0xFEE0).unwrap_or(c),
        _ => c,
    };
    if c.is_ascii() {
        return c;
    }
    let lower = c.to_lowercase().next().unwrap_or(c);
    let base = ACCENTED.iter().find(|(_, all)| all.contains(lower));
    match base {
        Some((base, _)) if lower != c => base.to_ascii_uppercase(),
        Some((base, _)) => *base,
        None => c,
    }
}

/// Is this a letter that stands for an ordinary one in another style: small
/// capitals, those for formulas, those in a circle? A name has no use for
/// them but to look like another.
fn is_styled(c: char) -> bool {
    c.is_alphabetic()
        && matches!(u32::from(c),
            0x250..=0x2AF
            | 0x1D00..=0x1DBF
            | 0x2100..=0x214F
            | 0x2460..=0x24FF
            | 0x2C60..=0x2C7F
            | 0xA720..=0xA7FF
            | 0x1D400..=0x1D7FF
            | 0x1F100..=0x1F1FF)
}

/// The scripts with letters that look like Latin ones, and one for all others.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Script {
    Latin,
    Greek,
    Cyrillic,
    Armenian,
    Cherokee,
    Other,
}

fn script_of(c: char) -> Script {
    match u32::from(c) {
        0..=0x24F | 0x1E00..=0x1EFF => Script::Latin,
        0x370..=0x3FF | 0x1F00..=0x1FFF => Script::Greek,
        0x400..=0x52F | 0x1C80..=0x1C8F | 0xA640..=0xA69F => Script::Cyrillic,
        0x530..=0x58F => Script::Armenian,
        0x13A0..=0x13FF | 0xAB70..=0xABBF => Script::Cherokee,
        _ => Script::Other,
    }
}

/// Are there letters of two scripts in one word? A letter of another script
/// can look like a Latin one, and then the word is not what it seems.
fn mixes_scripts(name: &str) -> bool {
    name.split(|c: char| !c.is_alphanumeric()).any(|word| {
        let mut scripts = word.chars().filter(|c| c.is_alphabetic()).map(script_of);
        let first = scripts.next();
        scripts.any(|script| Some(script) != first)
    })
}

/// The words of a name in lower case, also those written together with a
/// capital at the start of each, and without digits after a word:
/// `txtPin2` is "txt" and "pin", `PINCode` is "pin" and "code".
fn parts_of(name: &str) -> Vec<String> {
    let letters: Vec<char> = name.chars().collect();
    let mut parts = vec![String::new()];
    for (i, &c) in letters.iter().enumerate() {
        let before = i.checked_sub(1).map(|i| letters[i]);
        let after = letters.get(i + 1);
        let starts = before.is_some_and(|before| {
            (c.is_uppercase() && before.is_lowercase())
                || (c.is_uppercase()
                    && before.is_uppercase()
                    && after.is_some_and(|after| after.is_lowercase()))
                || (c.is_numeric() && before.is_alphabetic())
                || (c.is_uppercase()
                    && before.is_numeric()
                    && after.is_some_and(|a| a.is_lowercase()))
        });
        if starts || !c.is_alphanumeric() {
            parts.push(String::new());
        }
        if c.is_alphanumeric() {
            if let Some(part) = parts.last_mut() {
                part.extend(c.to_lowercase());
            }
        }
    }
    parts.retain(|part| !part.is_empty());
    parts
}
