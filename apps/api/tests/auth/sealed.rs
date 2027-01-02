//! Encrypted accounts, with the real key vault. The tests do what a device does: they seal and
//! open the records, and the server gets nothing else.

#[path = "sealed/history.rs"]
mod history;
#[path = "sealed/quota.rs"]
mod quota;
#[path = "sealed/replacement.rs"]
mod replacement;
#[path = "sealed/subtree.rs"]
mod subtree;
#[path = "sealed/sharing.rs"]
mod writes;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{
    ACCEPT_ENCODING, AUTHORIZATION, CONTENT_ENCODING, CONTENT_TYPE, ETAG, LOCATION,
};
use futures_util::stream;
use http_body_util::BodyExt;
use milestones_api::LocalAttachments;
use milestones_database::{DbPool, operations::migrate};
use rsauth::vault::{
    Access, Caller, Changed, Envelope, Header, HeldGroup, Identity, KeyRing, Keys, Operation,
    OsRandom, People, Planned, PublicKey, RecoveryKey, Trust, new_id,
};
use serde_json::{Value, json};
use tower::ServiceExt;
use tracing::instrument::WithSubscriber;
use uuid::Uuid;

use crate::resources::{Client, failure, raw_sessions, raw_sessions_with_storage};
use crate::sharing::account;
use crate::{Reply, data, register, request, send, unauthorized};

const ID: &str = "018d0000-0000-7000-8000-000000000001";
const LABEL: &str = "milestones/record/v1";
const SEALED: &str = "/api/v1/sealed";
/// In every text the tests write, so that a search of the database finds what is not encrypted.
const SECRET: &str = "Rhubarb";

pub async fn record_page(client: &Client<'_>, space: impl serde::Serialize, after: i64) -> Reply {
    client
        .write(
            "POST",
            &format!("{SEALED}/records"),
            None,
            json!({
                "spaces": [{ "id": space, "after": after }]
            }),
        )
        .await
}

pub fn page_records(page: &Value) -> &[Value] {
    let items = page["items"].as_array().expect("space pages");
    items
        .first()
        .map_or(&[], |item| item["records"].as_array().expect("records"))
}

fn no_records(reply: &Reply) {
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body, json!({ "items": [], "total": 0 }));
}

async fn seed_record_space(pool: &DbPool, device: &Device<'_>, count: i32, bytes: i32) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO sealed_spaces (id, owner_id, kind, seq)
                 VALUES ($1, $2, 'project', $3)",
    )
    .bind(id)
    .bind(Uuid::parse_str(&device.account).unwrap())
    .bind(i64::from(count))
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO sealed_records (space_id, id, seq, kind, version, kid, sealed)
                 SELECT $1, gen_random_uuid(), seq, 'work', 1, repeat('A',22), repeat('B',$3)
                 FROM generate_series(1, $2) seq",
    )
    .bind(id)
    .bind(count)
    .bind(bytes)
    .execute(pool)
    .await
    .unwrap();
    id
}

async fn pages(device: &Device<'_>, asked: Value) -> Reply {
    device
        .client
        .write(
            "POST",
            &format!("{SEALED}/records"),
            None,
            json!({"spaces": asked}),
        )
        .await
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn only_spaces_negotiates_gzip(pool: DbPool) {
    let (router, user, _) = raw_sessions(pool).await;
    let device = Device::new(&router, &user).await;
    let path = format!("{SEALED}/spaces");

    let plain = device.client.get(&path).await;
    assert_eq!(plain.status, StatusCode::OK);
    assert!(!plain.headers.contains_key(CONTENT_ENCODING));
    assert!(plain.body["data"]["spaces"].is_array());

    let gzip = request("GET", &path)
        .header(AUTHORIZATION, format!("Bearer {}", device.client.token))
        .header(ACCEPT_ENCODING, "gzip")
        .body(Body::empty())
        .expect("GET request");
    let compressed = router.clone().oneshot(gzip).await.expect("response");
    assert_eq!(compressed.status(), StatusCode::OK);
    assert_eq!(compressed.headers()[CONTENT_ENCODING], "gzip");

    let names = device
        .client
        .write_with(
            "POST",
            &format!("{SEALED}/names"),
            None,
            &[(ACCEPT_ENCODING.as_str(), "gzip")],
            json!({"accounts": [device.account]}),
        )
        .await;
    assert_eq!(names.status, StatusCode::OK);
    assert_eq!(names.body["total"], 1);
    assert!(!names.headers.contains_key(CONTENT_ENCODING));
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn records_of_many_spaces_come_in_order(pool: DbPool) {
    let (router, user, _) = raw_sessions(pool.clone()).await;
    let device = Device::new(&router, &user).await;
    let first = seed_record_space(&pool, &device, 3, 8).await;
    let second = seed_record_space(&pool, &device, 3, 8).await;
    let reply = pages(
        &device,
        json!([
            {"id": second, "after": 2},
            {"id": device.account, "after": 0},
            {"id": first, "after": 1},
        ]),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["total"], 2);
    let items = reply.body["items"].as_array().unwrap();
    assert_eq!(items[0]["spaceId"], json!(second));
    assert_eq!(items[1]["spaceId"], json!(first));
    let positions = |index: usize| {
        items[index]["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|record| record["seq"].as_i64().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(positions(0), [3]);
    assert_eq!(positions(1), [2, 3]);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_page_ends_at_1000_records_and_4_mb(pool: DbPool) {
    let (router, user, _) = raw_sessions(pool.clone()).await;
    let device = Device::new(&router, &user).await;
    let first = seed_record_space(&pool, &device, 600, 8).await;
    let second = seed_record_space(&pool, &device, 600, 8).await;
    let read = |first, second| {
        pages(
            &device,
            json!([
                {"id": first, "after": 0},
                {"id": second, "after": 0},
            ]),
        )
    };
    let reply = read(first, second).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["total"], 2);
    assert_eq!(
        reply.body["items"][0]["records"].as_array().unwrap().len(),
        600
    );
    assert_eq!(
        reply.body["items"][1]["records"].as_array().unwrap().len(),
        400
    );
    let remaining = record_page(&device.client, second, 400).await;
    assert_eq!(page_records(&remaining.body).len(), 200);
    assert_eq!(page_records(&remaining.body)[0]["seq"], 401);

    const HALF_PAGE: i32 = (2 * 1024 * 1024) - 22;
    let first = seed_record_space(&pool, &device, 1, HALF_PAGE).await;
    let second = seed_record_space(&pool, &device, 2, HALF_PAGE).await;
    let reply = read(first, second).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body["total"], 2);
    for group in reply.body["items"].as_array().unwrap() {
        let records = group["records"].as_array().unwrap();
        assert_eq!(records.len(), 1);
        let content = &records[0]["content"];
        assert_eq!(
            content["kid"].as_str().unwrap().len() + content["sealed"].as_str().unwrap().len(),
            2 * 1024 * 1024
        );
    }
    let remaining = record_page(&device.client, second, 1).await;
    assert_eq!(page_records(&remaining.body)[0]["seq"], 2);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_space_without_access_is_left_out(pool: DbPool) {
    let (router, user, root) = raw_sessions(pool.clone()).await;
    let owner = Device::new(&router, &user).await;
    let other = Device::new(&router, &root).await;
    let visible = seed_record_space(&pool, &owner, 1, 8).await;
    let hidden = seed_record_space(&pool, &other, 1, 8).await;
    let reply = pages(
        &owner,
        json!([
            {"id": hidden, "after": 0},
            {"id": Uuid::now_v7(), "after": 0},
            {"id": visible, "after": 0},
        ]),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["total"], 1);
    assert_eq!(reply.body["items"][0]["spaceId"], json!(visible));
    assert_eq!(page_records(&reply.body).len(), 1);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_wrong_list_is_refused(pool: DbPool) {
    let (router, user, _) = raw_sessions(pool).await;
    let device = Device::new(&router, &user).await;
    let positions: Vec<_> = (0..1001)
        .map(|_| json!({"id": Uuid::now_v7(), "after": 0}))
        .collect();
    let own = json!({"id": device.account, "after": 0});
    for asked in [
        json!([]),
        json!(positions),
        json!([own, own]),
        json!([{"id": device.account, "after": -1}]),
    ] {
        let reply = pages(&device, asked).await;
        failure(&reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    }
}

/// An account and the keys that its device holds.
pub struct Device<'a> {
    pub client: Client<'a>,
    pub account: String,
    pub keys: Keys,
    pub identity: Identity,
    pub trust: Trust,
    ring: KeyRing,
}

#[track_caller]
fn done(reply: &Reply) {
    assert_eq!(reply.status, StatusCode::NO_CONTENT, "{}", reply.body);
}

#[track_caller]
fn saved_change(reply: &Reply) {
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert!(reply.body["data"]["spaces"].is_array(), "{}", reply.body);
}

#[track_caller]
fn conflict(reply: &Reply, code: &str) {
    failure(reply, StatusCode::CONFLICT, code);
}

impl<'a> Device<'a> {
    /// Creates the private vault and its sharing key using the same signed account request.
    pub async fn new(router: &'a Router, session: &'a Value) -> Self {
        let account = account(session).to_owned();
        let client = Client {
            router,
            token: data(session, "token"),
        };
        let random = &mut OsRandom;
        let keys = Keys::generate(random);
        let recovery = RecoveryKey::generate(random);
        let id = new_id(random);
        let slot = keys
            .recovery(random, &id, "Recovery key", &recovery)
            .expect("slot");
        let identity = Identity::generate(random, &account).expect("identity");
        let next = client.get("/api/auth/vault/next").await;
        let epoch = next.body["data"]["epoch"].as_i64().expect("next epoch");
        let vault = keys
            .create(random, &identity, vec![slot], None, epoch)
            .expect("vault");
        let reply = client
            .write("POST", "/api/auth/vault", None, json!(vault))
            .await;
        assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
        let trust = Trust::new();
        let mut ring = KeyRing::new();
        ring.begin(Access::EndToEnd, &trust);
        let device = Self {
            client,
            account,
            keys,
            identity,
            trust,
            ring,
        };
        device.history().await;
        device
    }

    pub async fn observed(&self, path: &str) -> String {
        format!("{path}?accountHistory={}", text(&self.history().await))
    }

    pub async fn upload(&self, path: &str, bytes: &[u8]) -> String {
        let path = if path.contains("?accountHistory=") {
            path.to_owned()
        } else {
            self.observed(path).await
        };
        let reply = send_file(&self.client, &path, bytes).await;
        assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
        data(&reply.body, "id").to_owned()
    }

    pub async fn records(&self, space: &str) -> Vec<Value> {
        let mut records = Vec::new();
        loop {
            let after = records
                .last()
                .map_or(0, |last: &Value| last["seq"].as_i64().expect("position"));
            let reply = record_page(&self.client, space, after).await;
            assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
            let page = page_records(&reply.body);
            if page.is_empty() {
                return records;
            }
            records.extend_from_slice(page);
        }
    }

    pub async fn save(&self, mut changes: Value) -> Reply {
        let visible = self.client.get(&format!("{SEALED}/spaces")).await;
        let spaces = visible.body["data"]["spaces"].as_array();
        for change in changes.as_array_mut().expect("changes") {
            let history =
                spaces.and_then(|rows| rows.iter().find(|row| row["id"] == change["spaceId"]));
            // Some fixtures deliberately write without access to the space.
            change["history"] = history.map_or(json!(Uuid::nil()), |row| row["history"].clone());
        }
        let body = json!({ "changes": changes });
        self.client
            .write("POST", &format!("{SEALED}/changes"), None, body)
            .await
    }

    async fn find(&self, name: &str) -> Reply {
        let body = json!({ "account": name });
        self.client
            .write("POST", &format!("{SEALED}/people"), None, body)
            .await
    }

    async fn spaces(&self) -> Value {
        let reply = self.client.get(&format!("{SEALED}/spaces")).await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
        reply.body["data"].clone()
    }

    pub async fn history(&self) -> Value {
        self.spaces().await["spaces"]
            .as_array()
            .expect("spaces")
            .iter()
            .find(|row| row["id"] == self.account)
            .expect("account")["history"]
            .clone()
    }

    fn recipient(&mut self, guest: &Device<'_>) -> People {
        let key = guest.identity.public();
        self.trust
            .accept(&guest.account, &key, true)
            .expect("accept");
        People::from([(guest.account.clone(), Some(key))])
    }

    async fn plan_sharing(
        &self,
        operations: &[Operation],
        people: &People,
    ) -> Box<rsauth::vault::Plan> {
        let caller = Caller {
            identity: &self.identity,
            keys: &self.keys,
            access: Access::EndToEnd,
        };
        let sharing = self.client.get("/api/auth/sharing").await;
        let revision = sharing.body["data"]["revision"]
            .as_i64()
            .expect("sharing revision");
        let Planned::Ready(plan) = self
            .ring
            .plan(
                &mut OsRandom,
                caller,
                (&self.trust, revision),
                operations,
                people,
            )
            .expect("group plan")
        else {
            panic!("expected a changed group");
        };
        plan
    }

    async fn sharing_body(&self, mut rows: Value, plan: Option<&rsauth::vault::Plan>) -> Value {
        rows["accountHistory"] = self.history().await;
        if let Some(plan) = plan {
            rows["groups"] = json!(plan.request());
        }
        json!({"changes": [], "sharing": rows})
    }

    async fn change_sharing(&self, rows: Value) -> Reply {
        let body = self.sharing_body(rows, None).await;
        self.client
            .write("POST", &format!("{SEALED}/changes"), None, body)
            .await
    }

    fn apply_sharing(&mut self, plan: rsauth::vault::Plan, reply: &Reply) {
        saved_change(reply);
        let receipt: Changed =
            serde_json::from_value(reply.body["data"]["groups"].clone()).expect("group receipt");
        self.ring.done(&mut self.trust, plan, &receipt);
    }

    async fn publish_sharing(&mut self, plan: rsauth::vault::Plan, rows: Value) -> Reply {
        let body = self.sharing_body(rows, Some(&plan)).await;
        let reply = self
            .client
            .write("POST", &format!("{SEALED}/changes"), None, body)
            .await;
        self.apply_sharing(plan, &reply);
        reply
    }

    async fn place_group(&mut self, id: &str, kind: &str) -> HeldGroup {
        let plan = self
            .plan_sharing(
                &[
                    Operation::Create {
                        group: id.to_owned(),
                        parent: None,
                    },
                    Operation::Share {
                        group: id.to_owned(),
                        people: Vec::new(),
                        inside: Vec::new(),
                    },
                ],
                &People::new(),
            )
            .await;
        self.publish_sharing(
            *plan,
            json!({
                "spaces": [placement(id, kind, None, json!(Uuid::now_v7()))],
            }),
        )
        .await;
        self.ring.group(id).expect("group saved").clone()
    }

    async fn invite_guest(
        &mut self,
        space: &str,
        guest: &Device<'_>,
        title: Option<&str>,
    ) -> HeldGroup {
        let people = self.recipient(guest);
        let plan = self
            .plan_sharing(
                &[Operation::Add {
                    group: space.to_owned(),
                    people: vec![guest.account.clone()],
                }],
                &people,
            )
            .await;
        let title = title.map(|title| {
            let key = plan.group(space).expect("planned invitation key").keys();
            seal(key, space, "invitation", space, 1, &json!(title))
        });
        self.publish_sharing(
            *plan,
            json!({
                "invited": [invitation(space, &guest.account, title)],
            }),
        )
        .await;
        self.ring.group(space).expect("group saved").clone()
    }

    /// Takes the seat in the group of a space that this account joined.
    pub async fn take_seat(&self, id: &str) {
        let path = format!("/api/auth/sharing/groups/{id}/accept");
        done(&self.client.write("POST", &path, None, Value::Null).await);
    }

    pub async fn group(&mut self, id: &str, manager: &str, key: &PublicKey) -> HeldGroup {
        self.trust.accept(manager, key, true).expect("accept");
        let path = format!("/api/auth/sharing/groups/{id}");
        let reply = self.client.get(&path).await;
        let state = serde_json::from_value(reply.body["data"].clone()).expect("group state");
        let caller = Caller {
            identity: &self.identity,
            keys: &self.keys,
            access: Access::EndToEnd,
        };
        let refused = self
            .ring
            .retry(caller, &mut self.trust, vec![(id.to_owned(), Some(state))])
            .expect("retry group");
        assert!(refused.is_empty(), "{refused:?}");
        self.ring.group(id).expect("group opens").clone()
    }
}

fn placement(id: &str, kind: &str, goal: Option<&str>, history: Value) -> Value {
    json!({"target": {"kind": kind, "id": id, "goalId": goal}, "history": history})
}

fn invitation(space: &str, account: &str, title: Option<Value>) -> Value {
    json!({"spaceId": space, "accountId": account, "role": "viewer", "invitedAs": "root", "title": title})
}

fn text(value: &Value) -> &str {
    value.as_str().expect("text")
}

/// The space and the version are part of the ID, so a record does not open as another copy.
pub fn seal(
    keys: &Keys,
    space: &str,
    kind: &str,
    id: &str,
    version: i64,
    content: &Value,
) -> Value {
    let id = format!("{space}/{id}/{version}");
    let envelope = keys
        .seal_value(&mut OsRandom, LABEL, kind, &id, content)
        .expect("seals");
    json!(envelope)
}

pub fn open(keys: &Keys, space: &str, record: &Value) -> Option<Value> {
    let envelope: Envelope = serde_json::from_value(record["content"].clone()).expect("envelope");
    let id = format!("{space}/{}/{}", text(&record["id"]), record["version"]);
    keys.open_value(LABEL, text(&record["kind"]), &id, &envelope)
        .ok()
}

/// Checks the retained work tombstone and returns the timestamp stored inside its envelope.
pub async fn work_tombstone(
    client: &Client<'_>,
    session: &Value,
    id: &str,
    revision: i64,
) -> String {
    use crate::encrypted::{line, me, start};

    let space = me(session).id.to_string();
    let page = record_page(client, &space, 0).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let envelope = page_records(&page.body)
        .iter()
        .find(|row| row["id"] == id && row["kind"] == "work")
        .expect("sealed work tombstone");
    // The tombstone remains in the account's history. `removed` marks an envelope that left the
    // space, for example when it moved into a shared project.
    assert_eq!(envelope["removed"], false);
    let (_, keys) = start(&line(client.router, session, false), session).await;
    let work = open(&keys, &space, envelope).expect("the owner's device opens the tombstone");
    let record = &work["item"]["record"];
    assert_eq!(record["id"], id);
    assert_eq!(record["owner"], space);
    assert_eq!(record["revision"], revision);
    record["deleted_at"]
        .as_str()
        .expect("sealed deletion timestamp")
        .to_owned()
}

pub fn seal_file(keys: &Keys, id: &str, bytes: &[u8]) -> Vec<u8> {
    let mut sealer = keys.file_sealer(&mut OsRandom, "milestones/file/v1", id);
    let mut sealed = sealer.header().to_vec();
    sealed.extend(sealer.seal(bytes, true).expect("seals"));
    sealed
}

fn open_file(keys: &Keys, id: &str, sealed: &[u8]) -> Vec<u8> {
    let (head, chunk) = sealed.split_at(rsauth::vault::FILE_HEADER_BYTES);
    let opener = keys
        .file_opener("milestones/file/v1", id, head, sealed.len() as u64)
        .expect("file");
    opener.open(0, chunk).expect("chunk").to_vec()
}

pub(super) async fn send_file(client: &Client<'_>, path: &str, bytes: &[u8]) -> Reply {
    let request = request("POST", path)
        .header(AUTHORIZATION, format!("Bearer {}", client.token))
        .header(CONTENT_TYPE, "application/octet-stream")
        .body(Body::from(bytes.to_vec()))
        .expect("request");
    send(client.router, request).await
}

async fn download(client: &Client<'_>, path: &str) -> Vec<u8> {
    let request = request("GET", path)
        .header(AUTHORIZATION, format!("Bearer {}", client.token))
        .body(Body::empty())
        .expect("request");
    let reply = client.router.clone().oneshot(request).await.expect("reply");
    assert_eq!(reply.status(), StatusCode::OK, "{path}");
    let body = reply.into_body().collect().await.expect("body");
    body.to_bytes().to_vec()
}

/// Sends planning requests to an unlocked device.
pub(crate) trait Fixture {
    async fn get(&self, path: &str) -> Reply;
    async fn write_with(
        &self,
        method: &str,
        path: &str,
        tag: Option<&str>,
        headers: &[(&str, &str)],
        body: Value,
    ) -> Reply;
    async fn upload(&self, path: &str, name: &str, bytes: &[u8]) -> Reply;
    async fn write(&self, method: &str, path: &str, tag: Option<&str>, body: Value) -> Reply {
        self.write_with(method, path, tag, &[], body).await
    }
}

pub struct DeviceFixture<'a> {
    pub device: &'a milestones_client::Engine<crate::encrypted::Line>,
    pub session: &'a Value,
}

pub(super) fn response(reply: milestones_client::Reply) -> Reply {
    Reply {
        status: StatusCode::from_u16(reply.status).expect("status"),
        headers: reply
            .headers
            .into_iter()
            .map(|(name, value)| {
                (
                    name.parse().expect("header name"),
                    value.parse().expect("header value"),
                )
            })
            .collect(),
        body: serde_json::from_slice(&reply.body).unwrap_or_default(),
    }
}

impl Fixture for DeviceFixture<'_> {
    async fn get(&self, path: &str) -> Reply {
        if path == "/api/auth/me" {
            return Reply {
                status: StatusCode::OK,
                headers: Default::default(),
                body: json!({"data":self.session["data"]["user"]}),
            };
        }
        self.write_with("GET", path, None, &[], Value::Null).await
    }

    async fn write_with(
        &self,
        method: &str,
        path: &str,
        tag: Option<&str>,
        headers: &[(&str, &str)],
        body: Value,
    ) -> Reply {
        use milestones_client::{Call, Payload};

        let mut headers: Vec<_> = headers
            .iter()
            .map(|&(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        if let Some(tag) = tag {
            headers.push(("if-match".to_owned(), tag.to_owned()));
        }
        let payload = if (method == "GET" || method == "DELETE") && body.is_null() {
            Payload::Empty
        } else {
            Payload::Json(body.to_string())
        };
        response(
            self.device
                .request(Call {
                    method: method.to_owned(),
                    path: path.to_owned(),
                    headers,
                    payload,
                })
                .await,
        )
    }

    async fn upload(&self, path: &str, name: &str, bytes: &[u8]) -> Reply {
        response(self.device.upload(path, name, "text/plain", bytes).await)
    }
}

/// Creates a record and returns its ID and URL.
async fn create(client: &impl Fixture, path: &str, body: Value) -> (String, String) {
    // A child is added with the revision of its parent.
    let (parent, _) = path.rsplit_once('/').expect("parent");
    let parent = client.get(parent).await;
    let tag = parent
        .headers
        .get(ETAG)
        .map(|tag| tag.to_str().expect("ETag"));
    let reply = client.write("POST", path, tag, body).await;
    assert_eq!(reply.status, StatusCode::CREATED, "{path} {}", reply.body);
    let url = reply
        .headers
        .get(LOCATION)
        .map_or_else(String::new, |url| url.to_str().expect("URL").to_owned());
    (data(&reply.body, "id").to_owned(), url)
}

/// Changes something at `path`, with the revision of `parent`.
async fn update(
    client: &impl Fixture,
    method: &str,
    path: &str,
    parent: &str,
    body: Value,
) -> Reply {
    let tag = client.get(parent).await.headers[ETAG]
        .to_str()
        .expect("ETag")
        .to_owned();
    let reply = client.write(method, path, Some(&tag), body).await;
    assert!(reply.status.is_success(), "{method} {path} {}", reply.body);
    reply
}

async fn set_value(client: &impl Fixture, task: &str, field: &(String, String), value: Value) {
    let revision = |reply: Reply| data(&reply.body, "revision").to_owned();
    let task_tag = format!("\"{}\"", revision(client.get(task).await));
    let field_revision = revision(client.get(&field.1).await);
    let path = format!("{task}/fields/{}", field.0);
    let reply = client
        .write_with(
            "PUT",
            &path,
            Some(&task_tag),
            &[("x-field-revision", &field_revision)],
            value,
        )
        .await;
    assert!(reply.status.is_success(), "{path} {}", reply.body);
}

pub struct Content {
    /// Paths that must answer the same before and after.
    pub paths: Vec<String>,
}

/// A field of every type with a value on the task, and the first option.
async fn fill_fields(
    client: &impl Fixture,
    project: &str,
    task: &str,
) -> (Vec<(String, String)>, Value) {
    let mut fields = Vec::new();
    for kind in ["text", "number", "date", "singleSelect", "iteration"] {
        let field = json!({"title":format!("Rhubarb {kind}"),"type":kind});
        fields.push(create(client, &format!("{project}/fields"), field).await);
    }
    let (select, dates) = (&fields[3].1, &fields[4].1);
    let options = json!({"options":[
        {"name":"Rhubarb red","color":[9,9,9],"description":"Rhubarb stalk"},
        {"name":"Rhubarb green","color":[8,8,8],"description":""}]});
    let options = update(client, "PUT", &format!("{select}/options"), select, options).await;
    let option = options.body["data"]["options"][0]["id"].clone();
    let batch = json!({"firstDate":"2026-01-05","durationDays":7,"count":3,"breakDays":1});
    let batch = update(client, "POST", &format!("{dates}/iterations"), dates, batch).await;
    let iteration = batch.body["data"]["iterations"][1]["id"].clone();
    for (field, value) in fields.iter().zip([
        json!({"type":"text","value":"Rhubarb value"}),
        json!({"type":"number","value":4.25}),
        json!({"type":"date","value":"2026-03-04"}),
        json!({"type":"singleSelect","value":option}),
        json!({"type":"iteration","value":iteration}),
    ]) {
        set_value(client, task, field, value).await;
    }
    (fields, option)
}

/// A view with the second task placed before the first.
async fn fill_order(
    client: &impl Fixture,
    project: &str,
    tasks: [&str; 2],
    second: &str,
) -> String {
    let manual = json!({"title":"Rhubarb list","layout":"table"});
    let (_, manual) = create(client, &format!("{project}/views"), manual).await;
    let revision = client.get(second).await.body["data"]["revision"].clone();
    let place = json!({"taskRevision":revision,"previousId":null,"nextId":tasks[0]});
    let path = format!("{manual}/tasks/{}/move", tasks[1]);
    update(client, "POST", &path, &manual, place).await;

    manual
}

async fn fill_labels(
    client: &impl Fixture,
    project_id: &str,
    first: &str,
    second: &str,
    subtask: &str,
) {
    let shared = json!({"name":"Rhubarb label","color":[5,5,5],"description":"Rhubarb mark"});
    let (label_id, _) = create(client, "/api/v1/labels", shared).await;
    let own = json!({"name":"Rhubarb own","color":[5,5,5],"projectId":project_id});
    let (own_id, _) = create(client, "/api/v1/labels", own).await;
    for (work, label) in [(first, &label_id), (subtask, &own_id), (second, &label_id)] {
        let path = format!("{work}/label-assignments");
        create(client, &path, json!({"labelId":label})).await;
    }
}

async fn fill_news(client: &impl Fixture, targets: [&str; 2], parents: [&str; 3]) {
    for target in targets {
        let update =
            json!({"state":"atRisk","note":"Rhubarb news","start":null,"target":"2026-09-01"});
        create(client, &format!("{target}/status-updates"), update).await;
    }
    for parent in parents {
        let path = format!("{parent}/attachments");
        let reply = client.upload(&path, "Rhubarb.txt", b"Rhubarb file").await;
        assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
    }
}

/// Something of every kind.
pub async fn fill(client: &impl Fixture) -> Content {
    let goal =
        json!({"title":"Rhubarb goal","description":"Rhubarb why","icon":"R","color":[1,2,3]});
    let (goal_id, goal) = create(client, "/api/v1/goals", goal).await;
    let project = json!({"title":"Rhubarb bed","description":"Rhubarb short","readme":"Rhubarb long",
        "goalId":goal_id,"start":"2026-01-01","end":"2026-12-31"});
    let (project_id, project) = create(client, "/api/v1/projects", project).await;
    let gone = json!({"title":"Rhubarb gone"});
    let (_, gone) = create(client, "/api/v1/projects", gone).await;
    update(client, "DELETE", &gone, &gone, Value::Null).await;

    let task = |title: &str| {
        json!({"title":format!("Rhubarb {title}"),"description":"Rhubarb how","priority":"high",
            "estimate":2.5,"trackedMinutes":30,"start":"2026-02-01","end":"2026-02-03"})
    };
    let tasks = format!("{project}/tasks");
    let (first_id, first) = create(client, &tasks, task("dig")).await;
    let (second_id, second) = create(client, &tasks, task("plant")).await;
    let (_, subtask) = create(
        client,
        &format!("{first}/subtasks"),
        json!({"title":"Rhubarb crown"}),
    )
    .await;
    update(client, "PATCH", &second, &second, json!({"status":"done"})).await;
    let user = client.get("/api/auth/me").await.body;
    let people = json!({"accountIds":[data(&user, "id")]});
    update(client, "PUT", &format!("{first}/assignees"), &first, people).await;
    let link = json!({"app":"taskies","server":"https://rhubarb.example","id":"Rhubarb-1"});
    update(client, "POST", &format!("{first}/links"), &first, link).await;

    let (fields, option) = fill_fields(client, &project, &first).await;
    let (select, dates) = (&fields[3].1, &fields[4].1);
    // The option stays for a task that is deleted, and is retired.
    let (_, third) = create(client, &tasks, task("mulch")).await;
    let value = json!({"type":"singleSelect","value":option});
    set_value(client, &third, &fields[3], value).await;
    update(client, "DELETE", &third, &third, Value::Null).await;

    let view = json!({"title":"Rhubarb board","layout":"board","filter":"priority:high",
        "sort":[{"field":"title","direction":"desc"}]});
    let (_, view) = create(client, &format!("{project}/views"), view).await;
    let patch = json!({"visibleFieldIds":[fields[0].0],"boardColumnFieldId":fields[3].0});
    update(client, "PATCH", &view, &view, patch).await;
    let limits = json!({"limits":[{"lane":{"kind":"singleSelect","id":option},"maxItems":3}]});
    update(client, "PUT", &format!("{view}/wip-limits"), &view, limits).await;
    let manual = fill_order(client, &project, [&first_id, &second_id], &second).await;
    fill_labels(client, &project_id, &first, &second, &subtask).await;
    let end = |id: &str| json!({"kind":"task","projectId":project_id,"taskId":id});
    let link = json!({"blocker":end(&first_id),"blocked":end(&second_id)});
    create(client, "/api/v1/dependencies", link).await;
    let comment = json!({"body":"Rhubarb comment"});
    create(client, &format!("{first}/comments"), comment).await;
    fill_news(client, [&goal, &project], [&goal, &first, &subtask]).await;
    Content {
        paths: [
            "/api/v1/goals".to_owned(),
            "/api/v1/projects".to_owned(),
            "/api/v1/labels".to_owned(),
            "/api/v1/dependencies".to_owned(),
            "/api/v1/search?q=rhubarb".to_owned(),
            goal.clone(),
            format!("{goal}/status-updates"),
            project.clone(),
            format!("{project}/tasks"),
            format!("{project}/fields"),
            format!("{project}/views"),
            format!("{project}/progress"),
            format!("{project}/status-updates"),
            format!("{project}/activity"),
            format!("{view}/tasks"),
            format!("{view}/wip-limits"),
            format!("{manual}/tasks"),
            format!("{select}/options"),
            format!("{dates}/iterations"),
            format!("{first}/subtasks"),
            format!("{first}/comments"),
            format!("{first}/activity"),
            format!("{first}/links"),
            format!("{view}/field-values?taskIds={first_id}"),
            format!("{first}/label-assignments"),
            format!("{first}/attachments"),
        ]
        .to_vec(),
    }
}

pub async fn answers(client: &impl Fixture, content: &Content) -> Vec<Value> {
    let mut answers = Vec::new();
    for path in &content.paths {
        let reply = client.get(path).await;
        assert_eq!(reply.status, StatusCode::OK, "{path} {}", reply.body);
        answers.push(json!({ path.clone(): reply.body }));
    }
    answers
}

/// Every table that has the text somewhere.
pub async fn tables_with(pool: &DbPool, needle: &str) -> Vec<String> {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT format('%I.%I', schemaname, tablename) FROM pg_tables
         WHERE schemaname IN ('public', 'auth') ORDER BY 1",
    )
    .fetch_all(pool)
    .await
    .expect("tables");
    let mut found = Vec::new();
    for table in tables {
        let query =
            format!("SELECT EXISTS (SELECT FROM {table} t WHERE to_jsonb(t)::text ILIKE $1)");
        let has: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(query))
            .bind(format!("%{needle}%"))
            .fetch_one(pool)
            .await
            .expect("search");
        if has {
            found.push(table);
        }
    }
    found
}

pub async fn storage(pool: &DbPool) -> (PathBuf, Arc<LocalAttachments>) {
    migrate::prepare(pool, true).await.expect("migrate");
    let folder = std::env::temp_dir().join(format!("milestones-sealed-{}", Uuid::now_v7()));
    let storage = LocalAttachments::open(&folder, pool.clone())
        .await
        .expect("storage");
    (folder, Arc::new(storage))
}

pub fn files(folder: &Path) -> Vec<Vec<u8>> {
    std::fs::read_dir(folder)
        .expect("folder")
        .map(|entry| std::fs::read(entry.expect("entry").path()).expect("file"))
        .collect()
}

pub fn has(bytes: &[u8], needle: &str) -> bool {
    bytes
        .windows(needle.len())
        .any(|part| part == needle.as_bytes())
}

pub async fn anonymous(router: &Router, openapi: &Value) {
    let paths = openapi["paths"].as_object().expect("paths");
    let mut routes = 0;
    for (template, methods) in paths.iter().filter(|(path, _)| path.starts_with(SEALED)) {
        let path = ["{spaceId}", "{accountId}", "{fileId}"]
            .iter()
            .fold(template.clone(), |path, name| path.replace(name, ID));
        for (method, route) in methods.as_object().expect("methods") {
            assert_eq!(route["security"], json!([{"bearerAuth":[]}]), "{template}");
            let request = request(&method.to_uppercase(), &path)
                .body(Body::empty())
                .expect("request");
            unauthorized(&send(router, request).await);
            routes += 1;
        }
    }
    assert_eq!(routes, 16);
    assert_eq!(
        paths["/api/v1/sealed/invitations"]["delete"]["operationId"],
        "declineAllSpaces"
    );
    for (method, path) in [
        ("GET", SEALED),
        ("GET", "/api/v1/sealed/plain"),
        ("POST", "/api/v1/sealed/enable"),
        ("POST", "/api/v1/sealed/disable"),
    ] {
        assert!(
            !paths.contains_key(path),
            "retired route is documented: {path}"
        );
        let request = request(method, path).body(Body::empty()).unwrap();
        assert_eq!(send(router, request).await.status, StatusCode::NOT_FOUND);
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn restore_workers_do_not_wait_for_bodies_without_attachment_storage(pool: DbPool) {
    let (router, user, admin) = raw_sessions(pool).await;
    let guest = register(&router, "observer", None).await;
    let owner = Device::new(&router, &user).await;
    let other = Device::new(&router, &admin).await;
    let third = Device::new(&router, &guest).await;
    let path = "/api/v1/sealed/restore";
    let headers = || request("POST", path).header(CONTENT_TYPE, "application/json");
    let first = owner.client.headers_only(headers()).await;
    let second = other.client.headers_only(headers()).await;
    let deadline = std::time::Duration::from_secs(15);
    let restore = async |device: &Device<'_>| {
        let changes = restore_body(device, "Goal").await;
        saved_change(&device.client.write("POST", path, None, changes).await);
    };
    tokio::time::timeout(deadline, restore(&third))
        .await
        .expect("an unrelated account restores while both uploads are open");
    drop((first, second));
    tokio::time::timeout(deadline, restore(&owner))
        .await
        .expect("cancellation releases the first caller's staging turn");
}

async fn restore_body(device: &Device<'_>, title: &str) -> Value {
    let space = &device.account;
    let id = Uuid::now_v7().to_string();
    let content = seal(&device.keys, space, "goal", &id, 1, &json!({"title":title}));
    json!({"changes":[{"spaceId":space,"history":device.history().await,"kind":"goal","id":id,
        "version":1,"content":content,"fileId":null}]})
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn restore_rejects_bad_rows_without_logging_record_content(pool: DbPool) {
    const TITLE: &str = "Sensitive title included in invalid input";
    let (router, user, _) = raw_sessions(pool.clone()).await;
    let device = Device::new(&router, &user).await;
    let path = "/api/v1/sealed/restore";
    let valid = restore_body(&device, TITLE).await;
    let mut invalid = valid.clone();
    invalid["changes"][0]["content"]["sealed"] = json!(TITLE);
    let logs = tempfile::NamedTempFile::new().expect("temporary log");
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(logs.reopen().expect("log writer"))
        .finish();
    let rejected = device
        .client
        .write("POST", path, None, invalid)
        .with_subscriber(subscriber)
        .await;
    assert_eq!(rejected.status, StatusCode::BAD_REQUEST);
    assert!(!rejected.body.to_string().contains(TITLE));
    assert!(
        !std::fs::read_to_string(logs.path())
            .expect("read temporary log")
            .contains(TITLE)
    );
    assert!(device.records(&device.account).await.is_empty());

    saved_change(&device.client.write("POST", path, None, valid).await);
    let record = device.records(&device.account).await;
    let opened = open(&device.keys, &device.account, &record[0]).expect("opened");
    assert_eq!(opened["title"], TITLE);
    assert!(tables_with(&pool, TITLE).await.is_empty());
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn both_key_access_settings_keep_everything_and_use_only_sealed_records(pool: DbPool) {
    use crate::encrypted::{line, me, start};
    use milestones_client::Engine;

    let (folder, storage) = storage(&pool).await;
    let (router, user, _) = raw_sessions_with_storage(pool.clone(), Some((storage, 75_000))).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let transport = line(&router, &user, false);
    let (engine, _) = start(&transport, &user).await;
    let fixture = DeviceFixture {
        device: &engine,
        session: &user,
    };
    let content = fill(&fixture).await;
    let shown = answers(&fixture, &content).await;
    for path in content
        .paths
        .iter()
        .map(String::as_str)
        .chain(["/api/v1/backups/current", "/api/v1/sealed/plain"])
    {
        let reply = owner.get(path).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
        assert!(!reply.body.to_string().contains(SECRET));
    }
    assert_eq!(owner.get("/api/v1/changes").await.status, StatusCode::OK);
    let (keys, slots) = crate::device::new_vault();
    engine
        .only_my_devices(keys.clone(), slots)
        .await
        .expect("private vault");
    assert_eq!(answers(&fixture, &content).await, shown);
    let private = Engine::open(transport.clone(), me(&user), keys, None)
        .await
        .expect("opens");
    let fixture = DeviceFixture {
        device: &private,
        session: &user,
    };
    assert_eq!(answers(&fixture, &content).await, shown);
    private
        .open_to_server()
        .await
        .expect("server can open again");
    let reopened = Engine::connect(transport, me(&user), None, None)
        .await
        .expect("default opens");
    let fixture = DeviceFixture {
        device: &reopened,
        session: &user,
    };
    assert_eq!(answers(&fixture, &content).await, shown);
    assert!(tables_with(&pool, SECRET).await.is_empty());
    let mut attachments = 0;
    for file in std::fs::read_dir(&folder).expect("storage folder") {
        let file = file.expect("storage entry");
        let bytes = std::fs::read(file.path()).expect("stored bytes");
        assert!(!has(&bytes, SECRET));
        if matches!(
            file.file_name().to_str(),
            Some(".milestones" | ".milestones-root")
        ) {
            continue;
        }
        assert!(bytes.starts_with(b"RSF1"), "{}", file.path().display());
        attachments += 1;
    }
    assert_eq!(attachments, 3);
    std::fs::remove_dir_all(folder).expect("clean up");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn starting_over_during_upload_cannot_recreate_the_retired_workspace(pool: DbPool) {
    let (router, user, _) = raw_sessions(pool).await;
    let device = Device::new(&router, &user).await;
    let payload = restore_body(&device, SECRET).await;
    let old = device.keys.kid().to_string();
    let second = router.clone();
    let token = device.client.token.to_owned();
    let body = Body::from_stream(stream::once(async move {
        let client = Client {
            router: &second,
            token: &token,
        };
        done(
            &client
                .write(
                    "POST",
                    "/api/auth/vault/start-over",
                    None,
                    json!({"kid":old}),
                )
                .await,
        );
        serde_json::to_vec(&payload)
    }));
    let upload = request("POST", &format!("{SEALED}/restore"))
        .header(AUTHORIZATION, format!("Bearer {}", device.client.token))
        .header(CONTENT_TYPE, "application/json")
        .body(body)
        .expect("request");
    let stale = send(&router, upload).await;
    assert!(!stale.status.is_success(), "{}", stale.body);
    let fresh = Device::new(&router, &user).await;
    assert_ne!(fresh.keys.kid(), device.keys.kid());
    assert!(fresh.records(&fresh.account).await.is_empty());
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn only_the_current_confirmed_vault_can_be_retired_with_its_records(pool: DbPool) {
    let (router, user, _) = raw_sessions(pool).await;
    let device = Device::new(&router, &user).await;
    let path = "/api/auth/vault/start-over";
    let body = restore_body(&device, SECRET).await;
    saved_change(
        &device
            .client
            .write("POST", "/api/v1/sealed/restore", None, body)
            .await,
    );
    let before = device.records(&device.account).await;
    let kid = device.keys.kid().to_string();
    let legacy = device
        .client
        .write("POST", "/api/auth/vault/disable", None, json!({"kid":kid}))
        .await;
    assert_eq!(legacy.status, StatusCode::NOT_FOUND);
    let wrong = Keys::generate(&mut OsRandom).kid().to_string();
    let refused = device
        .client
        .write("POST", path, None, json!({"kid":wrong}))
        .await;
    assert!(!refused.status.is_success(), "{}", refused.body);
    assert_eq!(device.records(&device.account).await, before);
    done(
        &device
            .client
            .write("POST", path, None, json!({"kid":kid}))
            .await,
    );
    let next = Device::new(&router, &user).await;
    assert!(next.records(&next.account).await.is_empty());
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn restore_admits_only_unique_changes_with_the_current_key_and_history(pool: DbPool) {
    let (router, user, _) = raw_sessions(pool).await;
    let device = Device::new(&router, &user).await;
    let path = "/api/v1/sealed/restore";
    let valid = restore_body(&device, SECRET).await;
    let mut twice = valid.clone();
    twice["changes"]
        .as_array_mut()
        .expect("changes")
        .push(valid["changes"][0].clone());
    let refused = device.client.write("POST", path, None, twice).await;
    failure(&refused, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    let mut foreign = valid.clone();
    let stranger = Keys::generate(&mut OsRandom);
    let id = text(&valid["changes"][0]["id"]);
    foreign["changes"][0]["content"] = seal(&stranger, &device.account, "goal", id, 1, &json!({}));
    conflict(
        &device.client.write("POST", path, None, foreign).await,
        "ENCRYPTION_KEY_REPLACED",
    );
    let mut stale = valid.clone();
    stale["changes"][0]["history"] = json!(Uuid::now_v7());
    conflict(
        &device.client.write("POST", path, None, stale).await,
        "SEALED_HISTORY_CHANGED",
    );
    assert!(device.records(&device.account).await.is_empty());
    saved_change(&device.client.write("POST", path, None, valid).await);
    assert_eq!(device.records(&device.account).await.len(), 1);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_save_answers_the_new_positions(pool: DbPool) {
    let (router, user, _) = raw_sessions(pool).await;
    let mut owner = Device::new(&router, &user).await;
    let space = Uuid::now_v7().to_string();
    let group = owner.place_group(&space, "project").await;
    let account_history = owner.history().await;
    let current = owner.spaces().await;
    let shared_history = &current["spaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == space)
        .expect("placed project")["history"];
    let [first, second] = [(); 2].map(|()| Uuid::now_v7().to_string());
    let change = |id: &str, kind: &str, space: &str, keys: &Keys, version| {
        json!({
            "spaceId": space, "kind": kind, "id": id, "version": version, "fileId": null,
            "content": seal(keys, space, kind, id, version, &json!({"title": "Garden"})),
        })
    };
    let private = |id, version| change(id, "goal", &owner.account, &owner.keys, version);
    let shared = |version| change(&space, "project", &space, group.keys(), version);
    let check = |reply: Reply, private_seq, shared_seq| {
        saved_change(&reply);
        let data = &reply.body["data"];
        assert!(data.get("groups").is_none());
        let spaces = data["spaces"].as_array().unwrap();
        assert_eq!(spaces.len(), 2);
        assert!(spaces.contains(&json!({
            "id": owner.account, "history": account_history, "seq": private_seq,
        })));
        assert!(spaces.contains(&json!({
            "id": space, "history": shared_history, "seq": shared_seq,
        })));
    };

    check(
        owner
            .save(json!([private(&first, 1), shared(1), private(&second, 1)]))
            .await,
        2,
        1,
    );
    check(
        owner.save(json!([shared(2), private(&first, 2)])).await,
        3,
        2,
    );

    let private_records = owner.records(&owner.account).await;
    assert_eq!(private_records[0]["id"], second);
    assert_eq!(private_records[0]["seq"], 2);
    assert_eq!(private_records[1]["id"], first);
    assert_eq!(private_records[1]["seq"], 3);
    assert_eq!(owner.records(&space).await[0]["seq"], 2);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_merge_reports_positions_and_a_replacement_leaves_them_empty(pool: DbPool) {
    let (router, user, _) = raw_sessions(pool).await;
    let device = Device::new(&router, &user).await;
    let path = format!("{SEALED}/restore");
    let mut merge = restore_body(&device, "Merged").await;
    merge["archive"] = json!("merge");
    let id = merge["changes"][0]["id"].as_str().unwrap().to_owned();
    let merged = device.client.write("POST", &path, None, merge).await;
    saved_change(&merged);
    assert_eq!(
        merged.body["data"],
        json!({"spaces": [{
            "id": device.account, "history": device.history().await, "seq": 1,
        }]})
    );

    let preview = device
        .client
        .get(&format!("{SEALED}/backup-position"))
        .await;
    assert_eq!(preview.status, StatusCode::OK, "{}", preview.body);
    let tombstone = json!({
        "spaceId": device.account, "history": device.history().await,
        "kind": "goal", "id": id, "version": 2, "removed": true, "fileId": null,
        "content": seal(&device.keys, &device.account, "goal", &id, 2, &Value::Null),
    });
    let replaced = device
        .client
        .write(
            "POST",
            &path,
            None,
            json!({
                "archive": "replace", "changes": [tombstone], "replacement": preview.body["data"],
            }),
        )
        .await;
    saved_change(&replaced);
    assert_eq!(replaced.body["data"], json!({"spaces": []}));
    let records = device.records(&device.account).await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["removed"], true);
    assert_eq!(records[0]["seq"], 2);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn devices_exchange_changes_and_notice_conflicts(pool: DbPool) {
    let (router, user, root) = raw_sessions(pool.clone()).await;
    let device = Device::new(&router, &user).await;
    let stranger = Device::new(&router, &root).await;
    let id = Uuid::now_v7().to_string();
    let space = device.account.clone();
    let change = |keys: &Keys, version: i64| {
        let content = seal(keys, &space, "goal", &id, version, &json!({"n":version}));
        json!([{"spaceId":space,"kind":"goal","id":id,"version":version,"content":content,"fileId":null}])
    };
    // A created vault already has an empty private space and accepts its first sealed write.
    assert!(device.records(&space).await.is_empty());
    let cursor = device.client.get("/api/v1/changes").await.body;
    saved_change(&device.save(change(&device.keys, 1)).await);
    assert_ne!(device.client.get("/api/v1/changes").await.body, cursor);

    for version in [1, 3] {
        conflict(
            &device.save(change(&device.keys, version)).await,
            "SEALED_CONFLICT",
        );
    }
    conflict(
        &device.save(change(&stranger.keys, 2)).await,
        "ENCRYPTION_KEY_REPLACED",
    );
    failure(
        &stranger.save(change(&stranger.keys, 2)).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    no_records(&record_page(&stranger.client, &space, 0).await);
    // One stale change stops all of them.
    let other = Uuid::now_v7().to_string();
    let content = seal(&device.keys, &space, "goal", &other, 1, &json!({}));
    let mut both = change(&device.keys, 1);
    both.as_array_mut().expect("changes").push(
        json!({"spaceId":space,"kind":"goal","id":other,"version":1,"content":content,"fileId":null}),
    );
    conflict(&device.save(both).await, "SEALED_CONFLICT");
    let records = device.records(&space).await;
    assert_eq!(records.len(), 1);

    // A copy under another ID, version or space does not open.
    let opened = open(&device.keys, &space, &records[0]);
    assert_eq!(opened, Some(json!({"n":1})));
    for (field, value) in [
        ("id", json!(other)),
        ("version", json!(2)),
        ("kind", json!("project")),
    ] {
        let mut moved = records[0].clone();
        moved[field] = value;
        assert_eq!(open(&device.keys, &space, &moved), None, "{field}");
    }
    assert_eq!(open(&device.keys, &other, &records[0]), None);

    let mut removal = json!([{"spaceId":space,"kind":"goal","id":id,"version":2,"content":null,
        "removed":true,"fileId":null}]);
    failure(
        &device.save(removal.clone()).await,
        StatusCode::BAD_REQUEST,
        "VALIDATION_ERROR",
    );
    let marker = seal(&device.keys, &space, "goal", &id, 2, &Value::Null);
    removal[0]["content"] = marker.clone();
    saved_change(&device.save(removal).await);
    let records = device.records(&space).await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["removed"], true);
    assert_eq!(records[0]["content"], marker);
    assert_eq!(records[0]["seq"], json!(2));

    // A record created while encrypted stays reserved after deletion. A
    // collision also rolls back the unrelated new record in the same request.
    let add = |id: &str| {
        let content = seal(&stranger.keys, &stranger.account, "goal", id, 1, &json!({}));
        json!({"spaceId":stranger.account,"kind":"goal","id":id,"version":1,"content":content,"fileId":null})
    };
    let blocked = stranger.save(json!([add(&other), add(&id)])).await;
    failure(
        &blocked,
        StatusCode::UNPROCESSABLE_ENTITY,
        "RECORD_ID_RESERVED",
    );
    assert!(stranger.records(&stranger.account).await.is_empty());
    saved_change(&stranger.save(json!([add(&other)])).await);

    let body = json!({"history":device.history().await,"seq":1,"records":[]});
    let path = format!("{SEALED}/disable");
    let retired = device.client.write("POST", &path, None, body).await;
    assert_eq!(retired.status, StatusCode::NOT_FOUND);
    let header = device.client.get("/api/auth/vault").await.body["data"].clone();
    let header: Header = serde_json::from_value(header).expect("header");
    assert!(device.keys.verify(&header, None).is_ok());
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn stale_history_refuses_atomic_restore_and_sharing(pool: DbPool) {
    let (router, user, _) = raw_sessions(pool.clone()).await;
    let device = Device::new(&router, &user).await;
    let history = device.history().await;
    let space = &device.account;
    let id = Uuid::now_v7().to_string();
    let content = seal(
        &device.keys,
        space,
        "goal",
        &id,
        1,
        &json!({"title": "Earlier"}),
    );
    let mut changes = json!({"changes":[{"spaceId":space,"history":history,"kind":"goal","id":id,
        "version":1,"content":content,"fileId":null}]});
    sqlx::query("UPDATE sealed_spaces SET previous_history=history, history=gen_random_uuid(), restore_seq=seq")
        .execute(&pool).await.expect("restore");
    for path in ["changes", "restore"] {
        let reply = device
            .client
            .write("POST", &format!("{SEALED}/{path}"), None, changes.clone())
            .await;
        conflict(&reply, "SEALED_HISTORY_CHANGED");
    }
    let plan = device
        .plan_sharing(
            &[Operation::Create {
                group: id.clone(),
                parent: None,
            }],
            &People::new(),
        )
        .await;
    let mut share = device
        .sharing_body(
            json!({"spaces": [placement(&id, "goal", None, json!(Uuid::now_v7()))]}),
            Some(&plan),
        )
        .await;
    share["sharing"]["accountHistory"] = history;
    let reply = device
        .client
        .write("POST", &format!("{SEALED}/changes"), None, share)
        .await;
    conflict(&reply, "SEALED_HISTORY_CHANGED");
    assert_eq!(
        device.spaces().await["spaces"]
            .as_array()
            .expect("spaces")
            .len(),
        1
    );
    changes["changes"][0]["history"] = device.history().await;
    saved_change(
        &device
            .client
            .write("POST", &format!("{SEALED}/restore"), None, changes)
            .await,
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_project_cannot_go_under_the_goal_of_somebody_else(pool: DbPool) {
    let (router, first, second) = raw_sessions(pool).await;
    let third = register(&router, "observer", None).await;
    let mut owner = Device::new(&router, &first).await;
    let mut other = Device::new(&router, &second).await;
    let guest = Device::new(&router, &third).await;

    let goal = Uuid::now_v7().to_string();
    other.place_group(&goal, "goal").await;
    other.invite_guest(&goal, &guest, None).await;
    let accept = guest
        .observed(&format!("{SEALED}/spaces/{goal}/invitation"))
        .await;
    done(&guest.client.write("POST", &accept, None, Value::Null).await);
    assert!(
        guest.spaces().await["spaces"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["id"] == goal)
    );

    let project = Uuid::now_v7().to_string();
    let group = owner.place_group(&project, "project").await;
    let content = seal(
        group.keys(),
        &project,
        "project",
        &project,
        1,
        &json!({"title":"Private project"}),
    );
    saved_change(&owner.save(json!([{"spaceId":project, "kind":"project", "id":project, "version":1, "content":content}])).await);
    let before = owner.spaces().await;
    let history = before["spaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == project)
        .expect("owned project")["history"]
        .clone();
    let forged_parent = owner
        .change_sharing(json!({
            "spaces": [placement(&project, "project", Some(&goal), history)],
        }))
        .await;
    conflict(&forged_parent, "SEALED_CONFLICT");
    assert_eq!(owner.spaces().await, before);
    no_records(&record_page(&guest.client, project, 0).await);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn the_old_routes_are_gone(pool: DbPool) {
    let (router, user, _) = raw_sessions(pool).await;
    let mut device = Device::new(&router, &user).await;
    let space = Uuid::now_v7().to_string();
    device.place_group(&space, "project").await;
    let path = format!("{SEALED}/spaces/{space}");
    let observed = device.observed(&path).await;
    let members = device.observed(&format!("{path}/members")).await;
    for (method, url, body) in [
        (
            "PUT",
            &path,
            json!({"accountHistory": device.history().await, "target": {"id": space, "kind": "project"}}),
        ),
        ("DELETE", &observed, Value::Null),
        (
            "POST",
            &members,
            json!({"accountId": Uuid::now_v7(), "role": "viewer", "invitedAs": "root"}),
        ),
    ] {
        let reply = device.client.write(method, url, None, body).await;
        assert!(
            matches!(
                reply.status,
                StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
            ),
            "{method} {url}: {} {}",
            reply.status,
            reply.body
        );
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn only_the_person_can_leave_through_the_member_route(pool: DbPool) {
    let (router, user, root) = raw_sessions(pool).await;
    let mut owner = Device::new(&router, &user).await;
    let guest = Device::new(&router, &root).await;
    let space = Uuid::now_v7().to_string();
    owner.place_group(&space, "goal").await;
    owner.invite_guest(&space, &guest, None).await;
    let accept = guest
        .observed(&format!("{SEALED}/spaces/{space}/invitation"))
        .await;
    done(&guest.client.write("POST", &accept, None, Value::Null).await);
    let target = format!("{SEALED}/spaces/{space}/members/{}", guest.account);
    let tried = owner
        .client
        .write("DELETE", &owner.observed(&target).await, None, Value::Null)
        .await;
    failure(&tried, StatusCode::FORBIDDEN, "FORBIDDEN");
    assert_eq!(tried.body["error"], "Remove this person in the app.");
    let group = format!("/api/auth/sharing/groups/{space}");
    assert_eq!(
        guest.client.get(&group).await.body["data"]["accepted"],
        true
    );
    let leave = guest
        .client
        .write("DELETE", &guest.observed(&target).await, None, Value::Null)
        .await;
    done(&leave);
    assert_eq!(guest.client.get(&group).await.status, StatusCode::NOT_FOUND);
    assert!(
        guest.spaces().await["spaces"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["id"] != space)
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn encrypted_invitations_are_bounded_and_can_be_declined(pool: DbPool) {
    let (router, user, root) = raw_sessions(pool.clone()).await;
    let third = register(&router, "observer", None).await;
    let mut owner = Device::new(&router, &user).await;
    let member = Device::new(&router, &root).await;
    let mut other = Device::new(&router, &third).await;
    let owner_id = Uuid::parse_str(&owner.account).expect("owner");
    let recipient = Uuid::parse_str(&member.account).expect("recipient");
    let spaces = invitation_projects(&pool, &mut owner).await;
    let (space, kid) = &spaces[0];
    let mut invalid = invitation(
        space,
        &member.account,
        Some(json!({"kid":kid, "sealed":"C".repeat(960)})),
    );
    invalid["invitedAs"] = json!("");
    let rejected = owner.change_sharing(json!({"invited":[invalid]})).await;
    failure(&rejected, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");

    for (index, (space, kid)) in spaces.iter().enumerate() {
        let offer = invitation(
            space,
            &member.account,
            Some(json!({"kid":kid, "sealed":"C".repeat(960)})),
        );
        let reply = owner.change_sharing(json!({"invited":[offer]})).await;
        if index < 20 {
            saved_change(&reply);
        } else {
            failure(&reply, StatusCode::TOO_MANY_REQUESTS, "INVITE_RATE_LIMITED");
        }
    }
    let path = format!("{SEALED}/invitations");
    let received = member.client.get(&path).await;
    assert_eq!(received.body["total"], 20);
    assert!(serde_json::to_vec(&received.body).expect("json").len() < 100 * 1024);
    assert!(member.spaces().await.get("invitations").is_none());
    // Answering one of a full inbox makes room for the next.
    let old_spaces: Vec<Uuid> = sqlx::query_scalar(
        "INSERT INTO sealed_spaces (owner_id,id,kind)
         SELECT $1,uuidv7(),'goal' FROM generate_series(1,12) RETURNING id",
    )
    .bind(owner_id)
    .fetch_all(&pool)
    .await
    .expect("fixture spaces");
    let encryption =
        rsauth::EncryptionConfig::new(rsauth::testing::Fakes::ENCRYPTION_KEY).expect("fixture key");
    let operator = rsauth::sealer(&encryption, "milestones");
    for space in old_spaces {
        let handle = operator.seal(
            &milestones_database::repositories::INVITATION_HANDLE_FIELD.at(
                rsauth::UserId::from(recipient),
                format!("({space},{recipient})"),
            ),
            b"root",
        );
        sqlx::query(
            "INSERT INTO sealed_members(space_id,account_id,role,invited_as)
             VALUES ($1,$2,'viewer',$3)",
        )
        .bind(space)
        .bind(recipient)
        .bind(handle)
        .execute(&pool)
        .await
        .expect("full inbox");
    }
    let space = Uuid::now_v7().to_string();
    let group = other.place_group(&space, "goal").await;
    let mut offer = invitation(
        &space,
        &member.account,
        Some(json!({
            "kid": group.keys().kid().to_string(), "sealed": "C".repeat(960),
        })),
    );
    let full = other.change_sharing(json!({"invited":[offer]})).await;
    failure(
        &full,
        StatusCode::UNPROCESSABLE_ENTITY,
        "TOO_MANY_INVITATIONS",
    );
    let list = member.client.get(&path).await.body;
    assert_eq!(list["total"], 32);
    let newest = &list["items"][31];
    assert!(newest["title"].is_null());
    let decline = member
        .observed(&format!(
            "{SEALED}/spaces/{}/invitation",
            text(&newest["spaceId"])
        ))
        .await;
    done(
        &member
            .client
            .write("DELETE", &decline, None, Value::Null)
            .await,
    );
    saved_change(&other.change_sharing(json!({"invited":[offer]})).await);
    offer["title"]["sealed"] = json!("C".repeat(961));
    let rejected = other.change_sharing(json!({"invited":[offer]})).await;
    assert_eq!(rejected.status, StatusCode::BAD_REQUEST);
}

/// Give each large fixture record a real provider group so its title can be admitted.
async fn invitation_projects(pool: &DbPool, owner: &mut Device<'_>) -> Vec<(String, String)> {
    let ids: Vec<_> = (0..30).map(|_| Uuid::now_v7()).collect();
    let operations: Vec<_> = ids
        .iter()
        .map(|id| Operation::Create {
            group: id.to_string(),
            parent: None,
        })
        .collect();
    let rows: Vec<_> = ids
        .iter()
        .map(|id| placement(&id.to_string(), "project", None, json!(Uuid::now_v7())))
        .collect();
    let plan = owner.plan_sharing(&operations, &People::new()).await;
    owner.publish_sharing(*plan, json!({"spaces": rows})).await;
    let spaces: Vec<_> = ids
        .iter()
        .map(|id| {
            let group = owner
                .ring
                .group(&id.to_string())
                .expect("published project key");
            (id.to_string(), group.keys().kid().to_string())
        })
        .collect();

    // Invitations must never read these unrelated large ciphertexts.
    sqlx::query(
        "INSERT INTO sealed_records (space_id, kind, id, version, seq, kid, sealed)
         SELECT id, 'project', id, 1, 1, kid, repeat('B',2097152)
         FROM unnest($1::uuid[], $2::text[]) AS seeded(id, kid)",
    )
    .bind(&ids)
    .bind(
        spaces
            .iter()
            .map(|(_, kid)| kid.as_str())
            .collect::<Vec<_>>(),
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("UPDATE sealed_spaces SET seq = 1 WHERE id = ANY($1)")
        .bind(&ids)
        .execute(pool)
        .await
        .unwrap();
    spaces
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn people_share_a_project_under_a_key_of_its_own(pool: DbPool) {
    let (folder, storage) = storage(&pool).await;
    let (router, user, root) =
        raw_sessions_with_storage(pool.clone(), Some((storage, 75_000))).await;
    let outsider = register(&router, "observer", None).await;
    let mut owner = Device::new(&router, &user).await;
    let recipient = account(&root);
    let new_account = Client {
        router: &router,
        token: data(&outsider, "token"),
    };
    conflict(
        &new_account
            .write(
                "POST",
                &format!("{SEALED}/people"),
                None,
                json!({"account":"root"}),
            )
            .await,
        "VAULT_MISSING",
    );
    let outsider = Device::new(&router, &outsider).await;

    let reply = owner.find("root").await;
    assert_eq!(data(&reply.body, "id"), recipient);
    failure(
        &owner.find("nobody").await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "ACCOUNT_NOT_FOUND",
    );

    // A space can only be placed with its own managed group.
    let space = Uuid::now_v7().to_string();
    let project = space.clone();
    let path = format!("{SEALED}/spaces/{space}");
    conflict(
        &owner
            .change_sharing(
                json!({"spaces":[placement(&space, "project", None, json!(Uuid::now_v7()))]}),
            )
            .await,
        "SHARING_CONFLICT",
    );
    let group = owner.place_group(&space, "project").await;

    let title = json!({"title":SECRET});
    let row = |keys: &Keys, kind: &str, id: &str, version: i64, file: Value| {
        let content = seal(keys, &space, kind, id, version, &title);
        json!([{"spaceId":space,"kind":kind,"id":id,"version":version,"content":content,"fileId":file}])
    };
    saved_change(
        &owner
            .save(row(group.keys(), "project", &project, 1, Value::Null))
            .await,
    );
    conflict(
        &owner
            .save(row(&owner.keys, "project", &project, 2, Value::Null))
            .await,
        "ENCRYPTION_KEY_REPLACED",
    );

    let title_envelope = seal(
        group.keys(),
        &space,
        "invitation",
        &project,
        1,
        &json!(SECRET),
    );
    let offer = invitation(&space, recipient, Some(title_envelope));
    failure(
        &owner.change_sharing(json!({"invited":[offer]})).await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "MEMBER_KEY_UNAVAILABLE",
    );
    let mut member = Device::new(&router, &root).await;
    let group = owner.invite_guest(&space, &member, Some(SECRET)).await;

    let names = format!("{SEALED}/names");
    let accounts = json!({"accounts":[owner.account, member.account, outsider.account]});
    let pending_names = member
        .client
        .write("POST", &names, None, accounts.clone())
        .await;
    assert_eq!(
        pending_names.status,
        StatusCode::OK,
        "{}",
        pending_names.body
    );
    assert_eq!(pending_names.body["total"], 1);
    assert_eq!(pending_names.body["items"][0]["id"], member.account);

    // Until the invitation is accepted, only the title is there.
    assert!(member.spaces().await.get("invitations").is_none());
    let invitations = member.client.get(&format!("{SEALED}/invitations")).await;
    let open_invitation = &invitations.body["items"][0];
    assert!(open_invitation.get("record").is_none());
    assert_eq!(open_invitation["owner"]["name"], "gardener");
    assert_eq!(open_invitation["spaceId"], json!(space));
    let preview =
        json!({"kind":"invitation","id":project,"version":1,"content":open_invitation["title"]});
    assert_eq!(open(group.keys(), &space, &preview), Some(json!(SECRET)));
    no_records(&record_page(&member.client, &space, 0).await);
    let seen = owner.spaces().await["spaces"].clone();
    let shared = |spaces: &Value| {
        let spaces = spaces.as_array().expect("spaces");
        let found = spaces.iter().find(|item| item["id"] == json!(space));
        found.cloned().expect("space")
    };
    assert_eq!(shared(&seen)["members"][0]["joined"], false);
    let stale = format!("{path}/invitation?accountHistory={}", Uuid::now_v7());
    conflict(
        &member.client.write("POST", &stale, None, Value::Null).await,
        "SEALED_HISTORY_CHANGED",
    );
    let provider_group = format!("/api/auth/sharing/groups/{space}");
    let pending = member.client.get(&provider_group).await;
    assert_eq!(pending.status, StatusCode::OK);
    assert_eq!(pending.body["data"]["accepted"], false);

    let invitation_path = member.observed(&format!("{path}/invitation")).await;
    for _ in 0..2 {
        done(
            &member
                .client
                .write("POST", &invitation_path, None, Value::Null)
                .await,
        );
    }
    let accepted = member.client.get(&provider_group).await;
    assert_eq!(accepted.body["data"]["accepted"], true);
    let key = member
        .group(&space, &owner.account, &owner.identity.public())
        .await;
    let space_of_member = shared(&member.spaces().await["spaces"]);
    assert_eq!(space_of_member["role"], "viewer");
    assert_eq!(space_of_member["members"][0]["person"]["username"], "root");
    let joined_names = member.client.write("POST", &names, None, accounts).await;
    assert_eq!(joined_names.status, StatusCode::OK, "{}", joined_names.body);
    assert_eq!(joined_names.body["total"], 2);
    assert!(
        joined_names.body["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|person| person["id"] == owner.account)
    );

    // A viewer reads, an editor also changes work, and only the owner the rest.
    let work = Uuid::now_v7().to_string();
    let new_work = row(key.keys(), "work", &work, 1, Value::Null);
    failure(
        &member.save(new_work.clone()).await,
        StatusCode::FORBIDDEN,
        "FORBIDDEN",
    );
    let role = json!({"role":"editor"});
    let place = format!("{path}/members/{}", member.account);
    failure(
        &member
            .client
            .write("PATCH", &member.observed(&place).await, None, role.clone())
            .await,
        StatusCode::FORBIDDEN,
        "FORBIDDEN",
    );
    let place = owner.observed(&place).await;
    done(&owner.client.write("PATCH", &place, None, role).await);
    saved_change(&member.save(new_work).await);
    let reserved_for: Uuid = sqlx::query_scalar(
        "SELECT owner_id FROM record_reservations WHERE id = $1 AND kind = 'work'",
    )
    .bind(Uuid::parse_str(&work).expect("work ID"))
    .fetch_one(&pool)
    .await
    .expect("shared work reservation");
    assert_eq!(reserved_for.to_string(), owner.account);
    let field = Uuid::now_v7().to_string();
    failure(
        &member
            .save(row(key.keys(), "field", &field, 1, Value::Null))
            .await,
        StatusCode::FORBIDDEN,
        "FORBIDDEN",
    );

    // Files follow the record that names them.
    let attachment = Uuid::now_v7().to_string();
    let file_key = Keys::generate(&mut OsRandom);
    let sealed = seal_file(&file_key, &attachment, SECRET.as_bytes());
    let file = member
        .upload(&member.observed(&format!("{path}/files")).await, &sealed)
        .await;
    let file_path = format!("{SEALED}/files/{file}");
    failure(
        &owner.client.get(&file_path).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    let mut attachment_row = row(key.keys(), "attachment", &attachment, 1, json!(file));
    let position = shared(&member.spaces().await["spaces"])["seq"]
        .as_i64()
        .unwrap();
    conflict(
        &member.save(attachment_row.clone()).await,
        "SEALED_CONFLICT",
    );
    attachment_row[0]["expectedSeq"] = json!(position - 1);
    conflict(
        &member.save(attachment_row.clone()).await,
        "SEALED_CONFLICT",
    );
    attachment_row[0]["expectedSeq"] = json!(position);
    saved_change(&member.save(attachment_row).await);
    let bytes = download(&owner.client, &file_path).await;
    assert_eq!(open_file(&file_key, &attachment, &bytes), SECRET.as_bytes());
    let upload = format!("{path}/files");
    let owner_upload = owner.observed(&upload).await;
    let plain = send_file(&owner.client, &owner_upload, SECRET.as_bytes()).await;
    failure(&plain, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    for reply in [
        outsider.client.get(&file_path).await,
        send_file(&outsider.client, &upload, &sealed).await,
    ] {
        failure(&reply, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
    }

    no_records(&record_page(&outsider.client, &space, 0).await);

    // Someone who left cannot read or write anymore, and the next key is not for them.
    let foreign = member
        .observed(&format!("{path}/members/{}", owner.account))
        .await;
    failure(
        &member
            .client
            .write("DELETE", &foreign, None, Value::Null)
            .await,
        StatusCode::FORBIDDEN,
        "FORBIDDEN",
    );
    let next = remove_during_upload(
        &router, &folder, &mut owner, &member, &space, &upload, sealed,
    )
    .await;
    assert_ne!(next.keys().kid().to_string(), key.keys().kid().to_string());
    conflict(
        &owner
            .save(row(group.keys(), "work", &work, 2, Value::Null))
            .await,
        "ENCRYPTION_KEY_REPLACED",
    );
    saved_change(
        &owner
            .save(row(next.keys(), "work", &work, 2, Value::Null))
            .await,
    );

    // A stale observed position must leave the group and its records in place.
    let removed = owner
        .client
        .write("POST", &format!("{SEALED}/disable"), None, json!({}))
        .await;
    assert_eq!(removed.status, StatusCode::NOT_FOUND);
    let listed = shared(&owner.spaces().await["spaces"]);
    let position = listed["seq"].as_i64().expect("project position");
    let end = owner
        .plan_sharing(
            &[Operation::Delete {
                group: space.clone(),
            }],
            &People::new(),
        )
        .await;
    let stale = owner
        .sharing_body(
            json!({"ended": [{
                "id":space, "history":listed["history"], "seq":position - 1,
            }]}),
            Some(&end),
        )
        .await;
    conflict(
        &owner
            .client
            .write("POST", &format!("{SEALED}/changes"), None, stale)
            .await,
        "SEALED_CONFLICT",
    );
    assert!(!owner.records(&space).await.is_empty());
    let removals: Vec<_> = owner
        .records(&space)
        .await
        .iter()
        .map(|record| {
            let version = record["version"].as_i64().expect("version") + 1;
            let marker = seal(
                next.keys(),
                &space,
                text(&record["kind"]),
                text(&record["id"]),
                version,
                &Value::Null,
            );
            json!({"spaceId":space,"kind":record["kind"],"id":record["id"],"version":version,"expectedSeq":position,
                "content":marker,"removed":true,"fileId":null})
        })
        .collect();
    saved_change(&owner.save(json!(removals)).await);
    let listed = shared(&owner.spaces().await["spaces"]);
    owner
        .publish_sharing(
            *end,
            json!({"ended": [{
                "id":space, "history":listed["history"], "seq":listed["seq"],
            }]}),
        )
        .await;
    let group = format!("/api/auth/sharing/groups/{space}");
    assert_eq!(owner.client.get(&group).await.status, StatusCode::OK);
    let queued: bool = sqlx::query_scalar("SELECT EXISTS(SELECT FROM retired_groups WHERE id=$1)")
        .bind(Uuid::parse_str(&space).expect("project ID"))
        .fetch_one(&pool)
        .await
        .expect("retirement queue");
    assert!(
        !queued,
        "RSAuth retains the owner-only group after ending its space"
    );
    assert!(
        owner.spaces().await["spaces"]
            .as_array()
            .expect("spaces")
            .iter()
            .all(|item| item["id"] != space)
    );
    std::fs::remove_dir_all(folder).expect("clean up");
}

async fn remove_during_upload(
    router: &Router,
    folder: &Path,
    owner: &mut Device<'_>,
    member: &Device<'_>,
    space: &str,
    upload: &str,
    sealed: Vec<u8>,
) -> HeldGroup {
    let before = files(folder);
    let plan = owner
        .plan_sharing(
            &[Operation::Remove {
                group: space.to_owned(),
                people: vec![member.account.clone()],
            }],
            &People::new(),
        )
        .await;
    let removal = owner
        .sharing_body(
            json!({"removed": [
                {"spaceId":space, "accountId":member.account},
            ]}),
            Some(&plan),
        )
        .await;
    let second = router.clone();
    let token = owner.client.token.to_owned();
    let upload = member.observed(upload).await;
    let (sent, received) = tokio::sync::oneshot::channel();
    let body = Body::from_stream(stream::once(async move {
        let client = Client {
            router: &second,
            token: &token,
        };
        let reply = client
            .write("POST", &format!("{SEALED}/changes"), None, removal)
            .await;
        saved_change(&reply);
        let _ = sent.send(reply);
        Ok::<_, std::convert::Infallible>(sealed)
    }));
    let request = request("POST", &upload)
        .header(AUTHORIZATION, format!("Bearer {}", member.client.token))
        .header(CONTENT_TYPE, "application/octet-stream")
        .body(body)
        .expect("request");
    failure(
        &send(router, request).await,
        StatusCode::FORBIDDEN,
        "FORBIDDEN",
    );
    owner.apply_sharing(*plan, &received.await.expect("removal during the upload"));
    assert_eq!(files(folder), before);
    no_records(&record_page(&member.client, space, 0).await);
    let group = member
        .client
        .get(&format!("/api/auth/sharing/groups/{space}"))
        .await;
    assert_eq!(group.status, StatusCode::NOT_FOUND, "{}", group.body);
    owner.ring.group(space).expect("rotated group").clone()
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn retired_conversion_cannot_change_timestamps_or_shared_work(pool: DbPool) {
    use crate::encrypted::{ask, line, start};

    let (router, user, root) = raw_sessions(pool).await;
    let (first, _) = start(&line(&router, &user, false), &user).await;
    let (second, _) = start(&line(&router, &root, false), &root).await;
    let projects = "/api/v1/projects";
    for (seconds, owner, editor, session, colleague, name) in [
        (3600, &first, &second, &user, &root, "root"),
        (365 * 86400, &second, &first, &root, &user, "gardener"),
    ] {
        let wire = Client {
            router: &router,
            token: data(session, "token"),
        };
        let owner_api = DeviceFixture {
            device: owner,
            session,
        };
        let editor_api = DeviceFixture {
            device: editor,
            session: colleague,
        };
        let (_, source) = create(&owner_api, projects, json!({"title":"Beds"})).await;
        let (target_id, target) = create(&owner_api, projects, json!({"title":"Garden"})).await;
        let (id, task) = create(
            &owner_api,
            &format!("{source}/tasks"),
            json!({"title":"Dig","end":"2099-12-01"}),
        )
        .await;
        let future = jiff::Timestamp::from_second(jiff::Timestamp::now().as_second() + seconds)
            .expect("future");
        let retired = wire.write("POST", &format!("{SEALED}/disable"), None, json!({"records":[
            {"id":id,"kind":"work","content":{"item":{"record":{"created_at":future,"updated_at":future}}}}
        ]})).await;
        assert_eq!(retired.status, StatusCode::NOT_FOUND);
        let now = jiff::Timestamp::now();
        for path in [&source, &target, &task] {
            let item = owner_api.get(path).await.body;
            for field in ["createdAt", "updatedAt"] {
                assert!(data(&item, field).parse::<jiff::Timestamp>().expect("date") <= now);
            }
        }
        assert_eq!(owner_api.get(&task).await.body["data"]["end"], "2099-12-01");

        let owner_id = account(session).parse().expect("owner");
        let editor_id = account(colleague).parse().expect("editor");
        for (device, peer) in [(owner, editor_id), (editor, owner_id)] {
            let contact = device.key_of(peer).await.expect("key").expect("contact");
            device
                .accept_key(peer, &contact.code, true)
                .await
                .expect("trusted");
        }
        ask(
            owner,
            "POST",
            &format!("{source}/members"),
            "",
            json!({"account":name,"role":"editor"}),
        )
        .await;
        let incoming = ask(editor, "GET", "/api/v1/invitations", "", Value::Null).await;
        let invitation = text(&incoming["items"][0]["id"]);
        ask(
            editor,
            "POST",
            &format!("/api/v1/invitations/{invitation}/accept"),
            "",
            Value::Null,
        )
        .await;
        owner.sync().await.expect("editor joins");
        editor.sync().await.expect("shared records arrive");
        update(&editor_api, "PATCH", &task, &task, json!({"title":"Plant"})).await;
        let member = format!("{source}/members/{}", account(colleague));
        done(&owner_api.write("DELETE", &member, None, Value::Null).await);
        update(
            &owner_api,
            "PATCH",
            &task,
            &task,
            json!({"title":"Harvest"}),
        )
        .await;
        update(
            &owner_api,
            "POST",
            &format!("{task}/move"),
            &task,
            json!({"projectId":target_id}),
        )
        .await;
        let moved = format!("{target}/tasks/{id}");
        update(&owner_api, "DELETE", &moved, &moved, Value::Null).await;
        update(&owner_api, "DELETE", &source, &source, Value::Null).await;
        update(&owner_api, "DELETE", &target, &target, Value::Null).await;
    }
}
