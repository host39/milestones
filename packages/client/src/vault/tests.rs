use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use rsauth::ports::{KeyBoxes, Kid as ServerKid, VaultBoxes};
use rsauth::vault::{Group, Person, RecoveryKey, Seat, SignedHeader};
use rsauth::{AccountKey, UserId};
use serde_json::Value;

use super::*;
use crate::keys::Circle;
use crate::server::{Call, Payload, Reply};

mod inherited;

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

#[test]
fn a_busy_group_detail_is_retried_after_the_completed_page() {
    struct SharingServer {
        id: String,
        kid: String,
        retries: Cell<usize>,
    }

    #[async_trait::async_trait(?Send)]
    impl Server for SharingServer {
        async fn send(&self, call: Call) -> Option<Reply> {
            assert_eq!(call.method, "GET");
            if call.path == format!("{GROUPS}/{}?from=0", self.id) {
                let attempt = self.retries.get();
                self.retries.set(attempt + 1);
                return Some(if attempt == 0 {
                    Reply::error(503, "Try again".to_owned(), "TEMPORARILY_UNAVAILABLE")
                } else {
                    Reply::error(404, "Group missing".to_owned(), "ENTITY_NOT_FOUND")
                });
            }
            let groups = if call.path == format!("{GROUPS}?since=0") {
                vec![GroupState {
                    id: self.id.clone(),
                    own: None,
                    headers: Vec::new(),
                    grant: None,
                    slot: None,
                    past: Vec::new(),
                    accepted: true,
                    members: Vec::new(),
                }]
            } else {
                assert_eq!(call.path, format!("{GROUPS}?since=1"));
                Vec::new()
            };
            let page = GroupPage {
                history: Uuid::from_u128(3).to_string(),
                kid: self.kid.clone(),
                position: 1,
                revision: 1,
                more: false,
                groups,
                gone: Vec::new(),
            };
            Some(Reply::json(200, &json!({ "data": page })))
        }
    }

    let identity =
        Identity::generate(&mut random, &Uuid::from_u128(1).to_string()).expect("identity");
    let keys = Keys::generate(&mut random);
    let server = SharingServer {
        id: Uuid::from_u128(2).to_string(),
        kid: keys.kid().to_string(),
        retries: Cell::new(0),
    };
    let caller = Caller {
        identity: &identity,
        keys: &keys,
        access: Access::Server,
    };
    let mut ring = KeyRing::new();
    let mut trust = Trust::new();

    let pending = run(read_group_round(
        &Api(&server),
        caller,
        1,
        &mut ring,
        &mut trust,
    ))
    .expect("keep the completed page despite a busy retry");
    assert!(
        pending
            .get(&server.id)
            .is_some_and(Fault::is_temporary_read)
    );
    assert_eq!(server.retries.get(), 1);

    let pending = run(read_group_round(
        &Api(&server),
        caller,
        1,
        &mut ring,
        &mut trust,
    ))
    .expect("retry after a page with no new changes");
    assert!(pending.is_empty());
    assert!(ring.group(&server.id).is_none());
    assert_eq!(server.retries.get(), 2);
}

fn header(account: Uuid, keys: &Keys, server: Option<&str>, epoch: i64) -> Header {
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
    keys.create(&mut random, &identity, slots, server, epoch)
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
    let public = VaultBoxes.public_key(&[1; 32]);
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
                    let kid = ServerKid::parse(&self.keys.kid().to_string(), "kid")
                        .expect("server key id");
                    let key = AccountKey::new(kid, *self.keys.key().bytes());
                    let sealed = VaultBoxes
                        .hand_over(device, UserId::from(self.account), &key)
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
    let public = VaultBoxes.public_key(&[1; 32]);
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
        id: id.to_string(),
        own: None,
        headers: vec![SignedHeader {
            header: signed.header,
            signature: signed.signature,
        }],
        grant: Some(signed.grants[0].sealed.clone()),
        slot: None,
        accepted: true,
        members: vec![Person {
            account: account.to_string(),
            accepted: true,
            open: true,
            signing: circle.identity.public().signing,
        }],
        past: Vec::new(),
    };
    let server = TestServer::new(json!(group));
    assert!(run(circle.open_group(&Api(&server), id, account, Access::Server)).is_ok());

    let mut wrong_id = group.clone();
    wrong_id.id = extra.to_string();
    let server = TestServer::new(json!(wrong_id));
    assert!(matches!(
        run(circle.open_group(&Api(&server), id, account, Access::Server)),
        Err(Fault::Vault(VaultError::Seal))
    ));

    group.members.push(Person {
        account: extra.to_string(),
        ..group.members[0].clone()
    });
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
    let public = VaultBoxes.public_key(&[1; 32]);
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

#[test]
fn first_sign_in_creates_a_server_slot_and_refuses_plain_records() {
    use milestones_contracts::{
        RoleDto,
        sealed::{PersonDto, SpaceDto, SpacesDto},
    };
    use rsauth::vault::{NewVault, Sharing};

    use crate::Me;
    use crate::sync::SEALED;

    struct PlainServer {
        account: Uuid,
        public: String,
        vault: RefCell<Option<NewVault>>,
    }

    #[async_trait::async_trait(?Send)]
    impl Server for &PlainServer {
        async fn send(&self, call: Call) -> Option<Reply> {
            let response = match (call.method.as_str(), call.path.as_str()) {
                ("GET", VAULT) => {
                    let stored = self.vault.borrow();
                    let Some(vault) = stored.as_ref() else {
                        return Some(Reply::error(404, "No vault".to_owned(), "VAULT_MISSING"));
                    };
                    json!({ "data": vault.header() })
                }
                ("GET", "/api/auth/vault/retired") => json!({ "items": [] }),
                ("GET", "/api/auth/vault/server") => {
                    json!({ "data": { "publicKey": self.public } })
                }
                ("GET", "/api/auth/vault/next") => json!({ "data": { "epoch": 1 } }),
                ("POST", VAULT) => {
                    let Payload::Json(body) = call.payload else {
                        panic!("create vault body");
                    };
                    let vault: NewVault = serde_json::from_str(&body).expect("vault");
                    assert_eq!(vault.header().access(), Access::Server);
                    assert_eq!(vault.slots.len(), 1);
                    assert!(vault.server_key.is_some());
                    assert_eq!(vault.sharing.kid, vault.kid);
                    *self.vault.borrow_mut() = Some(vault);
                    json!({})
                }
                ("GET", "/api/auth/sharing") => {
                    let stored = self.vault.borrow();
                    let sharing = &stored.as_ref().expect("sharing created atomically").sharing;
                    json!({ "data": Sharing {
                        revision: sharing.revision + 1,
                        kid: sharing.kid.clone(),
                        public_key: sharing.public_key.clone(),
                        sealed: sharing.sealed.clone(),
                        trust: sharing.trust.clone(),
                    } })
                }
                ("GET", path) if path == format!("{SEALED}/spaces") => {
                    json!({ "data": SpacesDto { spaces: vec![SpaceDto {
                        id: self.account,
                        owner: PersonDto { id: self.account, name: "Owner".to_owned(), username: Some("owner".to_owned()) },
                        target: None,
                        role: RoleDto::Owner,
                        history: Uuid::from_u128(8),
                        previous_history: None,
                        restore_seq: 0,
                        seq: 1,
                        members: vec![],
                    }] } })
                }
                ("GET", path)
                    if path.starts_with(&format!("{SEALED}/spaces/{}/records?", self.account)) =>
                {
                    json!({ "items": [{
                        "kind": "goal", "id": Uuid::from_u128(3), "version": 1, "seq": 1,
                        "content": { "item": { "title": "Plain goal" } }, "removed": false,
                    }] })
                }
                (_, path) => panic!("unexpected request {path}"),
            };
            Some(Reply::json(200, &response))
        }
    }

    let account = Uuid::from_u128(1);
    let server = PlainServer {
        account,
        public: VaultBoxes.public_key(&[1; 32]),
        vault: RefCell::new(None),
    };
    let me = Me {
        id: account,
        name: "Owner".to_owned(),
        username: "owner".to_owned(),
    };
    assert!(matches!(
        run(Engine::connect(&server, me, None, None)),
        Err(Fault::Answer(_))
    ));
    assert!(server.vault.borrow().is_some());
}
