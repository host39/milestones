//! An on-device, read-only Copilot plugin for Milestones.

#![cfg(target_arch = "wasm32")]

mod account;
mod host;
mod selection;
mod tools;

use std::cell::RefCell;
use std::future::poll_fn;
use std::task::Poll;

use copilot_plugin::{Plugin, address, plugin};
use serde_json::Value;

use crate::account::Session;
use crate::host::Origin;

thread_local! {
    static SESSION: RefCell<Option<Session>> = RefCell::new(Some(Session::default()));
}

/// Returns an in-progress session on cancellation as well as a normal reply.
struct Held(Option<Session>);

impl Held {
    async fn take() -> Self {
        poll_fn(|_| match SESSION.take() {
            Some(session) => Poll::Ready(Self(Some(session))),
            None => Poll::Pending,
        })
        .await
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        SESSION.set(self.0.take());
    }
}

struct Milestones;

impl Plugin for Milestones {
    const TOOLS: &'static str = include_str!(concat!(env!("OUT_DIR"), "/tools.json"));

    async fn call(name: String, arguments: Value) -> Result<String, String> {
        if !milestones_tools::catalog()
            .iter()
            .any(|tool| tool.name == name && selection::published(tool))
        {
            return Err("There is no such Milestones tool.".to_owned());
        }
        let address = address()
            .await?
            .ok_or("Enter your Milestones server in Copilot's plugin settings.")?;
        let origin = Origin::parse(&address)?;
        milestones_core::clock::bind(host::time);
        let mut held = Held::take().await;
        held.0
            .get_or_insert_default()
            .call(origin, name, arguments)
            .await
    }
}

plugin!(Milestones);
