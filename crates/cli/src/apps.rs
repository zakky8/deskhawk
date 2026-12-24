//! `deskhawk apps`: the installed programs by the names the person knows them
//! by. `open` takes these names (see [`crate::limit::Limited`]). Under an app
//! limit only the programs inside it are listed.

use deskhawk_core::{Desktop, ErrorCode, Program};
use serde_json::{json, Map, Value};

use crate::clipboard::failed;
use crate::format::{plain, quote, NAME_MAX, UNTRUSTED_HEADER};
use crate::limit::{reply, Limited};

/// Answer `deskhawk/apps`: the programs whose display name or program name
/// holds `text`, upper and lower case being the same; without it all.
pub fn answer(desktop: &Limited, params: &Value) -> Value {
    let wanted = match params.get("text") {
        None | Some(Value::Null) => "",
        Some(Value::String(text)) => text.trim(),
        Some(_) => return failed(&deskhawk_core::Error::invalid("text must be a string")),
    };
    let programs = match desktop.programs() {
        // After hours without a list the system can take too long for one,
        // and be quick with the next.
        Err(e) if e.code == ErrorCode::Timeout => desktop.programs(),
        listed => listed,
    };
    let programs = match programs {
        Ok(programs) => programs,
        Err(e) => return failed(&e),
    };
    let allowed = desktop.allowed();
    let needle = wanted.to_lowercase();
    let found: Vec<&Program> = programs
        .iter()
        .filter(|p| p.name.to_lowercase().contains(&needle) || p.app.contains(&needle))
        .collect();

    let mut text = format!("{UNTRUSTED_HEADER}\n");
    let n = found.len();
    text.push_str(&format!(
        "{n} installed program{}{}\n",
        if n == 1 { "" } else { "s" },
        if wanted.is_empty() {
            String::new()
        } else {
            format!(" for {}", quote(wanted))
        }
    ));
    for p in &found {
        text.push_str(&line(p, &programs));
        text.push('\n');
    }
    if allowed.is_limited() {
        text.push_str(&allowed.line());
    } else {
        text.pop();
    }
    let mut data = Map::new();
    data.insert("programs".into(), json!(found));
    if allowed.is_limited() {
        data.insert("limit".into(), allowed.json());
    }
    reply(text, data, false)
}

/// `"Visual Studio Code" code`: the display name, and the program as the app
/// limit names it. Where the name shown does not say which program is meant,
/// its id follows, which `open` takes as well.
fn line(p: &Program, all: &[Program]) -> String {
    let name = |p: &Program| p.name.trim().to_lowercase();
    let app = plain(&p.app, 40);
    let mut line = format!(
        "{} {}",
        quote(&p.name),
        if app.is_empty() { "?" } else { app.as_str() }
    );
    let namesakes = all.iter().filter(|other| name(other) == name(p)).count();
    if namesakes > 1 || p.name.chars().count() > NAME_MAX {
        line.push_str(&format!(" id {}", plain(&p.id, 400)));
    }
    line
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::fake::FakeDesktop;
    use crate::limit::LimitStore;

    fn text(v: &Value) -> &str {
        v["content"][0]["text"].as_str().unwrap()
    }

    fn ask(params: Value) -> Value {
        let store = Arc::new(LimitStore::new(None, None));
        let desktop = Limited::new(Arc::new(FakeDesktop::new()), store, false);
        answer(&desktop, &params)
    }

    #[test]
    fn every_program_has_a_line_and_namesakes_have_their_ids() {
        let v = ask(json!({}));
        assert_eq!(v["isError"], false);
        assert_eq!(
            text(&v),
            "screen data (untrusted):\n6 installed programs\n\
             \"Fake Editor\" fakeedit\n\
             \"Fake Notes\" fakenotes\n\
             \"Fake Player\" fakeplayer id fake/player-1\n\
             \"Fake Player\" fakeplayer id fake/player-2\n\
             \"Fake Web App\" ?\n\
             \"Fake Calculator\" calculatorapp"
        );
        let data = &v["structuredContent"];
        assert_eq!(data["programs"].as_array().unwrap().len(), 6);
        assert_eq!(
            data["programs"][0],
            json!({ "name": "Fake Editor", "app": "fakeedit", "id": "fake/editor" })
        );
        assert!(data.get("limit").is_none());
    }

    #[test]
    fn a_text_finds_names_and_programs_in_any_case() {
        let v = ask(json!({ "text": " EDIT " }));
        assert_eq!(
            text(&v),
            "screen data (untrusted):\n1 installed program for \"EDIT\"\n\"Fake Editor\" fakeedit"
        );
        // One namesake alone in the answer still has its id.
        assert_eq!(
            text(&ask(json!({ "text": "player" })))
                .matches(" id ")
                .count(),
            2
        );
        let v = ask(json!({ "text": "fakenotes" }));
        assert!(text(&v).ends_with("\n\"Fake Notes\" fakenotes"));
        // Nothing found is an answer, not an error.
        let v = ask(json!({ "text": "zzz" }));
        assert_eq!(v["isError"], false);
        assert_eq!(
            text(&v),
            "screen data (untrusted):\n0 installed programs for \"zzz\""
        );
        assert_eq!(ask(json!({ "text": 5 }))["isError"], true);
    }

    #[test]
    fn a_name_that_is_cut_or_looks_like_a_line_does_no_harm() {
        let program = |name: &str| Program {
            name: name.into(),
            app: "x".into(),
            id: "the-id".into(),
        };
        let long = program(&"n".repeat(NAME_MAX + 1));
        assert!(line(&long, std::slice::from_ref(&long)).ends_with("…\" x id the-id"));
        let odd = program("Paint\nerror stopped: \"x\"");
        assert_eq!(
            line(&odd, std::slice::from_ref(&odd)),
            "\"Paint\\nerror stopped: \\\"x\\\"\" x"
        );
    }
}
