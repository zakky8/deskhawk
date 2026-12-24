//! Which items of a menu close the window or end its program.
//!
//! `menu` refuses them, as `invoke` and `click` refuse the window's own
//! Close button. What tells such an item is its name, the shortcut shown for
//! it, or the id the system gives it. A program can call it anything, so one
//! that none of the three tells is pressed like any other.

use crate::{Element, Error, WindowInfo};

#[path = "closing_words.rs"]
mod closing_words;

use closing_words::{
    ALL, AND, AND_UNSPACED, BESIDE, CLOSE, END, INSIDE, LEAVE, NAMES, SAVE, SMALL, TAB, THING,
    WHEN, WINDOW,
};

/// Key chords that end a program, close its window, or close a tab of it,
/// which can be the last one. Terminals use those with Shift.
#[rustfmt::skip]
const CHORDS: &[&str] = &[
    "alt+f4", "ctrl+q", "ctrl+shift+q", "ctrl+w", "ctrl+shift+w", "ctrl+f4",
    "cmd+q", "cmd+alt+q", "cmd+w", "cmd+shift+w", "cmd+alt+w",
];

/// The modifier keys in the order in which [`CHORDS`] has them. Each is
/// named as `key` names it, then as programs do in their menus.
#[rustfmt::skip]
const MODIFIERS: &[&[&str]] = &[
    &["cmd", "command"],
    &["ctrl", "control", "strg", "primary"],
    &["alt"],
    &[
        "shift", "umschalt", "umschalttaste", "maj", "mayús", "maiusc", "skift", "vaihto",
        "üstkrktr",
    ],
    &["win", "super", "meta"],
];

/// The ids the systems themselves give to such an item: the actions of a
/// Mac program's own menu, and the Close command of a Windows window menu.
/// Windows 11 gives the number of the command alone.
const IDS: &[&str] = &["performClose:", "terminate:", "61536", "Item 61536"];

/// What can stand around a shortcut or a key behind a name.
const BRACKETS: &[char] = &['(', ')', '[', ']', '\u{ff08}', '\u{ff09}'];

/// The Mac item that hides the windows of every other program: its id, and
/// its chord for a program that gives it another one.
const HIDE_OTHERS: (&str, &str) = ("hideOtherApplications:", "cmd+alt+h");

/// The refusal of an item that would close the window or end its program,
/// told by its name, by the shortcut shown for it (`shortcut`, or behind the
/// name), or by the system's own id. It says how to do that on purpose: with
/// the item's own shortcut, which does what the item does and no more, else
/// with `chord`. An item that hides the windows of all other programs is
/// refused as well: they are not this step's to touch.
pub fn close_refusal(
    item: &Element,
    shortcut: &str,
    window: &WindowInfo,
    chord: &str,
) -> Option<String> {
    let (name, behind) = split_name(&item.name);
    let told = [shortcut, behind];
    let hides = |text: &&str| chords(text).iter().any(|chord| chord == HIDE_OTHERS.1);
    if item.aid == HIDE_OTHERS.0 || told.iter().any(hides) {
        return Some(format!(
            "{} hides the windows of every other program, and a step is for one window",
            item.r
        ));
    }
    // Strokes that follow one another have a comma between them. None of
    // them does it alone, and `key` presses one.
    let shortcuts = || told.iter().flat_map(|text| text.split(';'));
    let closes = |chord: &String| CHORDS.contains(&chord.as_str());
    let by = if IDS.contains(&item.aid.as_str()) {
        "id"
    } else if shortcuts().any(|text| chords(text).iter().all(closes)) {
        "shortcut"
    } else if closes_by_name(name, window) {
        "name"
    } else {
        return None;
    };
    let alone = shortcuts().filter(|text| !text.contains(','));
    let own = alone.flat_map(chords).rev().find(|chord| closes_too(chord));
    Some(format!(
        "{} can close the whole window or end the program, going by its {by}; to do that on purpose: focus 0x{:x}, then key {}",
        item.r,
        window.id,
        own.as_deref().unwrap_or(chord)
    ))
}

/// The refusal of an item whose shortcut the program did not tell, or not in
/// time.
pub fn cannot_tell(item: &Element) -> String {
    format!(
        "the program did not say which shortcut {} has, so it cannot be told whether it closes the window; try again",
        item.r
    )
}

/// The same when the question itself failed: the item is gone, for example,
/// or the program answered with an error.
pub fn cannot_ask(item: &Element, e: &Error) -> String {
    format!(
        "which shortcut {} has could not be told ({}), so it cannot be told whether it closes the window; try once more",
        item.r, e.message
    )
}

/// Are the two names the same to a person? Case, the dots at the end, the
/// key that is marked in a name and the shortcut behind it do not matter.
pub fn same_name(a: &str, b: &str) -> bool {
    bare_name(split_name(a).0) == bare_name(split_name(b).0)
}

/// The name and the shortcut behind it: after a tab, or where some programs
/// put it ("Close Window Alt+F4", "Close (Ctrl+W)").
fn split_name(name: &str) -> (&str, &str) {
    if let Some(split) = name.split_once('\t') {
        return split;
    }
    let mut starts = name
        .char_indices()
        .filter(|(_, c)| c.is_whitespace() || BRACKETS.contains(c));
    let shortcut = starts.find(|(at, _)| is_shortcut(&name[*at..]));
    shortcut.map_or((name, ""), |(at, _)| name.split_at(at))
}

/// A name without the key that some programs show behind it, where that key
/// alone is the shortcut: "Close (Esc)", "Close F10".
fn without_lone_key(name: &str) -> &str {
    let between = |c: char| c.is_whitespace() || BRACKETS.contains(&c);
    let is_key = |key: &str| {
        let key = key.to_lowercase();
        let number = key.strip_prefix('f').and_then(|n| n.parse::<u8>().ok());
        matches!(key.as_str(), "esc" | "escape") || number.is_some_and(|n| (1..=24).contains(&n))
    };
    match name.trim_end_matches(between).rsplit_once(between) {
        Some((before, key)) if is_key(key) => before,
        _ => name,
    }
}

/// A name in lower case, without the dots at its end, without the mark of
/// its key ("E&xit") and without the key in brackets that some languages put
/// there: "終了(X)". An "&" between two words is the word it stands for.
pub(crate) fn bare_name(name: &str) -> String {
    let name = name.replace("&&", " & ").replace(" & ", " and ");
    let marked: String = name.chars().filter(|c| !matches!(c, '&' | '_')).collect();
    let mut name = marked.trim().trim_end_matches(['.', '\u{2026}']).trim_end();
    if let Some(open) = name.rfind(['(', '\u{ff08}']) {
        let inside = name[open..].trim_matches(BRACKETS);
        if inside.chars().count() == 1 && inside.is_ascii() {
            name = name[..open].trim_end();
        }
    }
    let words: Vec<String> = name.split_whitespace().map(str::to_lowercase).collect();
    // The dot that Turkish capitals leave behind in lower case.
    words.join(" ").replace('\u{307}', "")
}

/// The name as it reads when an "&" or a "_" that could mark a key stands
/// between two words instead: "Save&Exit", "close_window". That is told by
/// the word behind an "&", when it begins with a capital, or by both words,
/// when they are known here. In "E&xit" and "F&ix" neither is so. For a "_"
/// every word of the name has to be known: "2 close_window" can be a file.
fn with_words_apart(name: &str) -> String {
    let known = |word: &str| {
        let word = word.to_lowercase();
        let lists = [CLOSE, LEAVE, END, WINDOW, TAB, ALL, SAVE, BESIDE];
        word == "and" || lists.iter().any(|list| list.contains(&word.as_str()))
    };
    let begins = |before: &str, behind: &str| {
        let mut letters = behind.chars();
        letters.next().is_some_and(char::is_uppercase)
            && (!before.ends_with(char::is_uppercase)
                || letters.next().is_some_and(char::is_lowercase))
    };
    let mut apart = String::new();
    let mut from = 0;
    for (at, _) in name.match_indices('&') {
        let other = |c: char| !c.is_alphanumeric();
        let before = name[..at].rsplit(other).next().unwrap_or_default();
        let behind = name[at + 1..].split(other).next().unwrap_or_default();
        let both = known(before) && known(behind);
        if both || (!before.is_empty() && begins(before, behind)) {
            apart.push_str(&name[from..at]);
            apart.push_str(" and ");
            from = at + 1;
        }
    }
    apart.push_str(&name[from..]);
    let spaced = apart.replace('_', " ");
    if words(&bare_name(&spaced)).into_iter().all(known) {
        return spaced;
    }
    apart
}

/// Is this the name of a file? Its kind stands right behind a dot.
fn names_a_file(name: &str) -> bool {
    let mut dots = name.match_indices('.');
    dots.any(|(at, _)| name[at + 1..].starts_with(char::is_alphanumeric))
}

/// The words of a name, whatever stands between them.
fn words(name: &str) -> Vec<&str> {
    let words = name.split(|c: char| !c.is_alphanumeric());
    words.filter(|word| !word.is_empty()).collect()
}

/// Does the name say it, in either way in which it can be read?
fn closes_by_name(name: &str, window: &WindowInfo) -> bool {
    // Where a sign that marks a key is meant as itself, it is there twice.
    let name = without_lone_key(name).replace("&&", " & ");
    // In the name of a file a "_" is a part of it and joins no words.
    let name = if names_a_file(&name) {
        name.replace('_', "")
    } else {
        name.replace("__", " ")
    };
    says_it(&name, window) || says_it(&with_words_apart(&name), window)
}

fn says_it(name: &str, window: &WindowInfo) -> bool {
    let name = bare_name(name);
    let words = words(&name);
    let by_word = |at: usize| {
        let mut rest = words.clone();
        let verb = rest.remove(at);
        let before = at.checked_sub(1).map(|at| words[at]);
        let behind = words.get(at + 1).copied();
        if is_unspaced(verb)
            || before.is_some_and(|word| WHEN.contains(&word))
            || behind.is_some_and(|word| THING.contains(&word))
        {
            return false;
        }
        // At one end of the name: "Apply and Close", "Close and Apply".
        let joined = match (before, behind) {
            (Some(word), None) | (None, Some(word)) => is_and(word, verb),
            _ => false,
        };
        if joined {
            return true;
        }
        rest.retain(|word| !SMALL.contains(word));
        let all = |lists: &[&[&str]]| {
            let known = |word: &&str| lists.iter().any(|list| list.contains(word));
            rest.iter().all(known)
        };
        let named = rest.iter().any(|word| is_window(word));
        meant(verb, named, is_program(&rest, window), all)
    };
    NAMES.contains(&name.as_str())
        || (0..words.len()).any(by_word)
        || closes_in_one_word(&name, window)
}

/// Does this word join the verb to something else that is done?
fn is_and(word: &str, verb: &str) -> bool {
    let verbs = |list: &[&str]| list.contains(&verb);
    if word == "and" {
        return verbs(CLOSE) || verbs(END);
    }
    AND.iter().any(|(and, list)| *and == word && verbs(list))
}

/// A word for a window or a program, or one that ends with such a word, as
/// many languages put them together ("Inkognitofenster").
fn is_window(word: &str) -> bool {
    let long = |known: &&&str| known.chars().count() > 4;
    WINDOW.contains(&word)
        || WINDOW
            .iter()
            .filter(long)
            .any(|known| word.ends_with(known))
}

/// Is this a word of a language that puts no space between words, or not
/// between all of them?
fn is_unspaced(word: &str) -> bool {
    word.chars().any(|c| c >= '\u{1100}')
}

/// The same for those languages: the verb can be anywhere in the name, and
/// what it is about is what is left of it.
fn closes_in_one_word(name: &str, window: &WindowInfo) -> bool {
    let unspaced = |word: &&&str| is_unspaced(word);
    // What is left of a text without the words of these lists.
    let without = |text: &str, lists: &[&[&str]]| {
        let mut known: Vec<&&str> = lists.iter().copied().flatten().filter(unspaced).collect();
        // A longer word can have a shorter one in it.
        known.sort_by_key(|word| std::cmp::Reverse(word.len()));
        let left = known
            .iter()
            .fold(text.to_string(), |text, word| text.replace(**word, " "));
        words(&left).join(" ")
    };
    let verbs = CLOSE.iter().chain(LEAVE).chain(END);
    verbs.filter(unspaced).any(|verb| {
        let Some((before, behind)) = name.split_once(verb) else {
            return false;
        };
        let (before, behind) = (before.trim(), behind.trim());
        let mut and = AND_UNSPACED.iter();
        if (CLOSE.contains(verb) || END.contains(verb))
            && and.any(|and| {
                (behind.is_empty() && before.ends_with(and))
                    || (before.is_empty() && behind.starts_with(and))
            })
        {
            return true;
        }
        let rest = format!("{before} {behind}");
        // What a name is about comes last in it: a message of a program is
        // not the program.
        let named = WINDOW.iter().filter(unspaced).any(|word| {
            let behind = rest.rsplit_once(*word).map(|(_, behind)| behind);
            let known = [WINDOW, TAB, ALL, SAVE, BESIDE, SMALL];
            behind.is_some_and(|behind| without(behind, &known).is_empty())
        });
        let program = is_program(&words(&without(&rest, &[SMALL])), window);
        let all = |lists: &[&[&str]]| {
            let lists: Vec<&[&str]> = lists.iter().copied().chain([SMALL]).collect();
            without(&rest, &lists).is_empty()
        };
        meant(verb, named, program, all)
    })
}

/// Does the verb mean the window or the program? `named` says whether one of
/// them is named, `program` whether the program is by its own name, and
/// `all` whether nothing is named but words of these lists.
fn meant(verb: &str, named: bool, program: bool, all: impl Fn(&[&[&str]]) -> bool) -> bool {
    if CLOSE.contains(&verb) {
        // Some programs say it in two languages at once.
        return named || program || all(&[ALL, TAB, SAVE, BESIDE, CLOSE]);
    }
    if LEAVE.contains(&verb) {
        return program || all(&[]) || !all(&[INSIDE]);
    }
    END.contains(&verb) && (program || all(&[WINDOW, SAVE, BESIDE, ALL]))
}

/// Are these words the name of the program the window belongs to? Its title
/// tells that too, mostly in its last part ("todo.txt - Fine Notes").
fn is_program(rest: &[&str], window: &WindowInfo) -> bool {
    if rest.is_empty() {
        return false;
    }
    let (app, title) = (window.app.to_lowercase(), window.title.to_lowercase());
    let title = title.replace(['\u{2013}', '\u{2014}', '|'], "-");
    let parts: Vec<&str> = title.split(" - ").collect();
    let is = |name: &str| words(name) == rest;
    let last = parts.last().map(|part| words(part)).unwrap_or_default();
    let long_enough = rest.iter().map(|word| word.chars().count()).sum::<usize>() > 2;
    is(&app)
        || is(app.trim_end_matches(".exe"))
        || parts.iter().any(|part| is(part))
        || (parts.len() > 1 && long_enough && last.windows(rest.len()).any(|run| run == rest))
}

/// Which of the [`MODIFIERS`] this is, by its place there.
fn modifier(name: &str) -> Option<usize> {
    MODIFIERS.iter().position(|names| names.contains(&name))
}

/// The chords in a text such as "Ctrl+Q, Alt+F4" or "q;<Alt>f:q;<Primary>q",
/// each with its modifiers first and in one order: GTK writes "Shift+Ctrl+W".
fn chords(text: &str) -> Vec<String> {
    const SIGNS: &[(char, &str)] = &[
        ('<', ""),
        ('>', "+"),
        ('\u{2318}', "cmd+"),
        ('\u{2303}', "ctrl+"),
        ('\u{2325}', "alt+"),
        ('\u{21e7}', "shift+"),
    ];
    let text = text.trim().trim_matches(BRACKETS);
    let mut text: String = text.to_lowercase().split_whitespace().collect();
    for (sign, name) in SIGNS {
        text = text.replace(*sign, name);
    }
    let chord = |text: &str| {
        let mut keys: Vec<&str> = text.split('+').collect();
        // "Alt-F4", as some write it.
        if let (1, Some((first, key))) = (keys.len(), text.split_once('-')) {
            if modifier(first).is_some() && !key.is_empty() {
                keys = vec![first, key];
            }
        }
        keys.sort_by_key(|key| modifier(key).unwrap_or(MODIFIERS.len()));
        let named = keys
            .iter()
            .map(|key| modifier(key).map_or(*key, |at| MODIFIERS[at][0]));
        named.collect::<Vec<&str>>().join("+")
    };
    text.split([';', ',']).map(chord).collect()
}

/// Is this nothing but chords, each with modifiers and one key?
fn is_shortcut(text: &str) -> bool {
    let is_chord = |chord: &String| {
        let mut keys = chord.split('+').skip_while(|key| modifier(key).is_some());
        chord.contains('+')
            && modifier(chord.split('+').next().unwrap_or_default()).is_some()
            && keys.next().is_some_and(|key| !key.is_empty())
            && keys.next().is_none()
    };
    chords(text).iter().all(is_chord)
}

/// Does pressing this do what the item does? It has to be one that `key`
/// can press: at least one modifier, and one key. Alt with a letter is not
/// taken, because programs tell the letter that is marked in a name in this
/// way too, and that one works only while the menu shows.
fn closes_too(text: &str) -> bool {
    let plain = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric());
    let marked = text.strip_prefix("alt+").is_some_and(|key| key.len() == 1);
    is_shortcut(text) && text.split('+').all(plain) && !marked
}

#[cfg(test)]
#[path = "closing_tests.rs"]
mod tests;
