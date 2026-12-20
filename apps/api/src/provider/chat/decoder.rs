//! Decode only provider text from one turn. Upstream events, errors,
//! metadata and commands are never copied to the downstream SSE stream.
use axum::http::HeaderValue;
use serde::Deserialize;
use serde::de::IgnoredAny;
use zeroize::Zeroizing;

use crate::provider::Failure;
use crate::provider::chat::anthropic::{Messages, Part};

const MAX_FRAME: usize = 16 * 1024;
const MAX_OUTPUT: usize = 64 * 1024;

#[derive(Deserialize)]
struct Chunk {
    choices: Vec<Choice>,
    error: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct Choice {
    index: u32,
    delta: Delta,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delta {
    role: Option<String>,
    content: Option<String>,
    tool_calls: Option<IgnoredAny>,
    function_call: Option<IgnoredAny>,
    refusal: Option<IgnoredAny>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Frame {
    Text(String),
    Done,
    Rejected(&'static str),
}

pub(super) struct Decoder {
    line: Vec<u8>,
    data: Vec<u8>,
    event: Vec<u8>,
    anthropic: Option<Messages>,
    pending: String,
    key: Zeroizing<Vec<u8>>,
    emitted: usize,
    stopped: bool,
}

impl Decoder {
    pub(super) fn new(auth: Option<&HeaderValue>) -> Self {
        let key = auth
            .and_then(|v| v.as_bytes().strip_prefix(b"Bearer "))
            .unwrap_or_default();
        Self::with_format(key, None)
    }

    pub(super) fn anthropic(key: &HeaderValue) -> Self {
        Self::with_format(key.as_bytes(), Some(Messages::default()))
    }

    fn with_format(key: &[u8], anthropic: Option<Messages>) -> Self {
        Self {
            line: Vec::new(),
            data: Vec::new(),
            event: Vec::new(),
            anthropic,
            pending: String::new(),
            key: Zeroizing::new(key.to_vec()),
            emitted: 0,
            stopped: false,
        }
    }

    pub(super) fn push(&mut self, byte: u8) -> Result<Option<Frame>, Failure> {
        if byte != b'\n' {
            if self.line.len() + self.data.len() + self.event.len() >= MAX_FRAME {
                return Err(Failure::Endpoint);
            }
            self.line.push(byte);
            return Ok(None);
        }
        let line = self.line.strip_suffix(b"\r").unwrap_or(&self.line);
        if line.is_empty() {
            self.line.clear();
            return self.event();
        }
        if let Some(value) = line
            .strip_prefix(b"event:")
            .filter(|_| self.anthropic.is_some())
        {
            if !self.event.is_empty() || value.len() > 64 {
                return Err(Failure::Endpoint);
            }
            self.event
                .extend_from_slice(value.strip_prefix(b" ").unwrap_or(value));
        } else if !line.starts_with(b":") {
            let value = line.strip_prefix(b"data:").ok_or(Failure::Endpoint)?;
            if !self.data.is_empty() {
                self.data.push(b'\n');
            }
            self.data
                .extend_from_slice(value.strip_prefix(b" ").unwrap_or(value));
        }
        self.line.clear();
        Ok(None)
    }

    fn event(&mut self) -> Result<Option<Frame>, Failure> {
        if self.data.is_empty() && self.event.is_empty() {
            return Ok(None);
        }
        if let Some(messages) = &mut self.anthropic {
            let part = messages.accept(&self.event, &self.data)?;
            self.event.clear();
            self.data.clear();
            return match part {
                Part::Text(text) => self.output(Some(text), false),
                Part::Finish => self.output(None, true),
                Part::Done => self.done(),
                Part::Ignore => Ok(None),
            };
        }
        if self.data.as_slice() == b"[DONE]" {
            return self.done();
        }
        let chunk: Chunk = serde_json::from_slice(&self.data).map_err(|_| Failure::Endpoint)?;
        self.data.clear();
        self.accept(chunk)
    }

    fn done(&self) -> Result<Option<Frame>, Failure> {
        if self.emitted == 0 || !self.pending.is_empty() {
            return Err(Failure::Endpoint);
        }
        Ok(Some(Frame::Done))
    }

    fn accept(&mut self, chunk: Chunk) -> Result<Option<Frame>, Failure> {
        if chunk.error.is_some() || self.stopped || chunk.choices.len() != 1 {
            return Err(Failure::Endpoint);
        }
        let choice = chunk.choices.into_iter().next().ok_or(Failure::Endpoint)?;
        let delta = choice.delta;
        if choice.index != 0
            || delta.role.is_some_and(|role| role != "assistant")
            || delta.tool_calls.is_some()
            || delta.function_call.is_some()
            || delta.refusal.is_some()
        {
            return Err(Failure::Endpoint);
        }
        self.stopped = match choice.finish_reason.as_deref() {
            None => false,
            Some("stop") => true,
            _ => return Err(Failure::Endpoint),
        };
        self.output(delta.content, self.stopped)
    }

    fn output(&mut self, text: Option<String>, finished: bool) -> Result<Option<Frame>, Failure> {
        if let Some(text) = text {
            self.pending.push_str(&text);
        }
        if self.pending.len() + self.emitted > MAX_OUTPUT {
            return Err(Failure::Endpoint);
        }
        let mut end = self.pending.len();
        if !self.key.is_empty() {
            // Keep a possible key prefix across deltas. Keys contain ASCII only.
            let bytes = self.pending.as_bytes();
            if bytes
                .windows(self.key.len())
                .any(|part| part == self.key.as_slice())
            {
                return Err(Failure::Endpoint);
            }
            if !finished {
                let max = bytes.len().min(self.key.len() - 1);
                let held = (1..=max)
                    .rev()
                    .find(|&n| bytes.ends_with(&self.key[..n]))
                    .unwrap_or(0);
                end -= held;
            }
        }
        if end == 0 {
            return Ok(None);
        }
        self.emitted += end;
        Ok(Some(Frame::Text(self.pending.drain(..end).collect())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(decoder: &mut Decoder, s: &str) -> Result<Vec<Frame>, Failure> {
        s.bytes()
            .filter_map(|byte| decoder.push(byte).transpose())
            .collect()
    }

    fn text(s: &str) -> String {
        let value = serde_json::json!({"choices":[{"index":0,"delta":{"content":s}}]});
        format!("data: {value}\r\n\r\n")
    }

    fn anthropic_event(
        decoder: &mut Decoder,
        name: &str,
        payload: serde_json::Value,
    ) -> Result<Vec<Frame>, Failure> {
        feed(
            decoder,
            &format!("event: {name}\r\ndata: {payload}\r\n\r\n"),
        )
    }

    fn anthropic_text(decoder: &mut Decoder) {
        use serde_json::json;

        assert!(anthropic_event(decoder, "message_start",
            json!({"type":"message_start","message":{"role":"assistant","content":[],"id":"private-metadata"}}))
            .unwrap().is_empty());
        assert!(anthropic_event(decoder, "content_block_start",
            json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}))
            .unwrap().is_empty());
    }

    #[test]
    fn anthropic_forwards_only_text_and_a_terminal_stop() {
        use serde_json::json;

        let mut decoder = Decoder::anthropic(&HeaderValue::from_static("test-key"));
        anthropic_text(&mut decoder);
        assert!(
            anthropic_event(&mut decoder, "ping", json!({"type":"ping"}))
                .unwrap()
                .is_empty()
        );
        assert_eq!(anthropic_event(&mut decoder, "content_block_delta",
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Grüße"}}))
            .unwrap(), [Frame::Text("Grüße".into())]);
        for (name, data) in [
            (
                "content_block_stop",
                json!({"type":"content_block_stop","index":0}),
            ),
            (
                "message_delta",
                json!({"type":"message_delta","delta":{"stop_reason":null}}),
            ),
            (
                "message_delta",
                json!({"type":"message_delta","delta":{"stop_reason":"end_turn"}}),
            ),
        ] {
            assert!(
                anthropic_event(&mut decoder, name, data)
                    .unwrap()
                    .is_empty()
            );
        }
        assert_eq!(
            anthropic_event(&mut decoder, "message_stop", json!({"type":"message_stop"})).unwrap(),
            [Frame::Done]
        );
    }

    #[test]
    fn anthropic_denies_credentials_nontext_events_and_early_stop() {
        use serde_json::json;

        let key = HeaderValue::from_static("test-key");
        let mut decoder = Decoder::anthropic(&key);
        anthropic_text(&mut decoder);
        assert_eq!(anthropic_event(&mut decoder, "content_block_delta",
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"visible test-"}}))
            .unwrap(), [Frame::Text("visible ".into())]);
        assert_eq!(
            anthropic_event(
                &mut decoder,
                "content_block_delta",
                json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"key"}})
            ),
            Err(Failure::Endpoint)
        );

        for (name, event) in [
            ("message_stop", json!({"type":"message_stop"})),
            (
                "error",
                json!({"type":"error","error":{"message":"private-provider-error"}}),
            ),
            (
                "content_block_delta",
                json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hidden"}}),
            ),
            (
                "content_block_delta",
                json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{}"}}),
            ),
            (
                "content_block_stop",
                json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"wrong event name"}}),
            ),
        ] {
            let mut decoder = Decoder::anthropic(&key);
            anthropic_text(&mut decoder);
            assert_eq!(
                anthropic_event(&mut decoder, name, event),
                Err(Failure::Endpoint)
            );
        }
    }

    #[test]
    fn handles_utf8_comments_and_crlf_without_forwarding_provider_events() {
        let mut decoder = Decoder::new(None);
        assert!(
            feed(&mut decoder, ": heartbeat\r\n\r\n")
                .unwrap()
                .is_empty()
        );
        let value = "你好\n\nevent: done";
        assert_eq!(
            feed(&mut decoder, &text(value)).unwrap(),
            [Frame::Text(value.into())]
        );
        assert_eq!(
            feed(&mut decoder, "data: [DONE]\n\n").unwrap(),
            [Frame::Done]
        );
    }

    #[test]
    fn holds_back_a_possible_key_even_across_deltas() {
        let auth = HeaderValue::from_static("Bearer test-secret");
        let mut decoder = Decoder::new(Some(&auth));
        assert_eq!(
            feed(&mut decoder, &text("a test-")).unwrap(),
            [Frame::Text("a ".into())]
        );
        assert_eq!(feed(&mut decoder, &text("secret!")), Err(Failure::Endpoint));
        let mut decoder = Decoder::new(Some(&auth));
        assert!(feed(&mut decoder, &text("test")).unwrap().is_empty());
        assert_eq!(
            feed(&mut decoder, &text("ing")).unwrap(),
            [Frame::Text("testing".into())]
        );
    }

    #[test]
    fn rejects_tools_errors_invalid_choices_and_oversize() {
        for data in [
            r#"{"choices":[{"index":0,"delta":{"content":"secret","tool_calls":[]}}]}"#,
            r#"{"choices":[{"index":0,"delta":{"content":"secret"}}],"error":{}}"#,
            r#"{"choices":[{"index":1,"delta":{"content":"secret"}}]}"#,
            r#"{"choices":[{"index":0,"delta":{},"finish_reason":"length"}]}"#,
            "[DONE]",
        ] {
            assert!(feed(&mut Decoder::new(None), &format!("data: {data}\n\n")).is_err());
        }
        assert!(feed(&mut Decoder::new(None), "event: forged\n").is_err());
        assert!(feed(&mut Decoder::new(None), &text(&"a".repeat(MAX_FRAME))).is_err());
        let mut decoder = Decoder::new(None);
        for _ in 0..8 {
            assert!(feed(&mut decoder, &text(&"a".repeat(MAX_OUTPUT / 8))).is_ok());
        }
        assert!(feed(&mut decoder, &text("x")).is_err());
    }
}
