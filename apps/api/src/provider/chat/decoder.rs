//! Decode only single-choice Chat Completions text. Provider events, errors,
//! metadata and commands are never copied to the downstream SSE stream.
use axum::http::HeaderValue;
use serde::Deserialize;
use serde::de::IgnoredAny;
use zeroize::Zeroizing;

use crate::provider::Failure;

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
}

pub(super) struct Decoder {
    line: Vec<u8>,
    data: Vec<u8>,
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
        Self {
            line: Vec::new(),
            data: Vec::new(),
            pending: String::new(),
            key: Zeroizing::new(key.to_vec()),
            emitted: 0,
            stopped: false,
        }
    }

    pub(super) fn push(&mut self, byte: u8) -> Result<Option<Frame>, Failure> {
        if byte != b'\n' {
            if self.line.len() + self.data.len() >= MAX_FRAME {
                return Err(Failure::Endpoint);
            }
            self.line.push(byte);
            return Ok(None);
        }
        let line = self.line.strip_suffix(b"\r").unwrap_or(&self.line);
        if line.is_empty() {
            self.line.clear();
            if self.data.is_empty() {
                return Ok(None);
            }
            if self.data.as_slice() == b"[DONE]" {
                if self.emitted == 0 || !self.pending.is_empty() {
                    return Err(Failure::Endpoint);
                }
                return Ok(Some(Frame::Done));
            }
            let chunk: Chunk = serde_json::from_slice(&self.data).map_err(|_| Failure::Endpoint)?;
            self.data.clear();
            return self.accept(chunk);
        }
        if !line.starts_with(b":") {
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
        if let Some(text) = delta.content {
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
            if !self.stopped {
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
