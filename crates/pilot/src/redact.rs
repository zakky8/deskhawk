//! Keys never reach a log, an error or the screen.
//!
//! A key lives in a [`Secret`], which has no `Display` and a `Debug` that
//! prints stars. Every error text that could carry a key (a URL with the key
//! in its query, a header echoed by a server, a provider's error body) passes
//! through [`redact`] before it leaves this crate.

use std::fmt;

/// What replaces a secret in any text.
pub const REDACTED: &str = "[redacted]";

/// An API key. It can be read only through [`Secret::expose`], and that is
/// called only where the key is put on the wire.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The key from an environment variable; `None` when it is unset or blank.
    pub fn from_env(var: &str) -> Option<Self> {
        match std::env::var(var) {
            Ok(v) if !v.trim().is_empty() => Some(Self(v.trim().to_string())),
            _ => None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The key itself. Only for putting it on the wire.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(***)")
    }
}

/// Percent-encode everything but RFC 3986 unreserved characters, for a key
/// that travels in a query string.
pub fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(b as char)
            }
            _ => {
                out.push('%');
                out.push_str(&format!("{b:02X}"));
            }
        }
    }
    out
}

/// Markers after which a credential follows. Matched without regard to case.
const MARKERS: &[&str] = &[
    "key=",
    "access_token=",
    "api_key=",
    "apikey=",
    "token=",
    "bearer ",
    "x-api-key: ",
    "x-api-key:",
    "x-goog-api-key: ",
    "x-goog-api-key:",
    "authorization: ",
    "authorization:",
    "openai-insecure-api-key.",
];

fn ends_token(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '&' | '"' | '\'' | ',' | ')' | '>' | '<' | ';' | '}' | ']'
        )
}

/// Remove every known secret from `text`, and anything that follows a
/// credential marker such as `key=` or `Bearer `, whether known or not.
pub fn redact(text: &str, secrets: &[&Secret]) -> String {
    let mut out = text.to_string();
    for s in secrets {
        let raw = s.expose();
        // Very short values would shred ordinary words; real keys are long.
        if raw.len() >= 6 {
            out = out.replace(raw, REDACTED);
            let enc = percent_encode(raw);
            if enc != raw {
                out = out.replace(&enc, REDACTED);
            }
        }
    }
    scrub_markers(&out)
}

fn scrub_markers(text: &str) -> String {
    // ASCII lower-casing keeps every byte offset where it was.
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        let hit = MARKERS
            .iter()
            .filter(|m| lower[i..].starts_with(**m))
            .max_by_key(|m| m.len());
        match hit {
            Some(m) => {
                let start = i + m.len();
                out.push_str(&text[i..start]);
                let rest = &text[start..];
                let mut end = rest.len();
                for (off, c) in rest.char_indices() {
                    if ends_token(c) {
                        end = off;
                        break;
                    }
                }
                let token = &rest[..end];
                if token.is_empty() || token == REDACTED {
                    out.push_str(token);
                } else if m.trim_end().ends_with("authorization:") {
                    // "Authorization: Bearer xyz": keep the scheme word and
                    // hide the value that follows it.
                    let after = &rest[end..];
                    let value = after.strip_prefix(' ').unwrap_or("");
                    let value_len = value
                        .char_indices()
                        .find(|(_, c)| ends_token(*c))
                        .map_or(value.len(), |(o, _)| o);
                    if value.starts_with(REDACTED) {
                        // Already hidden by the exact match above.
                        out.push_str(token);
                    } else if value_len > 0 {
                        out.push_str(token);
                        out.push(' ');
                        out.push_str(REDACTED);
                        end += 1 + value_len;
                    } else {
                        out.push_str(REDACTED);
                    }
                } else {
                    out.push_str(REDACTED);
                }
                i = start + end;
            }
            None => {
                // Advance by one whole character.
                let c = text[i..].chars().next().unwrap_or(' ');
                out.push(c);
                i += c.len_utf8().max(1);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_never_prints() {
        let s = Secret::new("sk-live-abcdef123456");
        assert_eq!(format!("{s:?}"), "Secret(***)");
        assert!(!format!("{:?}", Some(&s)).contains("abcdef"));
    }

    #[test]
    fn exact_key_is_removed_everywhere() {
        let s = Secret::new("AIzaSyTESTKEY_0123456789");
        let text = "Unable to connect to wss://host/path?key=AIzaSyTESTKEY_0123456789 (AIzaSyTESTKEY_0123456789)";
        let r = redact(text, &[&s]);
        assert!(!r.contains("AIzaSy"), "{r}");
        assert!(r.contains("wss://host/path?key=[redacted]"));
    }

    #[test]
    fn percent_encoded_key_is_removed() {
        let s = Secret::new("abc/def+ghi==");
        let enc = percent_encode(s.expose());
        assert_eq!(enc, "abc%2Fdef%2Bghi%3D%3D");
        let r = redact(&format!("GET /x?k={enc} failed"), &[&s]);
        assert!(!r.contains("%2Fdef"), "{r}");
    }

    #[test]
    fn unknown_credentials_after_markers_are_removed() {
        let r = redact(
            "url wss://h/p?alt=1&key=UNKNOWNKEY123&x=2 and Authorization: Bearer sk-zzz999 done",
            &[],
        );
        assert!(!r.contains("UNKNOWNKEY123"), "{r}");
        assert!(!r.contains("sk-zzz999"), "{r}");
        assert!(r.contains("&x=2"), "{r}");
        assert!(r.contains("done"), "{r}");
    }

    #[test]
    fn x_api_key_header_is_removed() {
        let r = redact("sent x-api-key: sk-ant-SECRETSECRET\nnext", &[]);
        assert!(!r.contains("SECRETSECRET"), "{r}");
        assert!(r.contains("next"));
    }

    #[test]
    fn plain_text_is_untouched() {
        let t = "the monkey=banana rule does not hide ordinary text";
        // "key=" inside "monkey=" is a marker hit; the value after it goes.
        let r = redact(t, &[]);
        assert!(r.starts_with("the monkey="));
        let t2 = "nothing secret here: 42 items, 3 windows";
        assert_eq!(redact(t2, &[]), t2);
    }

    #[test]
    fn non_ascii_text_survives() {
        let t = "fenêtre « Enregistrer » ouverte \u{2014} key=abc123xyz fin";
        let r = redact(t, &[]);
        assert!(
            r.contains("fenêtre « Enregistrer » ouverte \u{2014} key=[redacted] fin"),
            "{r}"
        );
    }
}
