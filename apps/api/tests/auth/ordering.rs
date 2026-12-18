use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{CACHE_CONTROL, ETAG};
use milestones_database::DbPool;
use milestones_middleware::VIEW_REVISION_HEADER;
use serde_json::{Value, json};

use crate::changes::cursor;
use crate::resources::{Client, FIRST, failure, sessions};
use crate::tasks::{FOURTH, SECOND, THIRD, create_item, project};
use crate::{data, request, send, unauthorized};

const AGGREGATES: &str = "/api/v1/projects/{projectId}/views/{viewId}/aggregates";
const BOARD: &str = "/api/v1/projects/{projectId}/views/{viewId}/board-tasks";
const LIST: &str = "/api/v1/projects/{projectId}/views/{viewId}/tasks";
const MOVE: &str = "/api/v1/projects/{projectId}/views/{viewId}/tasks/{taskId}/move";
const PATH: &str = "/api/v1/projects/018d0000-0000-7000-8000-000000000001/views/018d0000-0000-7000-8000-000000000002/tasks";
const ID: &str = "018d0000-0000-7000-8000-000000000003";

pub async fn anonymous(router: &Router, openapi: &Value) {
    let aggregates = PATH.replace("/tasks", "/aggregates");
    let board = PATH.replace("/tasks", "/board-tasks");
    let target = format!("{PATH}/{ID}/move");
    let dates = format!("{PATH}/{ID}/dates");
    let dates_template = "/api/v1/projects/{projectId}/views/{viewId}/tasks/{taskId}/dates";
    let column = format!("{PATH}/{ID}/move-column");
    let column_template = "/api/v1/projects/{projectId}/views/{viewId}/tasks/{taskId}/move-column";
    for (path, template, method) in [
        (PATH, LIST, "get"),
        (board.as_str(), BOARD, "get"),
        (aggregates.as_str(), AGGREGATES, "get"),
        (target.as_str(), MOVE, "post"),
        (dates.as_str(), dates_template, "put"),
        (column.as_str(), column_template, "post"),
    ] {
        assert_eq!(
            openapi["paths"][template][method]["security"],
            json!([{"bearerAuth":[]}])
        );
        let req = request(&method.to_uppercase(), path)
            .body(Body::empty())
            .expect("request");
        let reply = send(router, req).await;
        unauthorized(&reply);
        assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
    }
    let aggregate = &openapi["paths"][AGGREGATES]["get"];
    assert!(aggregate["responses"]["200"]["headers"]["X-View-Revision"].is_object());
    let parameters = aggregate["parameters"]
        .as_array()
        .expect("aggregate parameters");
    for (name, required) in [("field", true), ("groupBy", false), ("filter", false)] {
        assert!(parameters.iter().any(|param| param["name"] == name
            && param["in"] == "query"
            && param["required"] == required));
    }
    let get = &openapi["paths"][LIST]["get"];
    assert!(get["responses"]["200"]["headers"]["X-View-Revision"].is_object());
    assert!(
        get["parameters"]
            .as_array()
            .expect("parameters")
            .iter()
            .any(|param| param["name"] == "filter" && param["in"] == "query")
    );
    let board = &openapi["paths"][BOARD]["get"];
    assert!(board["responses"]["200"]["headers"]["X-View-Revision"].is_object());
    assert_eq!(
        openapi["components"]["schemas"]["BoardTaskDto"]["required"],
        json!(["task", "columnId"])
    );
    let dates = &openapi["paths"][dates_template]["put"];
    assert!(dates["responses"]["200"]["headers"]["X-View-Revision"].is_object());
    assert_eq!(
        openapi["components"]["schemas"]["RoadmapDatesDto"]["required"],
        json!(["taskRevision", "start", "end"])
    );
    let post = &openapi["paths"][MOVE]["post"];
    assert_eq!(post["parameters"][3]["name"], "If-Match");
    assert!(post["responses"]["200"]["headers"]["ETag"].is_object());
    for code in ["400", "404", "412", "422", "428"] {
        assert!(post["responses"][code].is_object());
    }
    let schema = &openapi["components"]["schemas"]["MoveTaskRequest"];
    assert_eq!(
        schema["required"],
        json!(["taskRevision", "previousId", "nextId"])
    );
    assert_eq!(schema["additionalProperties"], false);
}

pub async fn invalid(router: &Router, token: &str) {
    let client = Client { router, token };
    let aggregates = PATH.replace("/tasks", "/aggregates");
    for query in [
        "",
        "field=unknown",
        "field=number.bad",
        "field=number.018d0000-0000-4000-8000-000000000003",
        "field=estimate&field=estimate",
        "field=estimate&groupBy=label",
        "field=estimate&limit=1",
        "field=estimate&filter=priority%3Abad",
    ] {
        failure(
            &client.get(&format!("{aggregates}?{query}")).await,
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
        );
    }
    let path = format!("{PATH}/{ID}/move");
    failure(
        &client.get(&format!("{PATH}?limit=101")).await,
        StatusCode::BAD_REQUEST,
        "VALIDATION_ERROR",
    );
    for path in [PATH, crate::tasks::COLLECTION, crate::subtasks::COLLECTION] {
        invalid_filters(&client, path).await;
    }
    let missing = client.write("POST", &path, None, json!({})).await;
    failure(
        &missing,
        StatusCode::PRECONDITION_REQUIRED,
        "PRECONDITION_REQUIRED",
    );
    for body in [
        json!({"taskRevision":"1","nextId":null}),
        json!({"taskRevision":"1","previousId":null}),
        json!({"taskRevision":"01","previousId":null,"nextId":null}),
        json!({"taskRevision":"9223372036854775808","previousId":null,"nextId":null}),
        json!({"taskRevision":"1","previousId":null,"nextId":ID}),
        json!({"taskRevision":"1","previousId":"bad","nextId":null}),
        json!({"taskRevision":"1","previousId":null,"nextId":null,"status":null}),
        json!({"taskRevision":"1","previousId":null,"nextId":null,"rank":1}),
    ] {
        let reply = client.write("POST", &path, Some(FIRST), body).await;
        failure(&reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    }
}

async fn invalid_filters(client: &Client<'_>, path: &str) {
    let invalid = client
        .get(&format!("{path}?filter=status%3A%22%C3%A9%F0%9F%98%80%22"))
        .await;
    failure(&invalid, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    assert_eq!(invalid.body["field"], "filter");
    assert_eq!(invalid.body["error"], "Choose Todo, In Progress or Done.");
    assert_eq!(invalid.body["details"], json!({"start":7,"end":11}));
    for query in [
        "filter=priority%3Aunknown",
        "filter=estimate%3A%3ENaN",
        "filter=iteration%3Acurrent",
        "filter=label%3A%00",
        "filter=goal%3A%22Unclosed",
        "filter=has%3Alabels",
        "filter=due%3A2027-02-29",
        "filter=is%3Aopen&filter=is%3Adone",
        "filter=status%3Adone&ownerId=other",
    ] {
        let reply = client.get(&format!("{path}?{query}")).await;
        failure(&reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    }
}

async fn reorder(owner: &Client<'_>, other: &Client<'_>, table: &str, first: &str, second: &str) {
    let before = cursor(owner).await;
    let path = format!("{table}/{second}/move");
    let change = json!({"taskRevision":"1","previousId":null,"nextId":first});
    failure(
        &other.get(table).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    failure(
        &other
            .write("POST", &path, Some(FIRST), change.clone())
            .await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    let reply = owner
        .write("POST", &path, Some(FIRST), change.clone())
        .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.headers[ETAG], SECOND);
    assert_eq!(data(&reply.body, "revision"), "2");
    let moved = cursor(owner).await;
    assert_ne!(moved, before);
    let page = owner.get(&format!("{table}?limit=1")).await;
    assert_eq!(page.headers[VIEW_REVISION_HEADER], "2");
    assert_eq!(page.body["items"][0]["id"], second);
    assert_eq!(page.body["items"][0]["revision"], "1");
    assert_eq!(page.body["items"][0]["order"], 20);
    assert_eq!(page.body["total"], 2);
    let stale = owner
        .write("POST", &path, Some(FIRST), change.clone())
        .await;
    failure(&stale, StatusCode::PRECONDITION_FAILED, "STALE_REVISION");
    let same = owner.write("POST", &path, Some(SECOND), change).await;
    assert_eq!(same.body, reply.body);
    assert_eq!(cursor(owner).await, moved);
    let bad = json!({"taskRevision":"1","previousId":null,"nextId":null});
    failure(
        &owner.write("POST", &path, Some(SECOND), bad).await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
}

async fn change_lane(owner: &Client<'_>, board: &str, first: &str, second: &str) {
    let page = owner.get(board).await;
    assert_eq!(page.headers[VIEW_REVISION_HEADER], "1");
    assert_eq!(page.body["items"][0]["id"], first);
    let path = format!("{board}/{second}/move");
    let change = json!({"taskRevision":"1","previousId":null,"nextId":null,"status":"done"});
    let reply = owner
        .write("POST", &path, Some(FIRST), change.clone())
        .await;
    assert_eq!(reply.headers[ETAG], SECOND);
    let stale = owner.write("POST", &path, Some(SECOND), change).await;
    failure(&stale, StatusCode::PRECONDITION_FAILED, "STALE_REVISION");
    let page = owner.get(board).await;
    assert_eq!(page.headers[VIEW_REVISION_HEADER], "2");
    assert_eq!(page.body["items"][0]["id"], second);
    assert_eq!(page.body["items"][0]["revision"], "2");
    assert_eq!(page.body["items"][0]["status"], "done");
}

async fn filtered(owner: &Client<'_>, other: &Client<'_>, table: &str, first: &str, second: &str) {
    for (query, expected) in [
        ("priority%3Ahigh%20is%3Aopen", first),
        ("estimate%3A%3E3", first),
        ("no%3Aestimate", second),
        ("-due%3A%3C2028-03-01", second),
        ("status%3Atodo%2Cdone%20no%3Adue", second),
    ] {
        let page = owner
            .get(&format!("{table}?limit=1&offset=0&filter={query}"))
            .await;
        assert_eq!(page.status, StatusCode::OK);
        assert_eq!(page.headers[VIEW_REVISION_HEADER], "2");
        assert_eq!(page.body["total"], 1);
        assert_eq!(page.body["items"][0]["id"], expected);
    }
    let path = format!("{table}?filter=priority%3Ahigh%2Clow&limit=1&offset=1");
    let page = owner.get(&path).await;
    assert_eq!(page.body["total"], 2);
    assert_eq!(page.body["items"][0]["id"], first);
    failure(
        &other.get(&path).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
}

async fn saved_filter(owner: &Client<'_>, table: &str, first: &str, second: &str) {
    let view = table.strip_suffix("/tasks").expect("view path");
    let saved = owner
        .write("PATCH", view, Some(SECOND), json!({"filter":"is:open"}))
        .await;
    assert_eq!(saved.headers[ETAG], THIRD);
    assert_eq!(data(&saved.body, "filter"), "is:open");
    let stale = owner
        .write("PATCH", view, Some(SECOND), json!({"filter":""}))
        .await;
    failure(&stale, StatusCode::PRECONDITION_FAILED, "STALE_REVISION");
    let invalid = owner
        .write(
            "PATCH",
            view,
            Some(THIRD),
            json!({"filter":"is:bad","title":"Bad"}),
        )
        .await;
    failure(&invalid, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    assert_eq!(invalid.body["field"], "filter");
    assert_eq!(owner.get(view).await.body, saved.body);
    for (query, total, expected) in [
        ("", 1, first),
        ("?filter=", 2, second),
        ("?filter=is%3Adone", 1, second),
        ("?limit=1", 1, first),
    ] {
        let page = owner.get(&format!("{table}{query}")).await;
        assert_eq!(page.headers[VIEW_REVISION_HEADER], "3");
        assert_eq!(page.body["total"], total);
        assert_eq!(page.body["items"][0]["id"], expected);
    }
    let cleared = owner
        .write("PATCH", view, Some(THIRD), json!({"filter":""}))
        .await;
    assert_eq!(cleared.headers[ETAG], FOURTH);
    assert_eq!(data(&cleared.body, "filter"), "");
    assert_eq!(owner.get(table).await.body["total"], 2);
}

async fn saved_sort(owner: &Client<'_>, table: &str, first: &str, second: &str) {
    let view = table.strip_suffix("/tasks").expect("view path");
    let input = json!({"sort":[{"field":"title","direction":"asc"}]});
    let saved = owner
        .write("PATCH", view, Some(FOURTH), input.clone())
        .await;
    let fifth = "\"5\"";
    assert_eq!(saved.headers[ETAG], fifth);
    assert_eq!(saved.body["data"]["sort"], input["sort"]);
    assert_eq!(
        owner.write("PATCH", view, Some(fifth), input).await.body,
        saved.body
    );
    let stale = owner
        .write("PATCH", view, Some(FOURTH), json!({"sort":[]}))
        .await;
    failure(&stale, StatusCode::PRECONDITION_FAILED, "STALE_REVISION");
    for sort in [
        json!([{"field":"due","direction":"asc"},{"field":"due","direction":"desc"}]),
        json!([{"field":"due","direction":"desc"},{"field":"title","direction":"asc"},{"field":"status","direction":"asc"}]),
    ] {
        let invalid = owner
            .write(
                "PATCH",
                view,
                Some(fifth),
                json!({"sort":sort,"title":"Bad"}),
            )
            .await;
        failure(&invalid, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
        assert_eq!(invalid.body["field"], "sort");
    }
    let page = owner.get(&format!("{table}?limit=1")).await;
    assert_eq!(page.headers[VIEW_REVISION_HEADER], "5");
    assert_eq!(page.body["items"][0]["id"], first);
    let moved = owner
        .write(
            "POST",
            &format!("{table}/{first}/move"),
            Some(fifth),
            json!({"taskRevision":"1","previousId":null,"nextId":second}),
        )
        .await;
    failure(&moved, StatusCode::UNPROCESSABLE_ENTITY, "VIEW_SORTED");
    assert_eq!(owner.get(view).await.body, saved.body);
    let cleared = owner
        .write("PATCH", view, Some(fifth), json!({"sort":[]}))
        .await;
    assert_eq!(cleared.body["data"]["sort"], json!([]));
    assert_eq!(owner.get(table).await.body["items"][0]["id"], second);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn authenticated_moves_use_view_and_task_preconditions(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&root, "token"),
    };
    let parent = project(&owner).await;
    let tasks = format!("{parent}/tasks");
    let (_, a) = create_item(
        &owner,
        &tasks,
        FIRST,
        json!({"title":"A","order":10,"priority":"high","end":"2028-02-29","estimate":3.5}),
    )
    .await;
    let (_, b) = create_item(
        &owner,
        &tasks,
        SECOND,
        json!({"title":"B","order":20,"priority":"low"}),
    )
    .await;
    let (first, second) = (data(&a, "id"), data(&b, "id"));
    let views = owner.get(&format!("{parent}/views")).await;
    let list = |index: usize| {
        format!(
            "{parent}/views/{}/tasks",
            views.body["items"][index]["id"].as_str().expect("view ID")
        )
    };
    reorder(&owner, &other, &list(0), first, second).await;
    change_lane(&owner, &list(1), first, second).await;
    filtered(&owner, &other, &list(0), first, second).await;
    saved_filter(&owner, &list(0), first, second).await;
    saved_sort(&owner, &list(0), first, second).await;
    let global = owner.get(&tasks).await;
    assert_eq!(global.body["items"][0]["id"], first);
    assert_eq!(global.body["items"][1]["status"], "done");
    assert_eq!(owner.get(&parent).await.headers[ETAG], "\"4\"");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn saved_number_filter_and_override_use_a_project_field_id(pool: DbPool) {
    saved_custom_filter(pool, "number", json!(3.5), ">=3.5", "%3C0").await;
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn saved_date_filter_and_override_use_a_project_field_id(pool: DbPool) {
    saved_custom_filter(
        pool,
        "date",
        json!("2028-02-29"),
        ">=2028-02-29",
        "%3C2028-02-29",
    )
    .await;
}

async fn saved_custom_filter(
    pool: DbPool,
    kind: &str,
    field_value: Value,
    comparison: &str,
    override_comparison: &str,
) {
    let (router, user, _) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let project = project(&owner).await;
    let (_, field) = create_item(
        &owner,
        &format!("{project}/fields"),
        FIRST,
        json!({"title":"Custom field","type":kind}),
    )
    .await;
    let field = data(&field, "id");
    let (task, created) = create_item(
        &owner,
        &format!("{project}/tasks"),
        SECOND,
        json!({"title":"Draft"}),
    )
    .await;
    let value = owner
        .write_value(
            "PUT",
            &format!("{task}/fields/{field}"),
            FIRST,
            "1",
            json!({"type":kind,"value":field_value}),
        )
        .await;
    assert_eq!(value.status, StatusCode::OK);

    let page = owner.get(&format!("{project}/views")).await;
    let id = page.body["items"][0]["id"].as_str().expect("view ID");
    let view = format!("{project}/views/{id}");
    let filter = format!("{kind}.{field}:{comparison}");
    let saved = owner
        .write("PATCH", &view, Some(FIRST), json!({"filter":filter}))
        .await;
    assert_eq!(saved.status, StatusCode::OK);
    assert_eq!(saved.headers[ETAG], SECOND);
    let path = format!("{view}/tasks");
    let result = owner.get(&path).await;
    assert_eq!(result.status, StatusCode::OK);
    assert_eq!(result.body["total"], 1);
    assert_eq!(result.body["items"][0]["id"], data(&created, "id"));
    let stats = owner
        .get(&format!("{view}/aggregates?field=number.{field}"))
        .await;
    if kind == "number" {
        assert_eq!(stats.status, StatusCode::OK);
        assert_eq!(stats.body["data"]["overall"]["sum"], field_value);
    } else {
        failure(&stats, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    }
    let other = owner
        .get(&format!(
            "{path}?filter={kind}.{field}%3A{override_comparison}"
        ))
        .await;
    assert_eq!(other.status, StatusCode::OK);
    assert_eq!(other.body, json!({"items":[], "total":0}));
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn view_aggregates_cover_all_filtered_tasks(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&root, "token"),
    };
    let parent = project(&owner).await;
    let tasks = format!("{parent}/tasks");
    for (revision, body) in [
        (FIRST, json!({"title":"First","estimate":0})),
        (SECOND, json!({"title":"Second","estimate":5})),
        (THIRD, json!({"title":"Third","priority":"high"})),
    ] {
        create_item(&owner, &tasks, revision, body).await;
    }
    let views = owner.get(&format!("{parent}/views")).await;
    let id = views.body["items"][0]["id"].as_str().expect("view ID");
    let view = format!("{parent}/views/{id}");
    let saved = owner
        .write(
            "PATCH",
            &view,
            Some(FIRST),
            json!({"filter":"has:estimate"}),
        )
        .await;
    assert_eq!(saved.headers[ETAG], SECOND);
    let before = cursor(&owner).await;
    let page = owner.get(&format!("{view}/tasks?limit=1")).await;
    assert_eq!(page.body["items"].as_array().expect("page").len(), 1);
    assert_eq!(page.body["total"], 2);
    let url = format!("{view}/aggregates?field=estimate");
    failure(
        &other.get(&url).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    let result = owner.get(&format!("{url}&groupBy=status")).await;
    assert_eq!(result.status, StatusCode::OK);
    assert_eq!(result.headers[VIEW_REVISION_HEADER], "2");
    assert_eq!(result.headers[CACHE_CONTROL], "private, no-store");
    let stats = json!({"taskCount":2,"valueCount":2,"sum":5.0,"average":2.5,"min":0.0,"max":5.0});
    assert_eq!(
        result.body,
        json!({"data":{"overall":stats,"groups":[{"kind":"status","status":"todo","stats":stats}]}})
    );
    let all = owner.get(&format!("{url}&filter=&groupBy=priority")).await;
    assert_eq!(all.body["data"]["overall"]["taskCount"], 3);
    assert_eq!(all.body["data"]["overall"]["average"], 2.5);
    assert_eq!(
        all.body["data"]["groups"][1],
        json!({"kind":"priority","priority":"high","stats":{"taskCount":1,"valueCount":0,"sum":0.0,"average":null,"min":null,"max":null}})
    );
    assert_eq!(cursor(&owner).await, before);
}
