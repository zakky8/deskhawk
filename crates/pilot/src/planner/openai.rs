//! The planner on OpenAI's Responses API.
//!
//! Read on 2026-12-18 from
//! <https://developers.openai.com/api/docs/guides/text> and
//! <https://developers.openai.com/api/docs/models>. Not run against the live
//! service: there is no key on the build machine.
//!
//! - `POST https://api.openai.com/v1/responses` with the header
//!   `Authorization: Bearer KEY`.
//! - Body: `model`, `instructions`, `input` (the user's text) and
//!   `reasoning.effort`.
//! - The answer is the `output_text` parts of every `message` item in
//!   `output`. The list may hold other items first (reasoning), so the first
//!   item is not assumed to be the message.
//! - Not confirmed: the values `reasoning.effort` takes on the default model;
//!   see [`EFFORT`].

use std::time::Duration;

use serde_json::{json, Value};

use super::PlannerKind;
use super::{
    clip_answer, error_message, post_json, user_message, Planner, PlannerError,
    PLANNER_INSTRUCTIONS,
};
use crate::consent::Consent;
use crate::redact::Secret;

pub const KEY_VAR: &str = "OPENAI_API_KEY";
pub const HOST: &str = "https://api.openai.com";
pub const PATH: &str = "/v1/responses";
pub const DEFAULT_MODEL: &str = "gpt-6.3-astra";
/// Not confirmed for the default model. An empty value leaves the field out.
pub const EFFORT: &str = "medium";

pub struct OpenAiPlanner {
    key: Secret,
    model: String,
    endpoint: String,
}

impl OpenAiPlanner {
    /// A planner that sends questions and window text to OpenAI. `consent`
    /// must name OpenAI as the planner: the person agreed to exactly that.
    pub fn new(key: Secret, consent: &Consent) -> Result<Self, PlannerError> {
        if consent.planner() != Some(PlannerKind::OpenAi) {
            return Err(PlannerError::NoConsent("OpenAI".to_string()));
        }
        Ok(Self {
            key,
            model: DEFAULT_MODEL.to_string(),
            endpoint: HOST.to_string(),
        })
    }

    pub fn with_model(mut self, model: &str) -> Self {
        if !model.trim().is_empty() {
            self.model = model.trim().to_string();
        }
        self
    }

    /// Replace the host, for tests against `http://127.0.0.1:PORT`.
    pub fn with_endpoint(mut self, endpoint: &str) -> Self {
        self.endpoint = endpoint.trim_end_matches('/').to_string();
        self
    }

    /// The request body.
    pub fn body(&self, question: &str, context: &str) -> Value {
        let mut body = json!({
            "model": self.model,
            "instructions": PLANNER_INSTRUCTIONS,
            "input": user_message(question, context)
        });
        if !EFFORT.is_empty() {
            body["reasoning"] = json!({"effort": EFFORT});
        }
        body
    }
}

/// Read the answer out of a reply body.
pub fn read_reply(body: &str) -> Result<String, PlannerError> {
    let v: Value = serde_json::from_str(body)
        .map_err(|_| PlannerError::BadResponse("the reply is not JSON".to_string()))?;
    let mut text = String::new();
    let mut refusal = None;
    if let Some(items) = v.get("output").and_then(Value::as_array) {
        for item in items {
            if item.get("type").and_then(Value::as_str) != Some("message") {
                continue;
            }
            let Some(parts) = item.get("content").and_then(Value::as_array) else {
                continue;
            };
            for part in parts {
                match part.get("type").and_then(Value::as_str) {
                    Some("output_text") => {
                        if let Some(t) = part.get("text").and_then(Value::as_str) {
                            text.push_str(t);
                        }
                    }
                    Some("refusal") => {
                        refusal = part
                            .get("refusal")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                    }
                    _ => {}
                }
            }
        }
    }
    if text.trim().is_empty() {
        return match refusal {
            Some(why) => Err(PlannerError::Refused(why.chars().take(200).collect())),
            None => Err(PlannerError::BadResponse(
                "the reply holds no text".to_string(),
            )),
        };
    }
    Ok(clip_answer(&text))
}

impl Planner for OpenAiPlanner {
    fn name(&self) -> &str {
        "openai"
    }

    fn ask(
        &self,
        question: &str,
        context: &str,
        timeout: Duration,
    ) -> Result<String, PlannerError> {
        let url = format!("{}{}", self.endpoint, PATH);
        let bearer = format!("Bearer {}", self.key.expose());
        let headers = [("Authorization", bearer.as_str())];
        let secrets = [&self.key];
        let (status, text) = post_json(
            &url,
            &headers,
            &self.body(question, context),
            timeout,
            &secrets,
        )?;
        if !(200..300).contains(&status) {
            return Err(PlannerError::Http {
                status,
                message: error_message(&text, &secrets),
            });
        }
        read_reply(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_has_the_documented_shape() {
        let p = OpenAiPlanner::new(
            Secret::new("sk-test-key"),
            &crate::consent::agreed_for_tests(Some(PlannerKind::OpenAi)),
        )
        .unwrap();
        let b = p.body("How do I export?", "");
        assert_eq!(b["model"], "gpt-6.3-astra");
        assert_eq!(b["input"], "QUESTION\nHow do I export?");
        assert_eq!(b["reasoning"], json!({"effort": "medium"}));
        assert!(b["instructions"].as_str().unwrap().contains("data"));
        assert!(!b.to_string().contains("sk-test-key"));
    }

    #[test]
    fn the_message_is_found_after_other_output_items() {
        let reply = json!({
            "id": "resp_1", "object": "response", "status": "completed",
            "output": [
                {"type": "reasoning", "id": "rs_1", "summary": []},
                {"type": "message", "id": "msg_1", "role": "assistant", "status": "completed",
                 "content": [{"type": "output_text", "text": "Open File, then Export.", "annotations": []}]}
            ]
        });
        assert_eq!(
            read_reply(&reply.to_string()),
            Ok("Open File, then Export.".to_string())
        );
    }

    #[test]
    fn refusals_and_empty_replies_are_errors() {
        let reply = json!({"output": [{"type": "message", "content": [{"type": "refusal", "refusal": "I can't help with that."}]}]});
        assert_eq!(
            read_reply(&reply.to_string()),
            Err(PlannerError::Refused("I can't help with that.".into()))
        );
        assert!(matches!(
            read_reply(r#"{"output": []}"#),
            Err(PlannerError::BadResponse(_))
        ));
        assert!(matches!(
            read_reply("oops"),
            Err(PlannerError::BadResponse(_))
        ));
    }

    #[test]
    fn it_cannot_be_built_without_consent_naming_openai() {
        for planner in [None, Some(PlannerKind::Anthropic)] {
            let consent = crate::consent::agreed_for_tests(planner);
            match OpenAiPlanner::new(Secret::new("sk-THISMUSTNOTSHOW"), &consent) {
                Err(e) => {
                    let text = e.to_string();
                    assert!(
                        text.contains("OpenAI") && !text.contains("THISMUSTNOTSHOW"),
                        "{text}"
                    );
                }
                Ok(_) => panic!("built without consent"),
            }
        }
    }
}
