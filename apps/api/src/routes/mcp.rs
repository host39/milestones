//! Stateless Streamable HTTP for personal access tokens and selected owned projects.

use axum::extract::{DefaultBodyLimit, Request, State, rejection::JsonRejection};
use axum::http::{HeaderMap, StatusCode, header::ORIGIN};
use axum::middleware::{Next, from_fn, map_response};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router, routing::post};
use milestones_middleware::Caller;
use milestones_tools::{Invocation, ReadError, ReadTool, ReadTools};
use rsauth::{RsAuth, Scope};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::config::AppState;
use crate::routes::private;

const VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];
const PROTOCOL_VERSION: &str = "mcp-protocol-version";

pub(crate) fn router(auth: &RsAuth) -> Router<AppState> {
    Router::new()
        .route("/mcp", post(receive))
        .route_layer(DefaultBodyLimit::max(16 * 1024))
        .route_layer(auth.guard().scope(Scope::Read))
        .route_layer(from_fn(transport))
        .route_layer(map_response(private))
}

async fn transport(request: Request, next: Next) -> Response {
    if request.headers().contains_key(ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !valid_version_header(request.headers()) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    next.run(request).await
}

fn valid_version_header(headers: &HeaderMap) -> bool {
    let mut versions = headers.get_all(PROTOCOL_VERSION).iter();
    versions.next().is_none_or(|value| {
        value.to_str().is_ok_and(|value| VERSIONS.contains(&value)) && versions.next().is_none()
    })
}

#[derive(Deserialize)]
struct ToolCall {
    name: String,
    #[serde(default = "empty_arguments")]
    arguments: Value,
}

fn empty_arguments() -> Value {
    json!({})
}

fn invalid_request(id: Value) -> Response {
    rpc_error(StatusCode::BAD_REQUEST, id, -32600, "Invalid Request")
}

fn rpc_error(status: StatusCode, id: Value, code: i32, message: &'static str) -> Response {
    (
        status,
        Json(json!({"jsonrpc":"2.0", "id":id, "error":{"code":code, "message":message}})),
    )
        .into_response()
}

fn reply(id: &Value, result: Value) -> Response {
    Json(json!({"jsonrpc":"2.0", "id":id, "result":result})).into_response()
}

fn tool_result(text: String, is_error: bool) -> Value {
    json!({"content":[{"type":"text", "text":text}], "isError":is_error})
}

async fn receive(
    State(state): State<AppState>,
    caller: Caller,
    request: Result<Json<Value>, JsonRejection>,
) -> Response {
    let Json(request) = match request {
        Ok(request) => request,
        Err(JsonRejection::JsonSyntaxError(_)) => {
            return rpc_error(StatusCode::BAD_REQUEST, Value::Null, -32700, "Parse error");
        }
        Err(error) => return error.into_response(),
    };
    let Some(method) = request.get("method").and_then(Value::as_str) else {
        return invalid_request(Value::Null);
    };
    if request["jsonrpc"] != "2.0" {
        return invalid_request(Value::Null);
    }
    let Some(id) = request.get("id") else {
        // The server does no work for notifications and acknowledges them without a JSON body.
        return StatusCode::ACCEPTED.into_response();
    };
    if !(id.is_string() || id.is_i64() || id.is_u64()) {
        return invalid_request(Value::Null);
    }
    let params = &request["params"];
    let result = match method {
        "initialize" => {
            let Some(requested) = params["protocolVersion"].as_str() else {
                return rpc_error(StatusCode::OK, id.clone(), -32602, "Invalid params");
            };
            let version = VERSIONS
                .iter()
                .copied()
                .find(|value| *value == requested)
                .unwrap_or(VERSIONS[0]);
            json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "milestones", "version": env!("CARGO_PKG_VERSION")}
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": ReadTool::ALL.into_iter()
            .filter(|tool| *tool != ReadTool::GetGoal)
            .map(ReadTool::definition).collect::<Vec<_>>()}),
        "tools/call" => invoke(&state, caller, params.clone()).await,
        _ => return rpc_error(StatusCode::OK, id.clone(), -32601, "Method not found"),
    };
    reply(id, result)
}

async fn invoke(state: &AppState, caller: Caller, params: Value) -> Value {
    let Ok(input) = serde_json::from_value::<ToolCall>(params) else {
        return tool_result(ReadError::InvalidArguments.to_string(), true);
    };
    if input.name == ReadTool::GetGoal.name() {
        return tool_result(ReadError::UnknownTool.to_string(), true);
    }
    let tools = ReadTools::new(&state.projects, &state.work, &state.goals, &state.views);
    let invocation = Invocation::ReadOnly {
        owner: caller.user_id,
        projects: &state.config.mcp_projects,
    };
    let result = tools
        .dispatch(invocation, &input.name, &input.arguments.to_string())
        .await;
    match result {
        Ok(result) => serde_json::to_string(&result)
            .map(|text| tool_result(text, false))
            .unwrap_or_else(|_| tool_result(ReadError::Unavailable.to_string(), true)),
        Err(error) => tool_result(error.to_string(), true),
    }
}
