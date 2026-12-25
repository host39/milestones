//! Encrypted accounts, with the real key vault. The tests do what a device does: they seal and
//! open the records, and the server gets nothing else.

#[path = "sealed/history.rs"]
mod history;
#[path = "sealed/quota.rs"]
mod quota;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, ETAG, LOCATION};
use futures_util::stream;
use http_body_util::BodyExt;
use milestones_api::LocalAttachments;
use milestones_database::{DbPool, operations::migrate};
use rsauth::vault::{
    Envelope, Group, Header, Identity, Keys, OsRandom, PublicKey, RecoveryKey, Seat, Trust, new_id,
};
use serde_json::{Value, json};
use tower::ServiceExt;
use tracing::instrument::WithSubscriber;
use uuid::Uuid;

use crate::resources::{Client, failure, sessions, sessions_with_storage};
use crate::sharing::account;
use crate::{Reply, data, register, request, send, unauthorized};

const ID: &str = "018d0000-0000-7000-8000-000000000001";
const LABEL: &str = "milestones/record/v1";
const SEALED: &str = "/api/v1/sealed";
/// In every text the tests write, so that a search of the database finds what is not encrypted.
const SECRET: &str = "Rhubarb";

/// An account and the keys that its device holds.
pub struct Device<'a> {
    pub client: Client<'a>,
    account: String,
    pub keys: Keys,
    pub identity: Identity,
    pub trust: Trust,
}

#[track_caller]
fn done(reply: &Reply) {
    assert_eq!(reply.status, StatusCode::NO_CONTENT, "{}", reply.body);
}

#[track_caller]
fn conflict(reply: &Reply, code: &str) {
    failure(reply, StatusCode::CONFLICT, code);
}

impl<'a> Device<'a> {
    /// Creates the vault and the sharing key. The records are still plaintext.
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
        let vault = keys.create(vec![slot], 1).expect("vault");
        let reply = client
            .write("POST", "/api/auth/vault", None, json!(vault))
            .await;
        assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
        let identity = Identity::generate(random, &account).expect("identity");
        let trust = Trust::new();
        let body = identity
            .save(random, &keys, &trust, 0)
            .expect("sharing key");
        let reply = client
            .write("PUT", "/api/auth/sharing", None, json!(body))
            .await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
        Self {
            client,
            account,
            keys,
            identity,
            trust,
        }
    }

    async fn plain(&self) -> Value {
        let reply = self.client.get(&format!("{SEALED}/plain")).await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
        reply.body["data"].clone()
    }

    /// The records as this device seals them. Files are sealed under a key of their own.
    async fn first(&self, plain: &Value) -> Value {
        let mut records = Vec::new();
        for record in plain["records"].as_array().expect("records") {
            let (kind, id) = (text(&record["kind"]), text(&record["id"]));
            let mut content = record["content"].clone();
            let mut file = Value::Null;
            if kind == "attachment" {
                let source = text(&content["item"]["file_id"]);
                let bytes = download(&self.client, &format!("{SEALED}/plain-files/{source}")).await;
                let key = Keys::generate(&mut OsRandom);
                content["key"] = json!(key.export().as_str());
                file = json!(
                    self.upload(
                        &format!("{SEALED}/spaces/{}/files", self.account),
                        &seal_file(&key, id, &bytes)
                    )
                    .await
                );
            }
            records.push(json!({
                "kind": kind,
                "id": id,
                "content": seal(&self.keys, &self.account, kind, id, 1, &content),
                "fileId": file,
            }));
        }
        json!({"fingerprint": plain["fingerprint"], "records": records})
    }

    async fn enable(&self, body: Value) -> Reply {
        self.client
            .write("POST", &format!("{SEALED}/enable"), None, body)
            .await
    }

    async fn remove_vault_request(&self) -> Value {
        let header = self.client.get("/api/auth/vault").await.body;
        let header: Header = serde_json::from_value(header["data"].clone()).expect("header");
        json!(self.keys.disable(&header, None).expect("disable vault"))
    }

    pub async fn turn_on(&self) {
        let body = self.first(&self.plain().await).await;
        done(&self.enable(body).await);
    }

    pub async fn observed(&self, path: &str) -> String {
        format!("{path}?accountHistory={}", text(&self.history().await))
    }

    pub async fn upload(&self, path: &str, bytes: &[u8]) -> String {
        let reply = send_file(&self.client, path, bytes).await;
        assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
        data(&reply.body, "id").to_owned()
    }

    pub async fn records(&self, space: &str) -> Vec<Value> {
        let mut records = Vec::new();
        loop {
            let after = records
                .last()
                .map_or(json!(0), |last: &Value| last["seq"].clone());
            let path = format!("{SEALED}/spaces/{space}/records?after={after}&limit=7");
            let reply = self.client.get(&path).await;
            assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
            let page = reply.body["items"].as_array().expect("records").clone();
            if page.is_empty() {
                return records;
            }
            records.extend(page);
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

    async fn plaintext(&self) -> Value {
        let mut records = Vec::new();
        let mut seq = json!(0);
        for record in self.records(&self.account).await {
            seq = record["seq"].clone();
            if record["content"].is_null() || record["kind"] == "inbox" {
                continue;
            }
            let mut content = open(&self.keys, &self.account, &record).expect("opens");
            if record["kind"] == "attachment" {
                let key = Keys::import(text(&content["key"])).expect("file key");
                let path = format!("{SEALED}/files/{}", text(&record["fileId"]));
                let sealed = download(&self.client, &path).await;
                let bytes = open_file(&key, text(&record["id"]), &sealed);
                let path = self.observed(&format!("{SEALED}/plain-files")).await;
                let reply = send_file(&self.client, &path, &bytes).await;
                assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
                content["item"]["file_id"] = reply.body["data"]["id"].clone();
            }
            records.push(json!({"kind":record["kind"],"id":record["id"],"content":content}));
        }
        json!({"history":self.history().await,"seq":seq,"records":records})
    }

    pub(crate) async fn turn_off(&self) -> Reply {
        let body = self.plaintext().await;
        self.client
            .write("POST", &format!("{SEALED}/disable"), None, body)
            .await
    }

    /// Changes the group of a space so that exactly `people` are in it.
    async fn seat(&mut self, group: Option<&Group>, id: &str, people: &[&Device<'_>]) -> Group {
        let mut seats = vec![Seat {
            account: self.account.clone(),
            key: self.identity.public(),
            manager: true,
        }];
        for person in people {
            let path = format!("/api/auth/sharing/people/{}", person.account);
            let reply = self.client.get(&path).await;
            let key: PublicKey =
                serde_json::from_value(reply.body["data"].clone()).expect("public key");
            self.trust
                .accept(&person.account, &key, true)
                .expect("accept");
            seats.push(Seat {
                account: person.account.clone(),
                key,
                manager: false,
            });
        }
        let random = &mut OsRandom;
        let (group, change) = match group {
            None => self
                .identity
                .create_group(random, &self.keys, &mut self.trust, id, &seats),
            Some(group) => group.change(
                random,
                &self.identity,
                &self.keys,
                &mut self.trust,
                &seats,
                false,
            ),
        }
        .expect("group");
        let created = format!("/api/auth/sharing/groups/{id}");
        let existing = self.client.get(&created).await.status == StatusCode::OK;
        let reply = if existing {
            self.client
                .write("PUT", &created, None, json!(change))
                .await
        } else {
            let path = "/api/auth/sharing/groups";
            self.client.write("POST", path, None, json!(change)).await
        };
        assert!(reply.status.is_success(), "{}", reply.body);
        group
    }

    /// Takes the seat in the group of a space that this account joined.
    pub async fn take_seat(&self, id: &str) {
        let path = format!("/api/auth/sharing/groups/{id}/accept");
        done(&self.client.write("POST", &path, None, Value::Null).await);
    }

    async fn group(&mut self, id: &str, manager: &Device<'_>) -> Group {
        self.trust
            .accept(&manager.account, &manager.identity.public(), true)
            .expect("accept");
        let path = format!("/api/auth/sharing/groups/{id}");
        let reply = self.client.get(&path).await;
        let state = serde_json::from_value(reply.body["data"].clone()).expect("group state");
        self.identity
            .open_group(&mut self.trust, id, &state)
            .expect("group opens")
    }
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

fn seal_file(keys: &Keys, id: &str, bytes: &[u8]) -> Vec<u8> {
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

async fn send_file(client: &Client<'_>, path: &str, bytes: &[u8]) -> Reply {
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

/// Creates a record and returns its ID and URL.
async fn create(client: &Client<'_>, path: &str, body: Value) -> (String, String) {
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
async fn update(client: &Client<'_>, method: &str, path: &str, parent: &str, body: Value) -> Reply {
    let tag = client.get(parent).await.headers[ETAG]
        .to_str()
        .expect("ETag")
        .to_owned();
    let reply = client.write(method, path, Some(&tag), body).await;
    assert!(reply.status.is_success(), "{method} {path} {}", reply.body);
    reply
}

async fn set_value(client: &Client<'_>, task: &str, field: &(String, String), value: Value) {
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
    project: String,
    /// Paths that must answer the same before and after.
    pub paths: Vec<String>,
}

/// A field of every type with a value on the task, and the first option.
async fn fill_fields(
    client: &Client<'_>,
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
async fn fill_order(client: &Client<'_>, project: &str, tasks: [&str; 2], second: &str) -> String {
    let manual = json!({"title":"Rhubarb list","layout":"table"});
    let (_, manual) = create(client, &format!("{project}/views"), manual).await;
    let revision = client.get(second).await.body["data"]["revision"].clone();
    let place = json!({"taskRevision":revision,"previousId":null,"nextId":tasks[0]});
    let path = format!("{manual}/tasks/{}/move", tasks[1]);
    update(client, "POST", &path, &manual, place).await;

    manual
}

async fn fill_labels(
    client: &Client<'_>,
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

async fn fill_news(client: &Client<'_>, targets: [&str; 2], parents: [&str; 3]) {
    for target in targets {
        let update =
            json!({"state":"atRisk","note":"Rhubarb news","start":null,"target":"2026-09-01"});
        create(client, &format!("{target}/status-updates"), update).await;
    }
    for parent in parents {
        let path = format!("{parent}/attachments");
        let reply = crate::attachments::upload(client, &path, "Rhubarb.txt", b"Rhubarb file").await;
        assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
    }
}

/// Something of every kind.
pub async fn fill(client: &Client<'_>) -> Content {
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
        project,
    }
}

pub async fn answers(client: &Client<'_>, content: &Content) -> Vec<Value> {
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

/// The records without what turning encryption on and off gives anew.
fn comparable(plain: &Value) -> Vec<Value> {
    let mut records = plain["records"].as_array().expect("records").clone();
    for record in &mut records {
        if record["kind"] == "attachment" {
            record["content"]["item"]["file_id"] = Value::Null;
        }
    }
    records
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
    assert_eq!(routes, 22);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn conversion_workers_do_not_wait_for_bodies_without_attachment_storage(pool: DbPool) {
    let (router, user, admin) = sessions(pool).await;
    let guest = register(&router, "observer", None).await;
    let owner = Device::new(&router, &user).await;
    let other = Device::new(&router, &admin).await;
    let third = Device::new(&router, &guest).await;
    let headers =
        || request("POST", "/api/v1/sealed/enable").header(CONTENT_TYPE, "application/json");
    let first = owner.client.headers_only(headers()).await;
    let second = other.client.headers_only(headers()).await;
    let deadline = std::time::Duration::from_secs(15);
    // Both open bodies exceed this deadline. The third caller still has time to run the
    // database conversion on a loaded runner without waiting for either body.
    tokio::time::timeout(deadline, third.turn_on())
        .await
        .expect("an unrelated account converts with both uploads still open");
    drop((first, second));
    tokio::time::timeout(deadline, owner.turn_on())
        .await
        .expect("cancellation releases the first caller's staging turn");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn conversion_rejects_bad_rows_without_logging_record_content(pool: DbPool) {
    const TITLE: &str = "Sensitive goal title for conversion log test";
    let (router, user, _) = sessions(pool.clone()).await;
    let device = Device::new(&router, &user).await;
    let (_, path) = create(&device.client, "/api/v1/goals", json!({"title": TITLE})).await;
    device.turn_on().await;

    // Let PostgreSQL put a record value in the error message, as some validation failures do.
    sqlx::raw_sql(
        "CREATE FUNCTION reject_conversion_goal() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
           RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'Rejected title: ' || NEW.title;
         END; $$;
         CREATE TRIGGER reject_conversion_goal BEFORE INSERT ON goals
         FOR EACH ROW EXECUTE FUNCTION reject_conversion_goal();",
    )
    .execute(&pool)
    .await
    .expect("install fixture rejection");

    let logs = tempfile::NamedTempFile::new().expect("temporary log");
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(logs.reopen().expect("log writer"))
        .finish();
    let rejected = device.turn_off().with_subscriber(subscriber).await;
    failure(&rejected, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    assert_eq!(rejected.body["field"], "records");
    assert!(!rejected.body.to_string().contains(TITLE));
    let logs = std::fs::read_to_string(logs.path()).expect("read temporary log");
    assert!(
        logs.lines().any(|line| {
            line.contains("database.sealed.plain.refused") && line.contains("23514")
        })
    );
    assert!(!logs.contains(TITLE));

    assert_eq!(
        device.client.get(SEALED).await.body["data"]["encrypted"],
        true
    );
    sqlx::query("DROP TRIGGER reject_conversion_goal ON goals")
        .execute(&pool)
        .await
        .expect("remove fixture rejection");
    done(&device.turn_off().await);
    assert_eq!(device.client.get(&path).await.body["data"]["title"], TITLE);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn turning_encryption_on_and_off_keeps_everything_and_shows_nothing(pool: DbPool) {
    let (folder, storage) = storage(&pool).await;
    let files_limit = Some((Arc::clone(&storage), 75_000));
    let (router, user, _) = sessions_with_storage(pool.clone(), files_limit).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let content = fill(&owner).await;
    conflict(
        &owner.get(&format!("{SEALED}/plain")).await,
        "ENCRYPTION_OFF",
    );
    let device = Device::new(&router, &user).await;
    let state = owner.get(SEALED).await.body;
    assert_eq!(state["data"], json!({"available":true,"encrypted":false}));

    let before = device.plain().await;
    let shown = answers(&owner, &content).await;
    assert_eq!(device.plain().await, before, "always the same");
    let kinds: std::collections::BTreeSet<_> = before["records"]
        .as_array()
        .expect("records")
        .iter()
        .map(|record| text(&record["kind"]))
        .collect();
    assert_eq!(kinds.len(), 12, "{kinds:?}");
    assert!(!tables_with(&pool, SECRET).await.is_empty());

    done(&device.enable(device.first(&before).await).await);
    let state = owner.get(SEALED).await.body;
    assert_eq!(state["data"], json!({"available":true,"encrypted":true}));
    assert_eq!(tables_with(&pool, SECRET).await, Vec::<String>::new());
    storage.reconcile().await.expect("removes the plain files");
    assert!(files(&folder).iter().all(|file| !has(file, SECRET)));

    // The routes for plaintext are closed, and the cursor still moves.
    for path in content.paths.iter().map(String::as_str).chain([
        "/api/v1/notifications",
        "/api/v1/backups/current",
        "/api/v1/mcp/settings",
    ]) {
        let reply = owner.get(path).await;
        conflict(&reply, "ACCOUNT_ENCRYPTED");
        assert!(!reply.body.to_string().contains(SECRET));
    }
    let task = json!({"title":SECRET});
    let path = format!("{}/tasks", content.project);
    conflict(
        &owner.write("POST", &path, None, task).await,
        "ACCOUNT_ENCRYPTED",
    );
    conflict(
        &owner.get(&format!("{SEALED}/plain")).await,
        "ACCOUNT_ENCRYPTED",
    );
    assert_eq!(owner.get("/api/v1/changes").await.status, StatusCode::OK);

    done(&device.turn_off().await);
    assert_eq!(comparable(&device.plain().await), comparable(&before));
    assert_eq!(answers(&owner, &content).await, shown);
    storage.reconcile().await.expect("removes the sealed files");
    let left = files(&folder);
    assert!(left.iter().all(|file| !file.starts_with(b"RSF1")));
    assert_eq!(left.iter().filter(|file| has(file, SECRET)).count(), 3);
    let sealed: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM sealed_records) + (SELECT count(*) FROM sealed_accounts)
           + (SELECT count(*) FROM sealed_files WHERE NOT plain)",
    )
    .fetch_one(&pool)
    .await
    .expect("count");
    assert_eq!(sealed, 0);

    // Once more, now that the vault exists.
    device.turn_on().await;
    assert_eq!(tables_with(&pool, SECRET).await, Vec::<String>::new());
    std::fs::remove_dir_all(folder).expect("clean up");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn removing_the_vault_during_upload_leaves_the_plaintext_intact(pool: DbPool) {
    let (router, user, _) = sessions(pool).await;
    let device = Device::new(&router, &user).await;
    let (_, path) = create(&device.client, "/api/v1/goals", json!({"title":SECRET})).await;
    let before = device.client.get(&path).await.body;
    let payload = device.first(&device.plain().await).await;
    let remove = device.remove_vault_request().await;

    // The handler has already checked the vault when it first polls the body.
    let second = router.clone();
    let token = device.client.token.to_owned();
    let body = Body::from_stream(stream::once(async move {
        let client = Client {
            router: &second,
            token: &token,
        };
        done(
            &client
                .write("POST", "/api/auth/vault/disable", None, remove)
                .await,
        );
        serde_json::to_vec(&payload)
    }));
    let upload = request("POST", &format!("{SEALED}/enable"))
        .header(AUTHORIZATION, format!("Bearer {}", device.client.token))
        .header(CONTENT_TYPE, "application/json")
        .body(body)
        .expect("request");
    conflict(&send(&router, upload).await, "ENCRYPTION_OFF");
    assert_eq!(device.client.get(&path).await.body, before);
    assert_eq!(
        device.client.get(SEALED).await.body["data"]["encrypted"],
        false
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn all_live_records_must_be_restored_before_the_vault_can_go(pool: DbPool) {
    let (router, user, _) = sessions(pool).await;
    let device = Device::new(&router, &user).await;
    let (_, path) = create(&device.client, "/api/v1/goals", json!({"title":SECRET})).await;
    let before = device.client.get(&path).await.body;
    device.turn_on().await;
    let remove = device.remove_vault_request().await;
    let remove_path = "/api/auth/vault/disable";
    let refused = device
        .client
        .write("POST", remove_path, None, remove.clone())
        .await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert_eq!(refused.body["code"], "VAULT_IN_USE");

    let sent = device.plaintext().await;
    let mut missing = sent.clone();
    missing["records"] = json!([]);
    let mut renamed = sent.clone();
    renamed["records"][0]["id"] = json!(Uuid::now_v7());
    let mut duplicate = sent.clone();
    duplicate["records"]
        .as_array_mut()
        .expect("records")
        .push(sent["records"][0].clone());
    for rejected in [missing, renamed, duplicate] {
        let reply = device
            .client
            .write("POST", &format!("{SEALED}/disable"), None, rejected)
            .await;
        failure(&reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
        assert_eq!(device.plaintext().await, sent);
    }
    done(&device.turn_off().await);
    done(&device.client.write("POST", remove_path, None, remove).await);
    assert_eq!(device.client.get(&path).await.body, before);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn encryption_starts_only_with_exactly_what_the_account_has(pool: DbPool) {
    let (router, user, root) = sessions(pool.clone()).await;
    let device = Device::new(&router, &user).await;
    let other = Client {
        router: &router,
        token: data(&root, "token"),
    };
    let goal = json!({"title":SECRET});
    let (goal_id, goal_url) = create(&device.client, "/api/v1/goals", goal.clone()).await;
    let plain = device.plain().await;
    let first = device.first(&plain).await;

    let mut missing = first.clone();
    missing["records"].as_array_mut().expect("records").pop();
    let mut twice = first.clone();
    let again = twice["records"][0].clone();
    twice["records"]
        .as_array_mut()
        .expect("records")
        .push(again);
    for body in [missing, twice] {
        failure(
            &device.enable(body).await,
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
        );
    }
    let mut foreign = first.clone();
    let stranger = Keys::generate(&mut OsRandom);
    foreign["records"][0]["content"] =
        seal(&stranger, &device.account, "goal", &goal_id, 1, &json!({}));
    conflict(&device.enable(foreign).await, "ENCRYPTION_KEY_REPLACED");
    // Another device adds something while this one seals.
    create(&device.client, "/api/v1/goals", goal).await;
    conflict(&device.enable(first).await, "SEALED_CONFLICT");

    // Sharing in plaintext ends first.
    crate::sharing::join(&device.client, &other, &goal_url, "root", "viewer").await;
    failure(
        &device.client.get(&format!("{SEALED}/plain")).await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "SHARING_ACTIVE",
    );
    let member = format!("{goal_url}/members/{}", account(&root));
    done(
        &device
            .client
            .write("DELETE", &member, None, Value::Null)
            .await,
    );
    device.turn_on().await;

    // Nobody shares plaintext with an encrypted account.
    let (_, theirs) = create(&other, "/api/v1/goals", json!({"title":"Theirs"})).await;
    let invitation = json!({"account":"gardener","role":"viewer"});
    failure(
        &other
            .write("POST", &format!("{theirs}/members"), None, invitation)
            .await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "MEMBER_ENCRYPTED",
    );
    // A write that was checked before the account was encrypted does not get through.
    let late = sqlx::query(
        "INSERT INTO records (id, owner_id, kind, created_at, updated_at)
         VALUES ('018d0000-0000-7000-8000-000000000009', $1::uuid, 'goal', 0, 0)",
    )
    .bind(&device.account)
    .execute(&pool)
    .await;
    assert!(late.is_err());
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn devices_exchange_changes_and_notice_conflicts(pool: DbPool) {
    let (router, user, root) = sessions(pool.clone()).await;
    let device = Device::new(&router, &user).await;
    let stranger = Device::new(&router, &root).await;
    let id = Uuid::now_v7().to_string();
    let space = device.account.clone();
    let change = |keys: &Keys, version: i64| {
        let content = seal(keys, &space, "goal", &id, version, &json!({"n":version}));
        json!([{"spaceId":space,"kind":"goal","id":id,"version":version,"content":content,"fileId":null}])
    };
    failure(
        &device.save(change(&device.keys, 1)).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    device.turn_on().await;
    stranger.turn_on().await;
    let cursor = device.client.get("/api/v1/changes").await.body;
    done(&device.save(change(&device.keys, 1)).await);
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
    for reply in [
        stranger.save(change(&stranger.keys, 2)).await,
        stranger
            .client
            .get(&format!("{SEALED}/spaces/{space}/records"))
            .await,
    ] {
        failure(&reply, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
    }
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

    let mut removal =
        json!([{"spaceId":space,"kind":"goal","id":id,"version":2,"content":null,"fileId":null}]);
    failure(
        &device.save(removal.clone()).await,
        StatusCode::BAD_REQUEST,
        "VALIDATION_ERROR",
    );
    let marker = seal(&device.keys, &space, "goal", &id, 2, &Value::Null);
    removal[0]["removal"] = marker.clone();
    let mut both = change(&device.keys, 2);
    both[0]["removal"] = marker.clone();
    failure(
        &device.save(both).await,
        StatusCode::BAD_REQUEST,
        "VALIDATION_ERROR",
    );
    done(&device.save(removal).await);
    let records = device.records(&space).await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["content"], Value::Null);
    assert_eq!(records[0]["removal"], marker);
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
    done(&stranger.save(json!([add(&other)])).await);

    // Turning off needs the newest position.
    let body = json!({"history":device.history().await,"seq":1,"records":[]});
    let path = format!("{SEALED}/disable");
    conflict(
        &device.client.write("POST", &path, None, body).await,
        "SEALED_CONFLICT",
    );
    let header = device.client.get("/api/auth/vault").await.body["data"].clone();
    let header: Header = serde_json::from_value(header).expect("header");
    assert!(device.keys.verify(&header, None).is_ok());
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn stale_history_refuses_atomic_restore_conversion_and_sharing(pool: DbPool) {
    let (router, user, _) = sessions(pool.clone()).await;
    let mut device = Device::new(&router, &user).await;
    device.turn_on().await;
    let history = device.history().await;
    let shared = new_id(&mut OsRandom);
    device.seat(None, &shared, &[]).await;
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
    let seq = device.spaces().await["spaces"][0]["seq"].clone();
    sqlx::query("UPDATE sealed_spaces SET previous_history=history, history=gen_random_uuid(), restore_seq=seq")
        .execute(&pool).await.expect("restore");
    for path in ["changes", "restore"] {
        let reply = device
            .client
            .write("POST", &format!("{SEALED}/{path}"), None, changes.clone())
            .await;
        conflict(&reply, "SEALED_HISTORY_CHANGED");
    }
    let disable = json!({"history":history,"seq":seq,"records":[]});
    let reply = device
        .client
        .write("POST", &format!("{SEALED}/disable"), None, disable)
        .await;
    conflict(&reply, "SEALED_HISTORY_CHANGED");
    let share = json!({"accountHistory":history,"target":{"kind":"goal","id":id,"goalId":null}});
    let reply = device
        .client
        .write("PUT", &format!("{SEALED}/spaces/{shared}"), None, share)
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
    done(
        &device
            .client
            .write("POST", &format!("{SEALED}/restore"), None, changes)
            .await,
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn two_owners_can_share_projects_with_the_same_imported_target_id(pool: DbPool) {
    let (router, first, second) = sessions(pool).await;
    let mut owner = Device::new(&router, &first).await;
    let mut other = Device::new(&router, &second).await;
    owner.turn_on().await;
    other.turn_on().await;

    let target = Uuid::now_v7();
    let project = |history: Value| json!({"accountHistory":history,"target":{"kind":"project","id":target,"goalId":null}});
    let first_space = new_id(&mut OsRandom);
    let second_space = new_id(&mut OsRandom);
    owner.seat(None, &first_space, &[]).await;
    other.seat(None, &second_space, &[]).await;
    let first_url = format!("{SEALED}/spaces/{first_space}");
    let second_url = format!("{SEALED}/spaces/{second_space}");
    for (device, url) in [(&owner, &first_url), (&other, &second_url)] {
        let reply = device
            .client
            .write("PUT", url, None, project(device.history().await))
            .await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
        assert!(Uuid::parse_str(data(&reply.body, "history")).is_ok());
    }

    let duplicate = new_id(&mut OsRandom);
    owner.seat(None, &duplicate, &[]).await;
    conflict(
        &owner
            .client
            .write(
                "PUT",
                &format!("{SEALED}/spaces/{duplicate}"),
                None,
                project(owner.history().await),
            )
            .await,
        "SEALED_CONFLICT",
    );
    for (device, own, foreign) in [
        (&owner, &first_space, &second_space),
        (&other, &second_space, &first_space),
    ] {
        let response = device.spaces().await;
        let spaces = response["spaces"].as_array().unwrap();
        assert!(spaces.iter().any(|space| space["id"] == json!(own)));
        assert!(!spaces.iter().any(|space| space["id"] == json!(foreign)));
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn encrypted_invitations_are_bounded_and_can_be_declined(pool: DbPool) {
    let (router, user, root) = sessions(pool.clone()).await;
    let third = register(&router, "observer", None).await;
    let owner = Device::new(&router, &user).await;
    let member = Device::new(&router, &root).await;
    let other = Device::new(&router, &third).await;
    owner.turn_on().await;
    member.turn_on().await;
    other.turn_on().await;
    let owner_id = Uuid::parse_str(&owner.account).expect("owner");
    let recipient = Uuid::parse_str(&member.account).expect("recipient");
    // Opaque large rows. Reading an invitation must never touch these records.
    let spaces: Vec<Uuid> = sqlx::query_scalar(
        "WITH added AS (
           INSERT INTO sealed_spaces (id, owner_id, kind, record_id, seq)
           SELECT uuidv7(), $1, 'project', uuidv7(), 1 FROM generate_series(1,30)
           RETURNING id, record_id
         )
         INSERT INTO sealed_records (space_id, kind, id, version, seq, kid, sealed)
         SELECT id, 'project', record_id, 1, 1, repeat('A',22), repeat('B',2097152) FROM added
         RETURNING space_id",
    )
    .bind(owner_id)
    .fetch_all(&pool)
    .await
    .expect("large projects");
    let mut offer = json!({
        "accountId":recipient,"role":"viewer","invitedAs":"root",
        "title":{"kid":"A".repeat(22),"sealed":"C".repeat(960)}
    });
    let history = owner.history().await;
    for (index, space) in spaces.iter().enumerate() {
        let path = format!(
            "{SEALED}/spaces/{space}/members?accountHistory={}",
            text(&history)
        );
        let reply = owner.client.write("POST", &path, None, offer.clone()).await;
        if index < 20 {
            done(&reply);
        } else {
            failure(&reply, StatusCode::TOO_MANY_REQUESTS, "INVITE_RATE_LIMITED");
        }
    }
    let path = format!("{SEALED}/invitations");
    let received = member.client.get(&path).await;
    assert_eq!(received.body["total"], 20);
    assert!(serde_json::to_vec(&received.body).expect("json").len() < 100 * 1024);
    assert!(member.spaces().await.get("invitations").is_none());
    // Older accounts may have more invitations than the limit. Serve the oldest
    // first so answering one makes room to see the next.
    sqlx::query(
        "WITH old AS (
           INSERT INTO sealed_spaces (owner_id, id, kind, record_id)
           SELECT $1, uuidv7(), 'goal', uuidv7() FROM generate_series(1,13) RETURNING id
         )
         INSERT INTO sealed_members(space_id,account_id,role,invited_as)
         SELECT id, $2, 'viewer', 'root' FROM old",
    )
    .bind(owner_id)
    .bind(recipient)
    .execute(&pool)
    .await
    .expect("legacy invitations");
    let space: Uuid = sqlx::query_scalar(
        "INSERT INTO sealed_spaces(owner_id,id,kind,record_id)
         VALUES ($1,uuidv7(),'goal',uuidv7()) RETURNING id",
    )
    .bind(Uuid::parse_str(&other.account).expect("sender"))
    .fetch_one(&pool)
    .await
    .expect("space");
    let send = other
        .observed(&format!("{SEALED}/spaces/{space}/members"))
        .await;
    let full = other.client.write("POST", &send, None, offer.clone()).await;
    failure(
        &full,
        StatusCode::UNPROCESSABLE_ENTITY,
        "TOO_MANY_INVITATIONS",
    );
    for _ in 0..2 {
        let list = member.client.get(&path).await.body;
        assert_eq!(list["total"], 32);
        let legacy = &list["items"][31];
        assert!(legacy["title"].is_null());
        let decline = member
            .observed(&format!(
                "{SEALED}/spaces/{}/invitation",
                text(&legacy["spaceId"])
            ))
            .await;
        done(
            &member
                .client
                .write("DELETE", &decline, None, Value::Null)
                .await,
        );
    }
    done(&other.client.write("POST", &send, None, offer.clone()).await);
    offer["title"]["sealed"] = json!("C".repeat(961));
    let rejected = other.client.write("POST", &send, None, offer).await;
    assert_eq!(rejected.status, StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn people_share_a_project_under_a_key_of_its_own(pool: DbPool) {
    let (folder, storage) = storage(&pool).await;
    let (router, user, root) = sessions_with_storage(pool.clone(), Some((storage, 75_000))).await;
    let outsider = register(&router, "observer", None).await;
    let mut owner = Device::new(&router, &user).await;
    let mut member = Device::new(&router, &root).await;
    let outsider = Device::new(&router, &outsider).await;
    owner.turn_on().await;

    let reply = owner.find("root").await;
    assert_eq!(data(&reply.body, "id"), member.account);
    failure(
        &owner.find("nobody").await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "ACCOUNT_NOT_FOUND",
    );
    conflict(&outsider.find("root").await, "ACCOUNT_NOT_ENCRYPTED");

    // The space belongs to whoever manages the group.
    let project = Uuid::now_v7().to_string();
    let space = new_id(&mut OsRandom);
    let path = format!("{SEALED}/spaces/{space}");
    let target = json!({"accountHistory":owner.history().await,"target":{"kind":"project","id":project,"goalId":null}});
    failure(
        &owner.client.write("PUT", &path, None, target.clone()).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    let group = owner.seat(None, &space, &[]).await;
    let created = owner.client.write("PUT", &path, None, target.clone()).await;
    let saved = owner.client.write("PUT", &path, None, target).await;
    assert_eq!(created.status, StatusCode::OK, "{}", created.body);
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    assert_eq!(data(&created.body, "history"), data(&saved.body, "history"));

    let title = json!({"title":SECRET});
    let row = |keys: &Keys, kind: &str, id: &str, version: i64, file: Value| {
        let content = seal(keys, &space, kind, id, version, &title);
        json!([{"spaceId":space,"kind":kind,"id":id,"version":version,"content":content,"fileId":file}])
    };
    done(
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

    let members = owner.observed(&format!("{path}/members")).await;
    let invitation =
        |account: &str, role: &str| json!({"accountId":account,"role":role,"invitedAs":"root"});
    let mut body = invitation(&member.account, "viewer");
    body["title"] = seal(
        group.keys(),
        &space,
        "invitation",
        &project,
        1,
        &json!(SECRET),
    );
    failure(
        &owner
            .client
            .write("POST", &members, None, body.clone())
            .await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "MEMBER_NOT_ENCRYPTED",
    );
    member.turn_on().await;
    outsider.turn_on().await;
    done(&owner.client.write("POST", &members, None, body).await);
    let group = owner.seat(Some(&group), &space, &[&member]).await;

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
    let key = member.group(&space, &owner).await;
    let preview =
        json!({"kind":"invitation","id":project,"version":1,"content":open_invitation["title"]});
    assert_eq!(open(key.keys(), &space, &preview), Some(json!(SECRET)));
    let records = format!("{path}/records");
    failure(
        &member.client.get(&records).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    let seen = owner.spaces().await["spaces"].clone();
    let shared = |spaces: &Value| {
        let spaces = spaces.as_array().expect("spaces");
        let found = spaces.iter().find(|item| item["id"] == json!(space));
        found.cloned().expect("space")
    };
    assert_eq!(shared(&seen)["members"][0]["joined"], false);
    let invitation_path = member.observed(&format!("{path}/invitation")).await;
    done(
        &member
            .client
            .write("POST", &invitation_path, None, Value::Null)
            .await,
    );
    member.take_seat(&space).await;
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
    done(&member.save(new_work).await);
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
    done(&member.save(attachment_row).await);
    let bytes = download(&owner.client, &file_path).await;
    assert_eq!(open_file(&file_key, &attachment, &bytes), SECRET.as_bytes());
    let upload = format!("{path}/files");
    let owner_upload = owner.observed(&upload).await;
    let plain = send_file(&owner.client, &owner_upload, SECRET.as_bytes()).await;
    failure(&plain, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    for reply in [
        outsider.client.get(&file_path).await,
        outsider.client.get(&records).await,
        send_file(&outsider.client, &upload, &sealed).await,
    ] {
        failure(&reply, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
    }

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
    let before = files(&folder);
    // Remove the member after the upload passed its initial role check.
    let second = router.clone();
    let token = owner.client.token.to_owned();
    let upload = member.observed(&upload).await;
    let body = Body::from_stream(stream::once(async move {
        let client = Client {
            router: &second,
            token: &token,
        };
        done(&client.write("DELETE", &place, None, Value::Null).await);
        Ok::<_, std::convert::Infallible>(sealed)
    }));
    let request = request("POST", &upload)
        .header(AUTHORIZATION, format!("Bearer {}", member.client.token))
        .header(CONTENT_TYPE, "application/octet-stream")
        .body(body)
        .expect("request");
    failure(
        &send(&router, request).await,
        StatusCode::FORBIDDEN,
        "FORBIDDEN",
    );
    assert_eq!(files(&folder), before);
    failure(
        &member.client.get(&records).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    let next = owner.seat(Some(&group), &space, &[]).await;
    assert_ne!(next.keys().kid().to_string(), key.keys().kid().to_string());
    conflict(
        &owner
            .save(row(group.keys(), "work", &work, 2, Value::Null))
            .await,
        "ENCRYPTION_KEY_REPLACED",
    );
    done(
        &owner
            .save(row(next.keys(), "work", &work, 2, Value::Null))
            .await,
    );

    // Encryption stays on while something is shared, and the space ends once it is empty.
    failure(
        &owner.turn_off().await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "SHARING_ACTIVE",
    );
    failure(
        &owner
            .client
            .write("DELETE", &owner.observed(&path).await, None, Value::Null)
            .await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "SPACE_NOT_EMPTY",
    );
    let position = shared(&owner.spaces().await["spaces"])["seq"].clone();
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
                "content":null,"removal":marker,"fileId":null})
        })
        .collect();
    done(&owner.save(json!(removals)).await);
    done(
        &owner
            .client
            .write("DELETE", &owner.observed(&path).await, None, Value::Null)
            .await,
    );
    let group = format!("/api/auth/sharing/groups/{space}");
    assert_eq!(owner.client.get(&group).await.status, StatusCode::NOT_FOUND);
    done(&owner.turn_off().await);
    std::fs::remove_dir_all(folder).expect("clean up");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn decryption_bounds_device_timestamps_and_leaves_existing_work_editable(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let projects = "/api/v1/projects";
    for (seconds, session, colleague, name) in [
        (3600, &user, &root, "root"),
        (365 * 86400, &root, &user, "gardener"),
    ] {
        let device = Device::new(&router, session).await;
        let owner = &device.client;
        let editor = Client {
            router: &router,
            token: data(colleague, "token"),
        };
        let (_, source) = create(owner, projects, json!({"title":"Beds"})).await;
        let (target_id, target) = create(owner, projects, json!({"title":"Garden"})).await;
        let (id, task) = create(
            owner,
            &format!("{source}/tasks"),
            json!({"title":"Dig","end":"2099-12-01"}),
        )
        .await;
        let future = jiff::Timestamp::from_second(jiff::Timestamp::now().as_second() + seconds)
            .expect("future");
        let mut plain = device.plain().await;
        for row in plain["records"].as_array_mut().expect("records") {
            match row["kind"].as_str().expect("kind") {
                "activity" => row["content"]["at"] = json!(future),
                "project" | "work" => {
                    let field = if row["kind"] == "work" {
                        "item"
                    } else {
                        "header"
                    };
                    let record = &mut row["content"][field]["record"];
                    record["created_at"] = json!(future);
                    record["updated_at"] = json!(future);
                    if !record["deleted_at"].is_null() {
                        record["deleted_at"] = json!(future);
                    }
                }
                _ => {}
            }
        }
        done(&device.enable(device.first(&plain).await).await);
        done(&device.turn_off().await);
        let now = jiff::Timestamp::now();
        for path in [&source, &target, &task] {
            let item = owner.get(path).await.body;
            for field in ["createdAt", "updatedAt"] {
                assert!(data(&item, field).parse::<jiff::Timestamp>().expect("date") <= now);
            }
        }
        assert_eq!(owner.get(&task).await.body["data"]["end"], "2099-12-01");
        crate::sharing::join(owner, &editor, &source, name, "editor").await;
        update(&editor, "PATCH", &task, &task, json!({"title":"Plant"})).await;
        let member = format!("{source}/members/{}", account(colleague));
        done(&owner.write("DELETE", &member, None, Value::Null).await);
        update(owner, "PATCH", &task, &task, json!({"title":"Harvest"})).await;
        update(
            owner,
            "POST",
            &format!("{task}/move"),
            &task,
            json!({"projectId":target_id}),
        )
        .await;
        let moved = format!("{target}/tasks/{id}");
        update(owner, "DELETE", &moved, &moved, Value::Null).await;
        update(owner, "DELETE", &source, &source, Value::Null).await;
        update(owner, "DELETE", &target, &target, Value::Null).await;
    }
}
