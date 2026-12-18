//! The planner on Anthropic's Messages API.
//!
//! The request shape comes from the `claude-api` skill bundled with Claude
//! Code (its `curl/examples.md`, cached 2026-11-03), read on 2026-12-18.
//! There is no official Rust SDK, so this is the raw HTTPS call the skill
//! gives for languages without one. It has not been run against the live
//! service: there is no key on the build machine.
//!
//! - `POST https://api.anthropic.com/v1/messages` with the headers
//!   `x-api-key`, `anthropic-version: 2026-10-21` and
//!   `content-type: application/json`.
//! - Body: `model`, `max_tokens`, `system`, `messages`, and
//!   `output_config.effort`. No `thinking` field (thinking is adaptive on
//!   this model) and no sampling parameters (this model takes none).
//! - The answer is the `text` blocks of `content`; `stop_reason` is checked
//!   first, and `refusal` is reported as a refusal.
//! - The skill asks for the refusal fallback to be on unless the person
//!   declines: the header `anthropic-beta: server-side-fallback-2026-07-01`
//!   and the body field `"fallbacks": "default"`. It is behind
//!   [`REFUSAL_FALLBACK`]; set that to false to send a plain request.

use std::time::Duration;

use serde_json::{json, Value};

use super::PlannerKind;
use super::{
    clip_answer, error_message, post_json, user_message, Planner, PlannerError,
    PLANNER_INSTRUCTIONS,
};
use crate::consent::Consent;
use crate::redact::Secret;

pub const KEY_VAR: &str = "ANTHROPIC_API_KEY";
pub const HOST: &str = "https://api.anthropic.com";
pub const PATH: &str = "/v1/messages";
pub const API_VERSION: &str = "2026-10-21";
pub const DEFAULT_MODEL: &str = "claude-opus-5-5";
/// Covers the model's thinking and its answer.
pub const MAX_TOKENS: u32 = 16_000;
/// `low`, `medium`, `high`, `xhigh` or `max`.
pub const EFFORT: &str = "medium";

/// Ask the provider to route a refused request to a fallback model.
pub const REFUSAL_FALLBACK: bool = true;
pub const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";

pub struct AnthropicPlanner {
    key: Secret,
    model: String,
    endpoint: String,
}

impl AnthropicPlanner {
    /// A planner that sends questions and window text to Anthropic. `consent`
    /// must name Anthropic as the planner: the person agreed to exactly that.
    pub fn new(key: Secret, consent: &Consent) -> Result<Self, PlannerError> {
        if consent.planner() != Some(PlannerKind::Anthropic) {
            return Err(PlannerError::NoConsent("Anthropic".to_string()));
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
            "max_tokens": MAX_TOKENS,
            "system": PLANNER_INSTRUCTIONS,
            "output_config": {"effort": EFFORT},
            "messages": [{"role": "user", "content": user_message(question, context)}]
        });
        if REFUSAL_FALLBACK {
            body["fallbacks"] = json!("default");
        }
        body
    }
}

/// Read the answer out of a reply body.
pub fn read_reply(body: &str) -> Result<String, PlannerError> {
    let v: Value = serde_json::from_str(body)
        .map_err(|_| PlannerError::BadResponse("the reply is not JSON".to_string()))?;
    if v.get("stop_reason").and_then(Value::as_str) == Some("refusal") {
        let category = v
            .pointer("/stop_details/category")
            .and_then(Value::as_str)
            .unwrap_or("no category given");
        return Err(PlannerError::Refused(category.chars().take(80).collect()));
    }
    let mut text = String::new();
    if let Some(blocks) = v.get("content").and_then(Value::as_array) {
        for block in blocks {
            if block.get("type").and_then(Value::as_str) == Some("text") {
                if let Some(t) = block.get("text").and_then(Value::as_str) {
                    text.push_str(t);
                }
            }
        }
    }
    if text.trim().is_empty() {
        return Err(PlannerError::BadResponse(
            "the reply holds no text".to_string(),
        ));
    }
    Ok(clip_answer(&text))
}

impl Planner for AnthropicPlanner {
    fn name(&self) -> &str {
        "anthropic"
    }

    fn ask(
        &self,
        question: &str,
        context: &str,
        timeout: Duration,
    ) -> Result<String, PlannerError> {
        let url = format!("{}{}", self.endpoint, PATH);
        let mut headers = vec![
            ("x-api-key", self.key.expose()),
            ("anthropic-version", API_VERSION),
        ];
        if REFUSAL_FALLBACK {
            headers.push(("anthropic-beta", FALLBACK_BETA));
        }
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
        let p = AnthropicPlanner::new(
            Secret::new("sk-ant-test"),
            &crate::consent::agreed_for_tests(Some(PlannerKind::Anthropic)),
        )
        .unwrap();
        let b = p.body("How do I export?", "window \"Fixture\"");
        assert_eq!(b["model"], "claude-opus-5-5");
        assert_eq!(b["max_tokens"], 16000);
        assert_eq!(b["output_config"], json!({"effort": "medium"}));
        assert_eq!(b["messages"][0]["role"], "user");
        assert!(b["messages"][0]["content"]
            .as_str()
            .unwrap()
            .starts_with("QUESTION\nHow do I export?"));
        assert!(b["system"].as_str().unwrap().contains("data"));
        assert_eq!(b["fallbacks"], "default");
        // fields this model does not take
        for absent in ["thinking", "temperature", "top_p", "top_k"] {
            assert!(b.get(absent).is_none(), "{absent} must not be sent");
        }
        assert!(!b.to_string().contains("sk-ant-test"));
    }

    #[test]
    fn reply_text_blocks_are_joined_and_thinking_is_skipped() {
        let reply = json!({
            "id": "msg_1", "type": "message", "role": "assistant",
            "content": [
                {"type": "thinking", "thinking": "", "signature": "x"},
                {"type": "text", "text": "Open File, "},
                {"type": "text", "text": "then Export."}
            ],
            "stop_reason": "end_turn"
        });
        assert_eq!(
            read_reply(&reply.to_string()),
            Ok("Open File, then Export.".to_string())
        );
    }

    #[test]
    fn a_refusal_is_reported_as_one() {
        let reply = json!({"content": [], "stop_reason": "refusal", "stop_details": {"type": "refusal", "category": "cyber"}});
        assert_eq!(
            read_reply(&reply.to_string()),
            Err(PlannerError::Refused("cyber".into()))
        );
    }

    #[test]
    fn empty_and_broken_replies_are_errors() {
        assert!(matches!(
            read_reply("<html>"),
            Err(PlannerError::BadResponse(_))
        ));
        let reply = json!({"content": [], "stop_reason": "end_turn"});
        assert!(matches!(
            read_reply(&reply.to_string()),
            Err(PlannerError::BadResponse(_))
        ));
    }

    #[test]
    fn it_cannot_be_built_without_consent_naming_anthropic() {
        for planner in [None, Some(PlannerKind::OpenAi)] {
            let consent = crate::consent::agreed_for_tests(planner);
            match AnthropicPlanner::new(Secret::new("sk-THISMUSTNOTSHOW"), &consent) {
                Err(e) => {
                    let text = e.to_string();
                    assert!(
                        text.contains("Anthropic") && !text.contains("THISMUSTNOTSHOW"),
                        "{text}"
                    );
                }
                Ok(_) => panic!("built without consent"),
            }
        }
    }
}
