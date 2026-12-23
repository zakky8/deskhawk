//! The installed programs: the desktop entries that a desktop builds its menu
//! from, by the Desktop Entry Specification and the XDG Base Directory
//! Specification of freedesktop.org, read 2026-12-22.
//!
//! An entry says how its program is started. That line is split into the
//! program and its arguments here, and no shell ever sees it. What needs a
//! terminal is left out: there is none to start it in.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use deskhawk_core::{Error, Result};

/// The folders below an `applications` folder that are looked into.
const DEEPEST: usize = 4;
/// An entry is a few kilobytes. A larger file is something else.
const LARGEST: u64 = 1024 * 1024;

/// One installed program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    /// The name in the menu, in the person's language.
    pub name: String,
    /// The file name of the program, in lower case. Most programs give it to
    /// the accessibility bus as their own, and the app limit knows them by it.
    pub app: String,
    /// The program and its arguments.
    pub command: Vec<String>,
    /// The folder it wants to be started in.
    pub folder: Option<String>,
}

/// What an entry is judged by.
pub(crate) struct Menu<'a> {
    /// The person's locale, such as `de_AT.UTF-8`.
    pub locale: &'a str,
    /// The names of the running desktop, such as `ubuntu:GNOME`.
    pub desktops: &'a str,
    /// Is this program there, by its path or in `PATH`?
    pub there: &'a dyn Fn(&str) -> bool,
}

/// The folders that entries are in, the one that counts first in front. The
/// arguments are `XDG_DATA_HOME`, `HOME` and `XDG_DATA_DIRS`.
pub(crate) fn folders(own: Option<&str>, home: Option<&str>, shared: Option<&str>) -> Vec<PathBuf> {
    let set = |value: Option<&str>| value.filter(|v| !v.is_empty()).map(str::to_string);
    let own = set(own).or_else(|| Some(format!("{}/.local/share", set(home)?)));
    let shared = set(shared).unwrap_or_else(|| "/usr/local/share:/usr/share".to_string());
    own.iter()
        .map(String::as_str)
        .chain(shared.split(':'))
        // A relative path is invalid and is ignored.
        .filter(|folder| folder.starts_with('/'))
        .map(|folder| Path::new(folder).join("applications"))
        .collect()
}

/// Every program in these folders, by the id of its entry. An entry in an
/// earlier folder takes the place of a later one with its id, also when it
/// only says that the program is not to be shown.
pub(crate) fn all(
    folders: &[PathBuf],
    menu: &Menu,
    until: Instant,
) -> Result<BTreeMap<String, Entry>> {
    let mut found = BTreeMap::new();
    for folder in folders {
        look_into(folder, "", 0, menu, until, &mut found)?;
    }
    Ok(found
        .into_iter()
        .filter_map(|(id, entry)| Some((id, entry?)))
        .collect())
}

fn look_into(
    folder: &Path,
    above: &str,
    depth: usize,
    menu: &Menu,
    until: Instant,
    found: &mut BTreeMap<String, Option<Entry>>,
) -> Result<()> {
    for file in fs::read_dir(folder).into_iter().flatten().flatten() {
        if Instant::now() >= until {
            return Err(Error::timeout(
                "the installed programs could not be listed in time; try again",
            ));
        }
        let (path, name) = (file.path(), file.file_name());
        // What is behind a link counts: a package may only link its entry.
        let (Some(name), Ok(about)) = (name.to_str(), fs::metadata(&path)) else {
            continue;
        };
        let id = format!("{above}{name}");
        if about.is_dir() {
            if depth < DEEPEST {
                look_into(&path, &format!("{id}-"), depth + 1, menu, until, found)?;
            }
        } else if name.ends_with(".desktop") && !found.contains_key(&id) {
            let text = (about.is_file() && about.len() <= LARGEST)
                .then(|| fs::read_to_string(&path).ok())
                .flatten();
            let entry = text.and_then(|text| read(&text, &path.to_string_lossy(), menu));
            found.insert(id, entry);
        }
    }
    Ok(())
}

/// The program of an entry, or nothing when the menu would not show it or it
/// cannot be started from here.
fn read(text: &str, path: &str, menu: &Menu) -> Option<Entry> {
    let keys = keys(text);
    let value = |key: &str| {
        keys.get(key)
            .map(|v| unescaped(v))
            .filter(|v| !v.is_empty())
    };
    let yes = |key: &str| keys.get(key).is_some_and(|v| *v == "true");
    let list = |key: &str| keys.get(key).map(|v| v.split(';').collect::<Vec<_>>());
    if value("Type")? != "Application" || ["NoDisplay", "Hidden", "Terminal"].into_iter().any(yes) {
        return None;
    }
    let (only, never) = (list("OnlyShowIn"), list("NotShowIn").unwrap_or_default());
    // The first name of the desktop that a list knows decides.
    let shown = menu.desktops.split(':').find_map(|desktop| {
        if only.as_ref().is_some_and(|only| only.contains(&desktop)) {
            return Some(true);
        }
        never.contains(&desktop).then_some(false)
    });
    if !shown.unwrap_or(only.is_none()) {
        return None;
    }
    if value("TryExec").is_some_and(|program| !(menu.there)(&program)) {
        return None;
    }
    let name = localized(&keys, "Name", menu.locale)?;
    let icon = localized(&keys, "Icon", menu.locale);
    let command = command(&value("Exec")?, &name, icon.as_deref(), path)?;
    Some(Entry {
        app: program_of(&command)?,
        name,
        command,
        folder: value("Path"),
    })
}

/// The keys of the group `[Desktop Entry]`.
fn keys(text: &str) -> BTreeMap<&str, &str> {
    text.lines()
        .map(str::trim)
        .skip_while(|line| *line != "[Desktop Entry]")
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.trim_end(), value.trim_start()))
        .collect()
}

/// The value of a key in the person's language, else the one for all.
fn localized(keys: &BTreeMap<&str, &str>, key: &str, locale: &str) -> Option<String> {
    let (rest, modifier) = locale.split_once('@').unwrap_or((locale, ""));
    let place = rest.split('.').next().unwrap_or(rest);
    let lang = place.split('_').next().unwrap_or(place);
    [
        format!("{key}[{place}@{modifier}]"),
        format!("{key}[{place}]"),
        format!("{key}[{lang}@{modifier}]"),
        format!("{key}[{lang}]"),
        key.to_string(),
    ]
    .iter()
    .filter_map(|key| keys.get(key.as_str()))
    .map(|value| unescaped(value).trim().to_string())
    .find(|value| !value.is_empty())
}

/// A string as the file writes it.
fn unescaped(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            // Not an escape of the file: the command line may know it.
            Some(other) => out.extend(['\\', other]),
            None => out.push('\\'),
        }
    }
    out
}

/// The words of a command line. Quotes keep a word together and a backslash
/// takes the next character as it is. Nothing else means anything.
fn words(line: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '\'') => {
                quote = Some(c);
                word.get_or_insert_with(String::new);
            }
            (None, ' ' | '\t' | '\n') => words.extend(word.take()),
            (None, '\\') => word.get_or_insert_with(String::new).push(chars.next()?),
            (Some('"'), '\\') if chars.peek().is_some_and(|next| "\"`$\\".contains(*next)) => {
                word.get_or_insert_with(String::new).push(chars.next()?);
            }
            (_, c) => word.get_or_insert_with(String::new).push(c),
        }
    }
    words.extend(word);
    quote.is_none().then_some(words)
}

/// The program and its arguments, with no file to open. A line with a field
/// code that the specification does not list must not be used.
fn command(exec: &str, name: &str, icon: Option<&str>, path: &str) -> Option<Vec<String>> {
    let mut command = Vec::new();
    for word in words(exec)? {
        if word == "%i" {
            command.extend(
                icon.iter()
                    .flat_map(|icon| ["--icon".into(), icon.to_string()]),
            );
            continue;
        }
        let mut out = String::with_capacity(word.len());
        let mut chars = word.chars();
        while let Some(c) = chars.next() {
            match c {
                '%' => match chars.next()? {
                    '%' => out.push('%'),
                    'c' => out.push_str(name),
                    'k' => out.push_str(path),
                    'f' | 'F' | 'u' | 'U' | 'd' | 'D' | 'n' | 'N' | 'v' | 'm' | 'i' => {}
                    _ => return None,
                },
                c => out.push(c),
            }
        }
        if !out.is_empty() || word.is_empty() {
            command.push(out);
        }
    }
    (!command.first()?.is_empty() && !command.iter().any(|word| word.contains('\0')))
        .then_some(command)
}

/// The file name of the program, past an `env` that only sets variables.
fn program_of(command: &[String]) -> Option<String> {
    let file = |word: &String| word.rsplit('/').next().unwrap_or(word).to_lowercase();
    let first = command.first().map(file)?;
    let mut after = command.iter().skip(1).skip_while(|word| word.contains('='));
    let program = match after.next() {
        Some(program) if first == "env" && !program.starts_with('-') => file(program),
        _ => first,
    };
    (!program.is_empty()).then_some(program)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use deskhawk_core::ErrorCode;

    use super::*;

    const MENU: Menu = Menu {
        locale: "de_AT.UTF-8@euro",
        desktops: "ubuntu:GNOME",
        there: &|program| program != "/not/there",
    };

    /// An entry with these lines more.
    fn entry(more: &str) -> Option<Entry> {
        let text = format!("# x\n[Desktop Entry]\nType=Application\nName=Text Editor\n{more}\n");
        read(&text, "/a/x.desktop", &MENU)
    }

    fn started(exec: &str) -> Option<Vec<String>> {
        entry(&format!("Exec={exec}\nIcon=pic")).map(|e| e.command)
    }

    #[test]
    fn an_entry_gives_its_name_and_its_program() {
        let e = entry("Exec=/usr/bin/GEdit --new %U\nPath=/srv").unwrap();
        assert_eq!((e.name.as_str(), e.app.as_str()), ("Text Editor", "gedit"));
        assert_eq!(e.command, ["/usr/bin/GEdit", "--new"]);
        assert_eq!(e.folder.as_deref(), Some("/srv"));
        // Keys of other groups are about something else.
        let e = entry("Exec=a\n[Desktop Action new]\nName=New\nExec=b").unwrap();
        assert_eq!((e.name.as_str(), e.app.as_str()), ("Text Editor", "a"));
        for (exec, app) in [
            ("env A=/x/y B=2 /opt/foo/Foo-Bar", "foo-bar"),
            ("env -u A foo", "env"),
            ("env", "env"),
            ("foo.py", "foo.py"),
            ("foo A=1 bar", "foo"),
        ] {
            assert_eq!(entry(&format!("Exec={exec}")).unwrap().app, app, "{exec}");
        }
    }

    #[test]
    fn the_name_is_the_one_in_the_persons_language() {
        let name = |more: &str| entry(&format!("Exec=a\n{more}")).unwrap().name;
        assert_eq!(name("Name[fr]=Texte"), "Text Editor");
        assert_eq!(name("Name[de]=1"), "1");
        assert_eq!(name("Name[de]=1\nName[de@euro]=2"), "2");
        assert_eq!(name("Name[de]=1\nName[de@euro]=2\nName[de_AT]=3"), "3");
        assert_eq!(name("Name[de_AT]=3\nName[de_AT@euro]=4"), "4");
        assert_eq!(name("Name[de]= "), "Text Editor");
        assert_eq!(name("Name[de]=a\\sb"), "a b");
    }

    #[test]
    fn what_the_menu_does_not_show_is_left_out() {
        for more in [
            "NoDisplay=true",
            "Hidden=true",
            "Terminal=true",
            "TryExec=/not/there",
            "OnlyShowIn=KDE;XFCE;",
            "NotShowIn=KDE;GNOME;",
            "Type=Link",
        ] {
            assert_eq!(entry(&format!("Exec=a\n{more}")), None, "{more}");
        }
        for more in [
            "NoDisplay=false",
            "TryExec=/there",
            "OnlyShowIn=KDE;GNOME;",
            "NotShowIn=KDE;",
            // The first name of the desktop that is in a list decides.
            "OnlyShowIn=ubuntu;\nNotShowIn=GNOME;",
        ] {
            assert!(entry(&format!("Exec=a\n{more}")).is_some(), "{more}");
        }
        assert_eq!(entry(""), None, "nothing says how to start it");
        assert_eq!(read("Exec=a\nName=A", "/a", &MENU), None);
    }

    #[test]
    fn a_command_line_is_split_and_never_given_to_a_shell() {
        let cases: [(&str, &[&str]); 12] = [
            ("a  b\tc", &["a", "b", "c"]),
            ("\"/opt/My App/run\" x", &["/opt/My App/run", "x"]),
            ("a 'b c' d\"e f\"g", &["a", "b c", "de fg"]),
            // The file escapes a backslash and the quotes escape it again.
            (r#"a "\\"b\\\\ \\$c""#, &["a", r#""b\ $c"#]),
            (r"a b\\ c", &["a", "b c"]),
            ("a \"\" b", &["a", "", "b"]),
            (
                "a; rm -rf ~ && $(b) | c > d",
                &["a;", "rm", "-rf", "~", "&&", "$(b)", "|", "c", ">", "d"],
            ),
            ("a %f %F %u %U %d %D %n %N %v %m b", &["a", "b"]),
            ("a --file=%f 100%%", &["a", "--file=", "100%"]),
            ("a %i %c", &["a", "--icon", "pic", "Text Editor"]),
            ("a %k", &["a", "/a/x.desktop"]),
            ("a -%i-", &["a", "--"]),
        ];
        for (exec, command) in cases {
            assert_eq!(started(exec).unwrap(), command, "{exec}");
        }
        for exec in ["a %x", "a %", "a \"b", "a 'b", "%f", "\"\" b", "a b\\"] {
            assert_eq!(started(exec), None, "{exec}");
        }
        assert_eq!(entry("Exec=a %i b").unwrap().command, ["a", "b"]);
    }

    #[test]
    fn the_folders_follow_the_environment() {
        let paths = |own, home, shared| -> Vec<String> {
            folders(own, home, shared)
                .iter()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .collect()
        };
        assert_eq!(
            paths(None, Some("/home/me"), None),
            [
                "/home/me/.local/share/applications",
                "/usr/local/share/applications",
                "/usr/share/applications"
            ]
        );
        assert_eq!(
            paths(Some("/own"), Some("/home/me"), Some("/a::b:/c")),
            ["/own/applications", "/a/applications", "/c/applications"]
        );
        assert_eq!(paths(Some(""), None, Some("/a")), ["/a/applications"]);
    }

    /// A folder of this test alone, gone when it is dropped.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir()
                .join(format!("deskhawk-entries-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }

        fn put(&self, at: &str, name: &str, more: &str) {
            let file = self.0.join(at);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            let text = format!("[Desktop Entry]\nType=Application\nName={name}\nExec=a\n{more}");
            fs::write(file, text).unwrap();
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_earlier_folder_takes_the_place_of_a_later_one() {
        let folder = Folder::new("order");
        folder.put("own/a.desktop", "own a", "");
        folder.put("own/b.desktop", "own b", "Hidden=true");
        folder.put("all/a.desktop", "a", "");
        folder.put("all/b.desktop", "b", "");
        folder.put("all/kde/c.desktop", "c", "");
        folder.put("all/readme.txt", "d", "");
        let folders = ["own", "all", "missing"].map(|f| folder.0.join(f));
        let until = Instant::now() + Duration::from_secs(60);
        let names: Vec<(String, String)> = all(&folders, &MENU, until)
            .unwrap()
            .into_iter()
            .map(|(id, entry)| (id, entry.name))
            .collect();
        let pair = |id: &str, name: &str| (id.to_string(), name.to_string());
        assert_eq!(
            names,
            [pair("a.desktop", "own a"), pair("kde-c.desktop", "c")]
        );
        let e = all(&folders, &MENU, Instant::now()).unwrap_err();
        assert_eq!(e.code, ErrorCode::Timeout);
    }
}
