use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use rsauth::vault::{Memory, PublicKey, RecoveryKey};
use serde_json::json;

use super::*;
use crate::keys::{Circle, Ring};
use crate::random;
use crate::server::Reply;

struct Directory(Uuid, PublicKey);

#[async_trait::async_trait(?Send)]
impl Server for Directory {
    async fn send(&self, call: Call) -> Option<Reply> {
        assert_eq!(call.path, "/api/auth/sharing/people");
        assert_eq!(call.method, "POST");
        Some(Reply::json(
            200,
            &json!({"items": [{"account": self.0, "publicKey": self.1}], "total": 1}),
        ))
    }
}

#[test]
fn only_a_verified_contact_with_the_same_name_skips_confirmation() {
    let owner = Uuid::from_u128(1);
    let contact = Uuid::from_u128(2);
    let name = contact.to_string();
    let mut circle = Circle::new(&owner.to_string()).expect("owner identity");
    let keys = Keys::generate(&mut random);
    let recovery = RecoveryKey::generate(&mut random);
    let slot = keys
        .recovery(
            &mut random,
            &Uuid::now_v7().to_string(),
            "Recovery key",
            &recovery,
        )
        .expect("recovery slot");
    let header = keys
        .create(&mut random, &circle.identity, vec![slot], None, 1)
        .expect("private vault")
        .header();
    let memory = crate::vault::ready(&keys, &Memory::new(), Some(&header), &[])
        .expect("checked private vault");
    circle.trust.stop_on_change(true);
    let mut state = State::new(owner, Ring::new(keys, &[]).expect("ring"), memory, circle);
    let store = Store::default();
    let directory = Directory(
        contact,
        Circle::new(&name).expect("identity").identity.public(),
    );
    let replacement = Directory(
        contact,
        Circle::new(&name).expect("new identity").identity.public(),
    );
    let api = Api(&directory);
    let mut check = pin!(async {
        let new = state
            .confirm_contact(&api, &store, contact, "Morgan", None)
            .await;
        assert_eq!(new.unwrap_err().code(), "KEY_NEW");
        store
            .remember_contact(
                owner,
                directory.1.fingerprint(&name).unwrap(),
                "Morgan".to_owned(),
            )
            .unwrap();

        state
            .circle
            .trust
            .accept(&name, &directory.1, false)
            .unwrap();
        let unverified = state
            .confirm_contact(&api, &store, contact, "Morgan", None)
            .await;
        assert_eq!(unverified.unwrap_err().code(), "KEY_CONFIRM");

        state
            .circle
            .trust
            .accept(&name, &directory.1, true)
            .unwrap();
        state
            .confirm_contact(&api, &store, contact, "Morgan", None)
            .await
            .unwrap();
        let renamed = state
            .confirm_contact(&api, &store, contact, "morgan", None)
            .await;
        assert_eq!(renamed.unwrap_err().code(), "KEY_CONFIRM");

        let changed = state
            .confirm_contact(&Api(&replacement), &store, contact, "Morgan", None)
            .await;
        assert_eq!(changed.unwrap_err().code(), "KEY_CHANGED");
    });
    assert!(matches!(
        check.as_mut().poll(&mut Context::from_waker(Waker::noop())),
        Poll::Ready(())
    ));
}
