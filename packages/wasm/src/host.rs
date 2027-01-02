//! What the page does for the engine: requests to the server, and a store for sealed records.

use async_trait::async_trait;
use js_sys::{Array, Uint8Array};
use milestones_client::{Call, Fault, Payload, Reply, Seen, Server};
use milestones_contracts::sealed::SealedRecordDto;
use uuid::Uuid;
use wasm_bindgen::prelude::{JsCast, JsValue, wasm_bindgen};

#[wasm_bindgen]
extern "C" {
    pub type Host;

    /// Answers `[status, headers, body]`, or nothing when the server did not answer.
    #[wasm_bindgen(method, catch)]
    async fn send(
        this: &Host,
        method: String,
        path: String,
        body: JsValue,
    ) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(method, js_name = bindCache)]
    fn bind(this: &Host, identity: &str);

    #[wasm_bindgen(method, catch)]
    async fn remember(this: &Host, seen: String) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(method, catch)]
    async fn remembered(this: &Host) -> Result<JsValue, JsValue>;

    /// The kept records of a space as a JSON list.
    #[wasm_bindgen(method, catch)]
    async fn kept(this: &Host, space: String) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(method, catch, js_name = keptCheckpoint)]
    async fn kept_checkpoint(
        this: &Host,
        space: String,
        history: String,
        seq: String,
    ) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(method, catch)]
    async fn keep(
        this: &Host,
        space: String,
        after: String,
        records: String,
        checkpoint: JsValue,
    ) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(method, catch, js_name = dropKept)]
    async fn drop_space(this: &Host, space: String) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(method, catch, js_name = forgetReviewed)]
    async fn forget(this: &Host, copies: String) -> Result<JsValue, JsValue>;
}

pub fn payload(body: JsValue) -> Payload {
    if let Some(text) = body.as_string() {
        return Payload::Json(text);
    }
    body.dyn_into::<Uint8Array>()
        .map_or(Payload::Empty, |bytes| Payload::Bytes(bytes.to_vec()))
}

pub fn body(payload: Payload) -> JsValue {
    match payload {
        Payload::Empty => JsValue::UNDEFINED,
        Payload::Json(text) => text.into(),
        Payload::Bytes(bytes) => Uint8Array::from(&bytes[..]).into(),
    }
}

/// `[status, headers, body]`, with the headers as JSON.
pub fn answer(reply: &Reply) -> Array {
    let headers = serde_json::json!(reply.headers).to_string();
    Array::of3(
        &reply.status.into(),
        &headers.into(),
        &Uint8Array::from(&reply.body[..]).into(),
    )
}

fn read(answer: &JsValue) -> Option<Reply> {
    let answer = answer.dyn_ref::<Array>()?;
    Some(Reply {
        status: answer.get(0).as_f64()? as u16,
        headers: serde_json::from_str(&answer.get(1).as_string()?).ok()?,
        body: answer.get(2).dyn_ref::<Uint8Array>()?.to_vec(),
    })
}

#[async_trait(?Send)]
impl Server for Host {
    async fn send(&self, call: Call) -> Option<Reply> {
        let answer = Host::send(self, call.method, call.path, body(call.payload));
        read(&answer.await.ok()?)
    }

    fn bind_cache(&self, identity: &str) {
        Host::bind(self, identity);
    }

    async fn remember(&self, seen: &Seen) -> Result<(), Fault> {
        let seen = serde_json::to_string(seen).map_err(|error| Fault::Answer(error.to_string()))?;
        if Host::remember(self, seen)
            .await
            .is_ok_and(|saved| saved.as_bool() == Some(true))
        {
            Ok(())
        } else {
            Err(Fault::Answer(
                "Could not save this device’s vault history. Reload the page and try again.".into(),
            ))
        }
    }

    async fn remembered(&self) -> Option<Seen> {
        let saved = Host::remembered(self).await.ok()?.as_string()?;
        serde_json::from_str(&saved).ok()
    }

    async fn kept(&self, space: Uuid) -> Vec<SealedRecordDto> {
        let kept = Host::kept(self, space.to_string()).await.ok();
        kept.and_then(|kept| serde_json::from_str(&kept.as_string()?).ok())
            .unwrap_or_default()
    }

    async fn keep(&self, space: Uuid, after: i64, records: &[SealedRecordDto]) -> bool {
        self.keep_checkpoint(space, after, records, None).await
    }

    async fn kept_checkpoint(&self, space: Uuid, history: Uuid, seq: i64) -> Vec<SealedRecordDto> {
        Host::kept_checkpoint(
            self,
            space.to_string(),
            history.to_string(),
            seq.to_string(),
        )
        .await
        .ok()
        .and_then(|kept| serde_json::from_str(&kept.as_string()?).ok())
        .unwrap_or_default()
    }

    async fn keep_checkpoint(
        &self,
        space: Uuid,
        after: i64,
        records: &[SealedRecordDto],
        checkpoint: Option<(Uuid, i64)>,
    ) -> bool {
        let Ok(records) = serde_json::to_string(records) else {
            return false;
        };
        let checkpoint = checkpoint
            .map(|(history, seq)| JsValue::from_str(&format!("{history}/{seq}")))
            .unwrap_or(JsValue::UNDEFINED);
        Host::keep(
            self,
            space.to_string(),
            after.to_string(),
            records,
            checkpoint,
        )
        .await
        .is_ok_and(|value| value.as_bool() == Some(true))
    }

    async fn drop_kept(&self, space: Uuid) {
        let _ = Host::drop_space(self, space.to_string()).await;
    }

    async fn forget_reviewed(&self, expected: &[(Uuid, Vec<SealedRecordDto>)]) -> bool {
        let Ok(copies) = serde_json::to_string(expected) else {
            return false;
        };
        Host::forget(self, copies)
            .await
            .is_ok_and(|value| value.as_bool() == Some(true))
    }
}
