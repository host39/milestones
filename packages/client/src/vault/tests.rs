use std::cell::RefCell;
use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use rsauth::vault::{Caller, Group, GroupState, RecoveryKey, Seat, ServerKey, SignedHeader};
use serde_json::Value;

use super::*;
use crate::keys::Circle;
use crate::server::{Call, Payload, Reply};

struct TestServer {
    response: Value,
    faults: RefCell<Vec<String>>,
}

impl TestServer {
    fn new(response: Value) -> Self {
        Self {
            response,
            faults: RefCell::new(Vec::new()),
        }
    }
}

#[async_trait::async_trait(?Send)]
impl Server for TestServer {
    async fn send(&self, call: Call) -> Option<Reply> {
        let reply = match (call.method.as_str(), call.path.as_str()) {
            ("GET", VAULT) if self.response.is_null() => {
                Reply::error(404, "No vault".to_owned(), "VAULT_MISSING")
            }
            ("GET", VAULT) => Reply::json(200, &json!({ "data": self.response })),
            ("GET", "/api/auth/vault/retired") => Reply::json(200, &json!({ "items": [] })),
            ("GET", path) if path.starts_with(GROUPS) => {
                Reply::json(200, &json!({ "data": self.response }))
            }
            _ => {
                self.faults.borrow_mut().push(call.path);
                return None;
            }
        };
        Some(reply)
    }
}

fn run<T>(future: impl Future<Output = T>) -> T {
    let mut future = pin!(future);
    match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("a mock transport should answer immediately"),
    }
}

fn header(account: Uuid, keys: &Keys, server: Option<&ServerKey>, epoch: i64) -> Header {
    let identity = Identity::generate(&mut random, &account.to_string()).expect("identity");
    let slots = match server {
        Some(_) => Vec::new(),
        None => {
            let recovery = RecoveryKey::generate(&mut random);
            vec![
                keys.recovery(
                    &mut random,
                    &Uuid::now_v7().to_string(),
                    "Recovery key",
                    &recovery,
                )
                .expect("slot"),
            ]
        }
    };
    keys.create(
        &mut random,
        &identity,
        slots,
        server.map(ServerKey::public),
        epoch,
    )
    .expect("vault")
    .header()
}

#[test]
fn a_private_account_never_recreates_a_vault_the_server_says_is_missing() {
    let account = Uuid::from_u128(1);
    let keys = Keys::generate(&mut random);
    let header = header(account, &keys, None, 2);
    let memory = ready(&keys, &Memory::new(), Some(&header), &[]).expect("checked private vault");
    let server = TestServer::new(Value::Null);

    assert!(matches!(
        run(connect(&Api(&server), account, None, &memory)),
        Err(Fault::Vault(VaultError::Unproven))
    ));
    assert!(server.faults.borrow().is_empty());
}

#[test]
fn an_old_server_slot_does_not_open_an_account_that_the_device_saw_close() {
    let account = Uuid::from_u128(1);
    let keys = Keys::generate(&mut random);
    let previous = Keys::generate(&mut random);
    let private = header(account, &keys, None, 2);
    let memory = ready(&keys, &Memory::new(), Some(&private), &[]).expect("checked private vault");
    let public = ServerKey::new(&[1; 32]);
    let old = header(account, &previous, Some(&public), 1);
    let server = TestServer::new(json!(old));

    assert!(matches!(
        run(connect(&Api(&server), account, Some(previous), &memory)),
        Err(Fault::Vault(VaultError::Rollback))
    ));
    assert!(server.faults.borrow().is_empty());
}

#[test]
fn a_fresh_device_accepts_a_verified_server_handover() {
    struct HandoverServer {
        header: Header,
        account: Uuid,
        keys: Keys,
    }

    #[async_trait::async_trait(?Send)]
    impl Server for HandoverServer {
        async fn send(&self, call: Call) -> Option<Reply> {
            let answer = match (call.method.as_str(), call.path.as_str()) {
                ("GET", VAULT) => json!({ "data": self.header }),
                ("GET", "/api/auth/vault/retired") => json!({ "items": [] }),
                ("POST", "/api/auth/vault/open") => {
                    let Payload::Json(body) = call.payload else {
                        panic!("device key body");
                    };
                    let body: Value = serde_json::from_str(&body).expect("JSON");
                    let device = body["deviceKey"].as_str().expect("public key");
                    let sealed = rsauth::vault::hand_over(
                        &mut random,
                        device,
                        &self.account.to_string(),
                        &self.keys,
                    )
                    .expect("seal to the new device");
                    json!({ "data": { "kid": self.header.kid, "sealed": sealed } })
                }
                (_, path) => panic!("unexpected request {path}"),
            };
            Some(Reply::json(200, &answer))
        }
    }

    let account = Uuid::from_u128(1);
    let keys = Keys::generate(&mut random);
    let public = ServerKey::new(&[1; 32]);
    let header = header(account, &keys, Some(&public), 1);
    let server = HandoverServer {
        header,
        account,
        keys,
    };
    let (keys, memory, _) =
        run(connect(&Api(&server), account, None, &Memory::new())).expect("silent handover");
    assert_eq!(keys.kid(), server.keys.kid());
    assert_eq!(memory.access(), Some(Access::Server));
}

#[test]
fn shared_group_rejects_an_extra_active_member_without_a_signed_seat() {
    let account = Uuid::from_u128(1);
    let id = Uuid::from_u128(2);
    let extra = Uuid::from_u128(3);
    let keys = Keys::generate(&mut random);
    let mut circle = Circle::new(&account.to_string()).expect("identity");
    let seat = Seat {
        account: account.to_string(),
        key: circle.identity.public(),
        manager: true,
    };
    let (_, signed) = Group::create(
        &mut random,
        Caller {
            identity: &circle.identity,
            keys: &keys,
            access: Access::Server,
        },
        &mut circle.trust,
        &id.to_string(),
        &[seat],
    )
    .expect("group");
    let mut group = GroupState {
        headers: vec![SignedHeader {
            header: signed.header,
            signature: signed.signature,
        }],
        grant: signed.grants[0].sealed.clone(),
        members: vec![account.to_string()],
        past: Vec::new(),
        open_to_server: Vec::new(),
    };
    let server = TestServer::new(json!(group));
    assert!(run(circle.open_group(&Api(&server), id, account, Access::Server)).is_ok());

    group.members.push(extra.to_string());
    let server = TestServer::new(json!(group));
    assert!(matches!(
        run(circle.open_group(&Api(&server), id, account, Access::Server)),
        Err(Fault::Vault(VaultError::Seal))
    ));
}

#[test]
fn explicit_review_requires_the_exact_older_private_header_and_its_key() {
    let account = Uuid::from_u128(1);
    let keys = Keys::generate(&mut random);
    let previous = Keys::generate(&mut random);
    let latest = header(account, &keys, None, 2);
    let private = header(account, &previous, None, 1);
    let public = ServerKey::new(&[1; 32]);
    let open = header(account, &previous, Some(&public), 1);
    let memory = ready(&keys, &Memory::new(), Some(&latest), &[]).expect("checked private vault");

    assert!(matches!(
        ready(&previous, &memory, Some(&private), &[]),
        Err(Fault::Vault(VaultError::Rollback))
    ));
    assert!(review_private_header(&previous, &memory, &open, Some(&open)).is_err());
    assert!(review_private_header(&previous, &memory, &private, Some(&open)).is_err());
    assert!(review_private_header(&keys, &memory, &private, Some(&private)).is_err());
    let recovered = review_private_header(&previous, &memory, &private, Some(&private))
        .expect("explicitly reviewed private key");
    assert_eq!(recovered.access(), Some(Access::OnlyMyDevices));
    assert_eq!(recovered.epoch(), 1);
}
