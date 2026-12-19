use serde::Deserialize;
use serde::de::IgnoredAny;

use crate::provider::Failure;

#[derive(Default)]
pub(super) enum Messages {
    #[default]
    Start,
    Ready(usize),
    Text(usize),
    Ending,
}

pub(super) enum Part {
    Ignore,
    Text(String),
    Finish,
    Done,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Event {
    Ping,
    MessageStart { message: Header },
    ContentBlockStart { index: usize, content_block: Text },
    ContentBlockDelta { index: usize, delta: Text },
    ContentBlockStop { index: usize },
    MessageDelta { delta: Stop },
    MessageStop,
}

#[derive(Deserialize)]
struct Header {
    role: String,
    content: Vec<IgnoredAny>,
}

#[derive(Deserialize)]
struct Text {
    #[serde(rename = "type")]
    kind: String,
    text: String,
}

#[derive(Deserialize)]
struct Stop {
    stop_reason: Option<String>,
}

impl Messages {
    pub(super) fn accept(&mut self, name: &[u8], data: &[u8]) -> Result<Part, Failure> {
        let event: Event = serde_json::from_slice(data).map_err(|_| Failure::Endpoint)?;
        let (next, part) = match (&*self, name, event) {
            (_, b"ping", Event::Ping) => return Ok(Part::Ignore),
            (Self::Start, b"message_start", Event::MessageStart { message })
                if message.role == "assistant" && message.content.is_empty() =>
            {
                (Self::Ready(0), Part::Ignore)
            }
            (
                Self::Ready(next),
                b"content_block_start",
                Event::ContentBlockStart {
                    index,
                    content_block,
                },
            ) if *next == index && content_block.kind == "text" => {
                (Self::Text(index), Part::Text(content_block.text))
            }
            (
                Self::Text(active),
                b"content_block_delta",
                Event::ContentBlockDelta { index, delta },
            ) if *active == index && delta.kind == "text_delta" => {
                (Self::Text(index), Part::Text(delta.text))
            }
            (Self::Text(active), b"content_block_stop", Event::ContentBlockStop { index })
                if *active == index =>
            {
                (Self::Ready(index + 1), Part::Ignore)
            }
            (Self::Ready(next), b"message_delta", Event::MessageDelta { delta }) if *next > 0 => {
                match delta.stop_reason.as_deref() {
                    None => return Ok(Part::Ignore),
                    Some("end_turn") => (Self::Ending, Part::Finish),
                    _ => return Err(Failure::Endpoint),
                }
            }
            (Self::Ending, b"message_stop", Event::MessageStop) => {
                return Ok(Part::Done);
            }
            _ => return Err(Failure::Endpoint),
        };
        *self = next;
        Ok(part)
    }
}
