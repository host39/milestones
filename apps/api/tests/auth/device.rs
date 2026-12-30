//! Runs planning tests on two unlocked devices for each account. Each device changes through the
//! real server so the next one has to synchronize. People confirm each other's keys in the harness.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::thread;

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::extract::{Request, State};
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::middleware::{Next, from_fn, from_fn_with_state, map_response};
use axum::response::Response;
use milestones_client::{Call, Engine, Fault, Me, Payload, Reply, Server};
use milestones_database::DbPool;
use milestones_device::{Store, planning};
use milestones_middleware::{
    Caller, CorsOptions, People, REQUEST_ID_HEADER, cors, deadline, method_not_allowed, request_id,
    security_headers,
};
use rsauth::RsAuth;
use rsauth::vault::{Keys, OsRandom, RecoveryKey, Slot, new_id};
use serde_json::{Value, json};
use tokio::runtime::{Builder, Handle};
use tokio::sync::{mpsc, oneshot};
use tower::ServiceExt;
use uuid::Uuid;

pub fn openapi() -> Value {
    serde_json::to_value(milestones_planning::router().into_openapi())
        .expect("planning OpenAPI document")
}

/// Keys with a recovery key, which is all that an account needs.
pub fn new_vault() -> (Keys, Vec<Slot>) {
    let random = &mut OsRandom;
    let keys = Keys::generate(random);
    let (id, recovery) = (new_id(random), RecoveryKey::generate(random));
    let slot = keys
        .recovery(random, &id, "Recovery key", &recovery)
        .expect("recovery slot");
    (keys, vec![slot])
}

/// The server behind a session, as a device reaches it.
#[derive(Clone)]
pub struct Session {
    pub router: Router,
    pub token: String,
    /// The connections to the database belong to the test and not to the thread of a device.
    pub runtime: Handle,
}

#[async_trait(?Send)]
impl Server for Session {
    async fn send(&self, call: Call) -> Option<Reply> {
        let mut request = axum::http::Request::builder()
            .method(call.method.as_str())
            .uri(call.path)
            .header(AUTHORIZATION, format!("Bearer {}", self.token));
        for (name, value) in call.headers {
            request = request.header(name, value);
        }
        let body = match call.payload {
            Payload::Empty => Body::empty(),
            Payload::Json(body) => {
                request = request.header(CONTENT_TYPE, "application/json");
                Body::from(body)
            }
            Payload::Bytes(bytes) => {
                request = request.header(CONTENT_TYPE, "application/octet-stream");
                Body::from(bytes)
            }
        };
        let response = self
            .router
            .clone()
            .oneshot(request.body(body).expect("request"));
        let answer = self.runtime.spawn(async move {
            let (parts, body) = response.await.expect("infallible").into_parts();
            let body = to_bytes(body, usize::MAX).await.expect("body");
            Reply {
                status: parts.status.as_u16(),
                headers: parts
                    .headers
                    .iter()
                    .map(|(name, value)| {
                        let value = value.to_str().expect("text header").to_owned();
                        (name.to_string(), value)
                    })
                    .collect(),
                body: body.to_vec(),
            }
        });
        Some(answer.await.expect("the server answers"))
    }
}

type Question = (Call, oneshot::Sender<Reply>);

/// Two devices of one account, on a thread of their own like in a browser.
async fn run(
    session: Session,
    me: Me,
    mut questions: mpsc::UnboundedReceiver<Question>,
    ready: oneshot::Sender<()>,
) {
    let first = Engine::connect(session.clone(), me.clone(), None, None)
        .await
        .expect("the default vault opens");
    let second = Engine::connect(session, me, None, None)
        .await
        .expect("another device opens");
    let _ = ready.send(());
    let mut turn = [(&first, &second), (&second, &first)].into_iter().cycle();
    while let Some((call, answer)) = questions.recv().await {
        let (device, other) = turn.next().expect("devices");
        let mut synced = device.sync().await;
        // Only the device which re-invited a former member can finish that
        // grant without another confirmation. Give it a turn before checking.
        if synced.is_ok()
            && device
                .problems()
                .await
                .iter()
                .any(|problem| problem.code == "MEMBER_NEW")
        {
            other.sync().await.expect("sync the inviting device");
            synced = device.sync().await;
        }
        let accepting = call
            .path
            .strip_prefix("/api/v1/invitations/")
            .and_then(|path| path.strip_suffix("/accept"))
            .and_then(|id| id.parse::<Uuid>().ok())
            .filter(|_| call.method == "POST");
        trust_new_people(device).await;
        let reply = match synced {
            Ok(()) => trusting(device, call).await,
            Err(fault) => fault.into_reply().await,
        };
        let mut problems = device.problems().await;
        // Rejoining asks the owner's device for a seat. Only this just-accepted
        // space may be temporarily closed, and the next request must open it.
        if let Some(id) = accepting
            && reply.is_success()
        {
            problems.retain(|problem| {
                problem.code != "CLOSED" || problem.target.is_none_or(|target| target.id != id)
            });
        }
        assert!(problems.is_empty(), "{problems:?}");
        // The test may have stopped waiting.
        answer.send(reply).unwrap_or_default();
    }
}

/// The test user confirms exactly the account, code and names the device showed.
pub fn confirm_contact(call: &mut Call, key: &Value) {
    let answer = json!([key["account"], key["code"], key["contact"]]);
    call.headers
        .push(("x-confirmed-contact".to_owned(), answer.to_string()));
}

async fn trust_new_people(device: &Engine<Session>) -> bool {
    let mut changed = false;
    for problem in device.problems().await {
        if let ("KEY_NEW", Some(account)) = (problem.code, problem.account) {
            let key = device.key_of(account).await.expect("key").expect("key");
            let accepted = device.accept_key(account, &key.code, true).await;
            accepted.expect("the key is accepted");
            changed = true;
        }
    }
    changed
}

/// Accepts the key of whoever a request meets for the first time.
async fn trusting(device: &Engine<Session>, mut call: Call) -> Reply {
    let reply = device.request(call.clone()).await;
    // Only the invitation list opens pending titles.
    if call.method == "GET" && call.path == "/api/v1/invitations" && trust_new_people(device).await
    {
        return device.request(call).await;
    }
    if !matches!(reply.code(), Some("KEY_NEW" | "KEY_CONFIRM")) {
        return reply;
    }
    let body: Value = serde_json::from_slice(&reply.body).expect("JSON");
    let key = &body["details"]["key"];
    let account = key["account"].as_str().expect("account");
    let account = account.parse().expect("account ID");
    let code = key["code"].as_str().expect("code");
    if reply.code() == Some("KEY_NEW") {
        let accepted: Result<(), Fault> = device.accept_key(account, code, true).await;
        accepted.expect("the key is accepted");
    }
    confirm_contact(&mut call, key);
    device.request(call).await
}

type WeakAccounts = Weak<Mutex<HashMap<Uuid, mpsc::UnboundedSender<Question>>>>;
type Accounts = Arc<Mutex<HashMap<Uuid, mpsc::UnboundedSender<Question>>>>;

/// By test database, because a test may start the app twice. The devices end with the app, and
/// give back their connections.
static DEVICES: LazyLock<Mutex<HashMap<String, WeakAccounts>>> = LazyLock::new(Default::default);

#[derive(Clone)]
struct Devices {
    accounts: Accounts,
    server: Router,
}

impl Devices {
    async fn start(&self, me: Me, token: String) {
        let ready = {
            let mut accounts = self.accounts.lock().expect("accounts");
            let std::collections::hash_map::Entry::Vacant(entry) = accounts.entry(me.id) else {
                return;
            };
            let (sender, questions) = mpsc::unbounded_channel();
            let (initialized, ready) = oneshot::channel();
            let session = Session {
                router: self.server.clone(),
                token,
                runtime: Handle::current(),
            };
            thread::spawn(move || {
                let runtime = Builder::new_current_thread().build().expect("runtime");
                runtime.block_on(run(session, me, questions, initialized));
            });
            entry.insert(sender);
            ready
        };
        ready.await.expect("both devices start");
    }
}

async fn on_device(
    State(devices): State<Devices>,
    caller: Caller,
    request: Request,
    next: Next,
) -> Response {
    let sender = {
        let accounts = devices.accounts.lock().expect("accounts");
        accounts.get(&caller.user_id).cloned()
    };
    // A device compares positions on the server too, and has none of its own to show.
    if request.uri().path() == "/api/v1/changes" {
        return devices.server.oneshot(request).await.expect("infallible");
    }
    let Some(sender) = sender else {
        return next.run(request).await;
    };
    let (parts, body) = request.into_parts();
    let body: Bytes = to_bytes(body, usize::MAX).await.expect("body");
    let call = Call {
        method: parts.method.to_string(),
        path: parts.uri.to_string(),
        headers: parts
            .headers
            .iter()
            .map(|(name, value)| {
                let value = value.to_str().unwrap_or_default().to_owned();
                (name.to_string(), value)
            })
            .collect(),
        payload: if body.is_empty() {
            Payload::Empty
        } else {
            Payload::Json(String::from_utf8_lossy(&body).into_owned())
        },
    };
    let (answer, reply) = oneshot::channel();
    sender.send((call, answer)).expect("the devices run");
    let reply = reply.await.expect("the device answers");
    let mut response = Response::builder().status(reply.status);
    for (name, value) in reply.headers {
        response = response.header(name, value);
    }
    let mut body = reply.body;
    if reply.status >= 400 {
        // A device has no request IDs, which the tests expect in every error.
        let id = parts.headers[REQUEST_ID_HEADER].to_str().expect("ID");
        let mut error: Value = serde_json::from_slice(&body).expect("JSON");
        error["requestId"] = json!(id);
        body = error.to_string().into_bytes();
    }
    response.body(Body::from(body)).expect("response")
}

/// Opens the default vault when an account gets its first session.
async fn on_server(State(devices): State<Devices>, request: Request, next: Next) -> Response {
    let registers = request.uri().path() == crate::REGISTER_FINISH;
    let response = next.run(request).await;
    if !registers || response.status() != StatusCode::CREATED {
        return response;
    }
    let (parts, body) = response.into_parts();
    let body = to_bytes(body, usize::MAX).await.expect("body");
    let session: Value = serde_json::from_slice(&body).unwrap_or_default();
    let (data, user) = (&session["data"], &session["data"]["user"]);
    if let (Some(token), Some(id)) = (data["token"].as_str(), user["id"].as_str()) {
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let me = Me {
            id: id.parse().expect("account ID"),
            name: text(&user["displayName"]),
            username: text(&user["username"]),
        };
        devices.start(me, token.to_owned()).await;
    }
    Response::from_parts(parts, Body::from(body))
}

async fn private(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    response
}

pub fn over(db: DbPool, auth: &RsAuth, server: Router) -> Router {
    let options = db.connect_options();
    let name = options.get_database().unwrap_or_default().to_owned();
    let accounts = {
        let mut running = DEVICES.lock().expect("devices");
        let accounts = running.get(&name).and_then(Weak::upgrade);
        let accounts = accounts.unwrap_or_default();
        running.insert(name, Arc::downgrade(&accounts));
        accounts
    };
    let devices = Devices {
        accounts,
        server: server.clone(),
    };
    // Only its routes matter: the devices answer.
    let services = planning(&Store::default(), People::new(auth.service().clone()));
    let (router, _) = milestones_planning::router()
        .with_state::<()>(services)
        .split_for_parts();
    router
        .route_layer(from_fn_with_state(devices.clone(), on_device))
        .route_layer(from_fn(deadline))
        .route_layer(auth.guard())
        .route_layer(map_response(private))
        .method_not_allowed_fallback(method_not_allowed)
        .layer(from_fn(request_id))
        .layer(cors(CorsOptions {
            allow_localhost: true,
            allowed_origins: Vec::new(),
        }))
        .layer(from_fn(security_headers))
        .fallback_service(server.layer(from_fn_with_state(devices, on_server)))
}
