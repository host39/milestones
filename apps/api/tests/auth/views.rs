#[path = "views/limits.rs"]
mod limits;

use axum::Router;
use axum::http::StatusCode;
use axum::http::header::{CACHE_CONTROL, ETAG, LOCATION};
use milestones_client::Engine;
use milestones_database::DbPool;
use milestones_middleware::VIEW_REVISION_HEADER;
use serde_json::{Value, json};

use crate::backups::preview_after;
use crate::encrypted::{Line, line, start};
use crate::resources::{Client, FIRST, failure, guarded, sessions};
use crate::tasks::{
    FOURTH, SECOND, THIRD, conditional_writes, create_item, invalid_requests, project,
};
use crate::{data, projects, read, unauthorized};

pub const COLLECTION: &str = "/api/v1/projects/018d0000-0000-7000-8000-000000000001/views";
const ITEM: &str = "/api/v1/projects/018d0000-0000-7000-8000-000000000001/views/018d0000-0000-7000-8000-000000000002";
const LIST: &str = "/api/v1/projects/{projectId}/views";
const TEMPLATE: &str = "/api/v1/projects/{projectId}/views/{viewId}";

pub async fn anonymous(router: &Router, openapi: &Value) {
    guarded(router, openapi, COLLECTION, ITEM, TEMPLATE).await;
    conditional_writes(openapi, LIST, TEMPLATE, &["projectId", "viewId"]);
    let duplicate = &openapi["paths"][format!("{TEMPLATE}/duplicate")]["post"];
    assert_eq!(duplicate["security"], json!([{"bearerAuth":[]}]));
    assert!(duplicate["responses"]["201"]["headers"]["Location"].is_object());
    let move_tab = &openapi["paths"][format!("{TEMPLATE}/move/{{direction}}")]["post"];
    assert_eq!(move_tab["security"], json!([{"bearerAuth":[]}]));
    unauthorized(&read(router, &format!("{ITEM}/roadmap-tasks"), None).await);
    unauthorized(&read(router, &format!("{ITEM}/field-values"), None).await);
    let values = &openapi["paths"][format!("{TEMPLATE}/field-values")]["get"];
    assert_eq!(values["security"], json!([{"bearerAuth":[]}]));
    for name in ["X-View-Revision", "X-Milestones-Owner"] {
        assert!(values["responses"]["200"]["headers"][name].is_object());
    }
    let roadmap = &openapi["paths"][format!("{TEMPLATE}/roadmap-tasks")]["get"];
    assert_eq!(roadmap["security"], json!([{"bearerAuth":[]}]));
    assert!(roadmap["responses"]["200"]["headers"]["X-View-Revision"].is_object());
    let schemas = &openapi["components"]["schemas"];
    assert_eq!(
        schemas["ViewLayoutDto"]["enum"],
        json!(["table", "board", "roadmap"])
    );
    assert_eq!(
        schemas["BoardSwimlaneDto"]["enum"],
        json!(["none", "priority", "assignee"])
    );
    assert!(
        schemas["ViewDto"]["required"]
            .as_array()
            .expect("required view fields")
            .contains(&json!("boardSwimlane"))
    );
    for name in ["ViewDto", "CreateViewRequest", "PatchViewRequest"] {
        let sort = &schemas[name]["properties"]["sort"];
        assert_eq!(sort["type"], "array");
        assert_eq!(sort["maxItems"], 2);
        let filter = &schemas[name]["properties"]["filter"];
        assert_eq!(filter["type"], "string");
        assert_eq!(filter["maxLength"], 2048);
    }
    for name in ["ViewDto", "PatchViewRequest"] {
        assert_eq!(
            schemas[name]["properties"]["visibleFieldIds"]["maxItems"],
            100
        );
    }
    assert_eq!(schemas["PatchViewRequest"]["minProperties"], 1);
    assert_eq!(schemas["PatchViewRequest"]["additionalProperties"], false);
    assert_eq!(
        schemas["ViewDto"]["properties"]["revision"]["type"],
        "string"
    );
}

pub async fn invalid(router: &Router, token: &str) {
    let client = Client { router, token };
    invalid_requests(&client, COLLECTION, ITEM).await;
    for (path, field) in [
        ("/api/v1/projects/invalid/views", "projectId"),
        (
            "/api/v1/projects/018d0000-0000-7000-8000-000000000001/views/invalid",
            "viewId",
        ),
    ] {
        let reply = client.get(path).await;
        failure(&reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
        assert_eq!(reply.body["field"], field);
    }
    for (method, path) in [("POST", COLLECTION), ("PATCH", ITEM)] {
        for body in [
            json!({"title":"Plan","layout":"calendar"}),
            json!({"title":"Plan","layout":null}),
            json!({"title":"Plan","layout":"table","order":null}),
            json!({"title":"Plan","layout":"table","filter":null}),
            json!({"title":"Plan","layout":"table","sort":null}),
            json!({"title":"Plan","layout":"table","filters":[]}),
            json!({"title":"Plan","layout":"board","ownerId":"other"}),
        ] {
            let reply = client.write(method, path, Some(FIRST), body).await;
            failure(&reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
        }
    }
    for query in ["", "?taskIds=bad", "?taskIds=", "?fieldIds=bad"] {
        let reply = client.get(&format!("{ITEM}/field-values{query}")).await;
        failure(&reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    }
    let invalid = client
        .write(
            "POST",
            projects::COLLECTION,
            None,
            json!({"title":"Test","initialLayout":"calendar"}),
        )
        .await;
    failure(&invalid, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
}

async fn invisible(client: &Client<'_>, path: &str) {
    for reply in [
        client.get(path).await,
        client
            .write("PATCH", path, Some(FIRST), json!({"title":"Moved"}))
            .await,
        client.write("DELETE", path, Some(FIRST), Value::Null).await,
    ] {
        failure(&reply, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn project_views_are_scoped_conditional_and_persistent(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&root, "token"),
    };
    let created = owner
        .write(
            "POST",
            projects::COLLECTION,
            None,
            json!({"title":"Garden", "initialLayout":"roadmap"}),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED);
    let parent = created.headers[LOCATION].to_str().expect("project path");
    let list = format!("{parent}/views");
    let page = owner.get(&format!("{list}?limit=1")).await;
    assert_eq!(page.body["total"], 3);
    assert_eq!(page.body["items"][0]["layout"], "roadmap");
    assert_eq!(page.body["items"][0]["filter"], "");
    assert_eq!(page.body["items"][0]["sort"], json!([]));
    let invalid = json!({"title":"Work", "layout":"board", "filter":"status:bad"});
    let response = owner.write("POST", &list, Some(FIRST), invalid).await;
    failure(&response, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    assert_eq!(response.body["field"], "filter");
    assert_eq!(response.body["details"], json!({"start":7,"end":10}));
    let sort = json!([{"field":"priority","direction":"desc"},{"field":"due","direction":"asc"}]);
    let input = json!({"title":" Work ", "layout":"board", "filter":" due:<@today ", "sort":sort});
    let (path, body) = create_item(&owner, &list, FIRST, input.clone()).await;
    assert_eq!(data(&body, "title"), "Work");
    assert_eq!(data(&body, "boardSwimlane"), "none");
    assert_eq!(data(&body, "filter"), "due:<@today");
    assert_eq!(body["data"]["sort"], sort);
    assert_eq!(data(&body, "projectId"), data(&created.body, "id"));
    assert_eq!(body["data"]["order"], 3);
    failure(
        &owner.write("POST", &list, Some(FIRST), input.clone()).await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
    failure(
        &other.get(&list).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    failure(
        &other.write("POST", &list, Some(FIRST), input).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    invisible(&other, &path).await;
    invisible(
        &owner,
        &format!("{}/views/{}", project(&owner).await, data(&body, "id")),
    )
    .await;
    let changes = json!({"title":"Inventory","layout":"table","order":12});
    let updated = owner
        .write("PATCH", &path, Some(FIRST), changes.clone())
        .await;
    assert_eq!(updated.status, StatusCode::OK);
    assert_eq!(updated.headers[ETAG], SECOND);
    assert_eq!(data(&updated.body, "revision"), "2");
    assert_eq!(data(&updated.body, "filter"), "due:<@today");
    assert_eq!(updated.body["data"]["sort"], sort);
    assert_eq!(owner.get(&path).await.body, updated.body);
    failure(
        &owner
            .write("PATCH", &path, Some(FIRST), changes.clone())
            .await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
    let same = owner.write("PATCH", &path, Some(SECOND), changes).await;
    assert_eq!(same.headers[ETAG], SECOND);
    assert_eq!(same.body, updated.body);
    assert_eq!(owner.get(parent).await.headers[ETAG], THIRD);
    failure(
        &owner.write("DELETE", &path, Some(FIRST), Value::Null).await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
    assert_eq!(
        owner
            .write("DELETE", &path, Some(SECOND), Value::Null)
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    invisible(&owner, &path).await;
    let archive = owner
        .write("PATCH", parent, Some("\"4\""), json!({"archived":true}))
        .await;
    assert_eq!(archive.status, StatusCode::OK);
    let archived = owner.get(&list).await;
    assert_eq!(archived.body["total"], 3);
    let first = format!(
        "{list}/{}",
        archived.body["items"][0]["id"].as_str().expect("view id")
    );
    failure(
        &owner
            .write("PATCH", &first, Some(FIRST), json!({"filter":"is:open"}))
            .await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "PROJECT_ARCHIVED",
    );
    failure(
        &owner
            .write("DELETE", &first, Some(FIRST), Value::Null)
            .await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "PROJECT_ARCHIVED",
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn duplicate_view_preserves_settings_and_requires_a_current_owned_source(pool: DbPool) {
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
    let list = format!("{parent}/views");
    let views = owner.get(&list).await;
    let board_id = views.body["items"][1]["id"].as_str().expect("board view");
    let board = format!("{list}/{board_id}");
    let (_, field) = create_item(
        &owner,
        &format!("{parent}/fields"),
        FIRST,
        json!({"title":"Notes","type":"text"}),
    )
    .await;
    let (_, task) = create_item(
        &owner,
        &format!("{parent}/tasks"),
        SECOND,
        json!({"title":"Card"}),
    )
    .await;
    let (_, front) = create_item(
        &owner,
        &format!("{parent}/tasks"),
        THIRD,
        json!({"title":"Front"}),
    )
    .await;
    let card = data(&task, "id");
    let front = data(&front, "id");
    assert_view_order(&owner, &board, [card, front]).await;
    let moved = owner
        .write(
            "POST",
            &format!("{board}/tasks/{front}/move"),
            Some(FIRST),
            json!({"taskRevision":"1","previousId":null,"nextId":card,"status":"todo"}),
        )
        .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    assert_eq!(moved.headers[ETAG], SECOND);
    assert_view_order(&owner, &board, [front, card]).await;
    let (device, _) = start(&line(&router, &user, false), &user).await;
    assert_eq!(
        preview_after(&device, "reordering a board card")
            .await
            .tasks,
        2
    );

    let lane = json!({"kind":"status","status":"todo"});
    let limits = owner
        .write(
            "PUT",
            &format!("{board}/wip-limits"),
            Some(SECOND),
            json!({"limits":[{"lane":lane,"maxItems":3}]}),
        )
        .await;
    assert_eq!(limits.status, StatusCode::NO_CONTENT, "{}", limits.body);
    assert_eq!(limits.headers[ETAG], THIRD);
    preview_after(&device, "setting a board limit").await;
    let sort = json!([{"field":"priority","direction":"desc"}]);
    let field_id = data(&field, "id");
    let saved = owner
        .write(
            "PATCH",
            &board,
            Some(THIRD),
            json!({"boardSwimlane":"priority","visibleFieldIds":[field_id],"filter":"is:open","sort":sort}),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    assert_eq!(saved.headers[ETAG], FOURTH);

    let command = format!("{board}/duplicate");
    failure(
        &other
            .write("POST", &command, Some(FOURTH), Value::Null)
            .await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    let wrong_project = format!("{}/views/{board_id}/duplicate", project(&owner).await);
    failure(
        &owner
            .write("POST", &wrong_project, Some(FOURTH), Value::Null)
            .await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    failure(
        &owner
            .write("POST", &command, Some(FIRST), Value::Null)
            .await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
    assert_eq!(owner.get(&list).await.body["total"], 3);
    let parent_revision = owner.get(&parent).await.headers[ETAG]
        .to_str()
        .expect("project tag")
        .trim_matches('"')
        .parse::<u64>()
        .expect("project revision");
    let result = owner
        .write("POST", &command, Some(FOURTH), Value::Null)
        .await;
    assert_eq!(result.status, StatusCode::CREATED);
    preview_after(&device, "duplicating a configured board").await;
    let copy_id = data(&result.body, "id");
    assert_ne!(copy_id, board_id);
    let location = format!("{list}/{copy_id}");
    assert_eq!(result.headers[LOCATION], location);
    assert_eq!(result.headers[ETAG], FIRST);
    assert_eq!(owner.get(&location).await.body, result.body);
    assert_eq!(owner.get(&board).await.body, saved.body);
    assert_eq!(
        owner.get(&parent).await.headers[ETAG],
        format!("\"{}\"", parent_revision + 1)
    );
    let view = &result.body["data"];
    assert_eq!(view["title"], "Board Copy");
    assert_eq!(view["order"], 3);
    for key in [
        "layout",
        "filter",
        "sort",
        "visibleFieldIds",
        "boardSwimlane",
    ] {
        assert_eq!(view[key], saved.body["data"][key]);
    }
    for (view, tag) in [(&board, FOURTH), (&location, FIRST)] {
        let limits = owner.get(&format!("{view}/wip-limits")).await;
        assert_eq!(limits.status, StatusCode::OK, "{}", limits.body);
        assert_eq!(
            limits.body,
            json!({"items":[{"lane":lane,"maxItems":3,"count":2,"warning":false}],"total":1})
        );
        let manual = owner
            .write(
                "PATCH",
                view,
                Some(tag),
                json!({"sort":[],"boardSwimlane":"none"}),
            )
            .await;
        assert_eq!(manual.status, StatusCode::OK, "{}", manual.body);
        assert_view_order(&owner, view, [front, card]).await;
    }
}

async fn assert_view_order(owner: &Client<'_>, view: &str, expected: [&str; 2]) {
    let tasks = owner.get(&format!("{view}/tasks")).await;
    assert_eq!(tasks.status, StatusCode::OK, "{}", tasks.body);
    let ids: Vec<_> = tasks.body["items"]
        .as_array()
        .expect("ordered tasks")
        .iter()
        .map(|task| task["id"].as_str().expect("task ID"))
        .collect();
    assert_eq!(ids, expected);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn move_view_tab_sorts_tied_ranks_and_rejects_replays(pool: DbPool) {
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
    let list = format!("{parent}/views");
    let initial = owner.get(&list).await.body;
    let board = initial["items"][1]["id"].as_str().expect("Board ID");
    let tied = owner
        .write(
            "PATCH",
            &format!("{list}/{board}"),
            Some(FIRST),
            json!({"order":0, "boardSwimlane":"priority"}),
        )
        .await;
    assert_eq!(tied.status, StatusCode::OK);
    assert_eq!(owner.get(&parent).await.headers[ETAG], SECOND);
    let views = owner.get(&list).await.body;
    let first = views["items"][0]["id"].as_str().expect("first ID");
    let second = views["items"][1]["id"].as_str().expect("second ID");
    let third = views["items"][2]["id"].as_str().expect("third ID");
    assert_eq!(views["items"][1]["order"], 0);

    let move_earlier = format!("{list}/{second}/move/earlier");
    failure(
        &other
            .write("POST", &move_earlier, Some(SECOND), Value::Null)
            .await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    assert_eq!(
        owner
            .write("POST", &move_earlier, Some(SECOND), Value::Null)
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    failure(
        &owner
            .write("POST", &move_earlier, Some(SECOND), Value::Null)
            .await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
    assert_eq!(
        owner
            .write("POST", &move_earlier, Some(THIRD), Value::Null)
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(owner.get(&parent).await.headers[ETAG], THIRD);
    let moved = owner.get(&list).await.body;
    for (index, id) in [second, first, third].into_iter().enumerate() {
        assert_eq!(moved["items"][index]["id"], id);
        assert_eq!(moved["items"][index]["order"], index);
    }
    assert_eq!(
        owner.get(&format!("{list}/{board}")).await.body["data"]["boardSwimlane"],
        "priority"
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn board_swimlane_is_conditional_view_only_and_resets_on_layout_change(pool: DbPool) {
    let (router, user, _) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let parent = project(&owner).await;
    let views = format!("{parent}/views");
    let page = owner.get(&views).await;
    let board = format!(
        "{views}/{}",
        page.body["items"][1]["id"].as_str().expect("Board ID")
    );
    let change = json!({"boardSwimlane":"priority"});
    assert_eq!(page.body["items"][1]["boardSwimlane"], "none");
    let updated = owner
        .write("PATCH", &board, Some(FIRST), change.clone())
        .await;
    assert_eq!(updated.status, StatusCode::OK);
    assert_eq!(updated.headers[ETAG], SECOND);
    assert_eq!(data(&updated.body, "boardSwimlane"), "priority");
    assert_eq!(owner.get(&board).await.body, updated.body);
    assert_eq!(owner.get(&parent).await.headers[ETAG], FIRST);
    failure(
        &owner
            .write("PATCH", &board, Some(FIRST), change.clone())
            .await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
    let no_op = owner.write("PATCH", &board, Some(SECOND), change).await;
    assert_eq!(no_op.headers[ETAG], SECOND);
    assert_eq!(no_op.body, updated.body);

    let wrong_layout = json!({"layout":"table", "boardSwimlane":"priority"});
    let rejected = owner
        .write("PATCH", &board, Some(SECOND), wrong_layout)
        .await;
    failure(&rejected, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    assert_eq!(rejected.body["field"], "boardSwimlane");
    let left_board = owner
        .write("PATCH", &board, Some(SECOND), json!({"layout":"table"}))
        .await;
    assert_eq!(left_board.status, StatusCode::OK);
    assert_eq!(left_board.headers[ETAG], THIRD);
    assert_eq!(data(&left_board.body, "boardSwimlane"), "none");
    assert_eq!(owner.get(&board).await.body, left_board.body);
    assert_eq!(owner.get(&parent).await.headers[ETAG], FIRST);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn table_settings_are_saved_independently_and_cleared_on_layout_change(pool: DbPool) {
    let (router, user, _) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let parent = project(&owner).await;
    let views = format!("{parent}/views");
    let page = owner.get(&views).await;
    let table = format!(
        "{views}/{}",
        page.body["items"][0]["id"].as_str().expect("Table ID")
    );
    assert_eq!(page.body["items"][0]["tableGrouping"], "none");

    assert_eq!(page.body["items"][0]["tableColumnWidths"], json!({}));
    assert_eq!(page.body["items"][0]["tableColumns"], json!([]));
    let columns = json!(["status", "title", "due"]);
    let patch = json!({
        "tableGrouping": "status", "tableColumnWidths": {"title": 240, "priority": 120},
        "tableColumns": columns
    });
    let saved = owner
        .write("PATCH", &table, Some(FIRST), patch.clone())
        .await;
    assert_eq!(saved.status, StatusCode::OK);
    assert_eq!(saved.headers[ETAG], SECOND);
    assert_eq!(
        data(&owner.get(&table).await.body, "tableGrouping"),
        "status"
    );
    assert_eq!(
        owner.get(&table).await.body["data"]["tableColumnWidths"],
        json!({"title": 240, "priority": 120})
    );
    assert_eq!(
        owner.get(&table).await.body["data"]["tableColumns"],
        columns
    );
    assert_eq!(owner.get(&parent).await.headers[ETAG], FIRST);
    let duplicate = owner
        .write(
            "POST",
            &format!("{table}/duplicate"),
            Some(SECOND),
            Value::Null,
        )
        .await;
    assert_eq!(duplicate.status, StatusCode::CREATED);
    assert_eq!(
        duplicate.body["data"]["tableColumnWidths"],
        json!({"title": 240, "priority": 120})
    );
    assert_eq!(duplicate.body["data"]["tableColumns"], columns);
    failure(
        &owner.write("PATCH", &table, Some(FIRST), patch).await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
    for widths in [json!({"due": 87}), json!({"bad": 120}), Value::Null] {
        failure(
            &owner
                .write(
                    "PATCH",
                    &table,
                    Some(SECOND),
                    json!({"tableColumnWidths": widths}),
                )
                .await,
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
        );
    }
    for invalid in [
        json!(["status"]),
        json!(["title", "title"]),
        json!(["title", "bad"]),
        Value::Null,
    ] {
        failure(
            &owner
                .write(
                    "PATCH",
                    &table,
                    Some(SECOND),
                    json!({"tableColumns": invalid}),
                )
                .await,
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
        );
    }
    let board = owner
        .write("PATCH", &table, Some(SECOND), json!({"layout": "board"}))
        .await;
    assert_eq!(board.status, StatusCode::OK);
    assert_eq!(data(&board.body, "tableGrouping"), "none");
    assert_eq!(board.headers[ETAG], THIRD);
    assert_eq!(board.body["data"]["tableColumnWidths"], json!({}));
    assert_eq!(board.body["data"]["tableColumns"], json!([]));
    failure(
        &owner
            .write(
                "PATCH",
                &table,
                Some(THIRD),
                json!({"tableGrouping": "priority"}),
            )
            .await,
        StatusCode::BAD_REQUEST,
        "VALIDATION_ERROR",
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn saved_field_selection_is_conditional_scoped_and_protects_references(pool: DbPool) {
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
    let page = owner.get(&format!("{parent}/views")).await;
    let table = format!(
        "{parent}/views/{}",
        page.body["items"][0]["id"].as_str().unwrap()
    );
    assert_eq!(page.body["items"][0]["visibleFieldIds"], json!([]));
    let (field, created) = create_item(
        &owner,
        &format!("{parent}/fields"),
        FIRST,
        json!({"title":"Memo","type":"text"}),
    )
    .await;
    let id = data(&created, "id");
    let (_, task) = create_item(
        &owner,
        &format!("{parent}/tasks"),
        SECOND,
        json!({"title":"Card"}),
    )
    .await;
    let task_id = data(&task, "id");
    let path = format!("{table}/field-values?taskIds={task_id}");
    let select = json!({"visibleFieldIds":[id]});
    for ids in [
        json!([id, id]),
        json!(null),
        json!([task_id]),
        json!(["bad"]),
    ] {
        failure(
            &owner
                .write("PATCH", &table, Some(FIRST), json!({"visibleFieldIds":ids}))
                .await,
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
        );
    }
    let saved = owner
        .write("PATCH", &table, Some(FIRST), select.clone())
        .await;
    assert_eq!(saved.headers[ETAG], SECOND);
    assert_eq!(saved.body["data"]["visibleFieldIds"], json!([id]));
    assert_eq!(owner.get(&parent).await.headers[ETAG], FOURTH);
    failure(
        &owner.write("PATCH", &table, Some(FIRST), select).await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
    failure(
        &other.get(&path).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    failure(
        &owner.get(&format!("{path},{task_id}")).await,
        StatusCode::BAD_REQUEST,
        "VALIDATION_ERROR",
    );
    let page = owner.get(&path).await;
    assert_eq!(page.headers[VIEW_REVISION_HEADER], "2");
    assert_eq!(
        page.headers["X-Milestones-Owner"],
        user["data"]["user"]["id"].as_str().unwrap()
    );
    assert_eq!(page.body["data"]["fields"][0]["id"], id);
    assert_eq!(
        page.body["data"]["items"],
        json!([{"taskId":task_id,"taskRevision":"1","values":[null]}])
    );
    failure(
        &owner
            .write("DELETE", &field, Some(FIRST), json!({"taskCount":0}))
            .await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "FIELD_IN_USE",
    );
    let clear = owner
        .write("PATCH", &table, Some(SECOND), json!({"visibleFieldIds":[]}))
        .await;
    assert_eq!(clear.headers[ETAG], THIRD);
    failure(
        &owner.get(&path).await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "VISIBLE_FIELDS_REQUIRED",
    );
    assert_eq!(
        owner
            .write("DELETE", &field, Some(FIRST), json!({"taskCount":0}))
            .await
            .status,
        StatusCode::NO_CONTENT
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn board_columns_are_conditional_and_do_not_use_status_moves(pool: DbPool) {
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
    let page = owner.get(&format!("{parent}/views")).await;
    let id = page.body["items"][1]["id"].as_str().expect("Board ID");
    let board = format!("{parent}/views/{id}");
    assert_eq!(page.body["items"][1]["boardColumnFieldId"], Value::Null);
    let (field, created) = create_item(
        &owner,
        &format!("{parent}/fields"),
        FIRST,
        json!({"title":"Sprint","type":"iteration"}),
    )
    .await;
    let (_, task) = create_item(
        &owner,
        &format!("{parent}/tasks"),
        SECOND,
        json!({"title":"Card"}),
    )
    .await;
    let select = json!({"boardColumnFieldId":data(&created, "id")});
    failure(
        &other
            .write("PATCH", &board, Some(FIRST), select.clone())
            .await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    let selected = owner
        .write("PATCH", &board, Some(FIRST), select.clone())
        .await;
    assert_eq!(selected.status, StatusCode::OK);
    assert_eq!(selected.headers[ETAG], SECOND);
    assert_eq!(
        owner.get(&board).await.body["data"]["boardColumnFieldId"],
        select["boardColumnFieldId"]
    );
    failure(
        &owner.write("PATCH", &board, Some(FIRST), select).await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
    assert_custom_board_write_guards(&owner, &board, &field, data(&task, "id")).await;
}

async fn assert_custom_board_write_guards(
    owner: &Client<'_>,
    board: &str,
    field: &str,
    task: &str,
) {
    failure(
        &owner
            .write("DELETE", field, Some(FIRST), json!({"taskCount":0}))
            .await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "FIELD_IN_USE",
    );
    failure(
        &owner
            .write(
                "POST",
                &format!("{board}/tasks/{task}/move"),
                Some(SECOND),
                json!({"taskRevision":"1","previousId":null,"nextId":null,"status":"done"}),
            )
            .await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "VIEW_CUSTOM_COLUMNS",
    );
    let cleared = owner
        .write(
            "PATCH",
            board,
            Some(SECOND),
            json!({"boardColumnFieldId":null}),
        )
        .await;
    assert_eq!(cleared.status, StatusCode::OK);
    assert_eq!(cleared.headers[ETAG], THIRD);
    assert!(cleared.body["data"]["boardColumnFieldId"].is_null());
    assert_eq!(
        owner
            .write("DELETE", field, Some(FIRST), json!({"taskCount":0}))
            .await
            .status,
        StatusCode::NO_CONTENT
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn roadmap_date_sources_patch_independently(pool: DbPool) {
    let (router, user, admin) = sessions(pool).await;
    let (device, _) = start(&line(&router, &user, false), &user).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let project = project(&owner).await;
    let fields = format!("{project}/fields");
    let (_, start) = create_item(
        &owner,
        &fields,
        FIRST,
        json!({"title":"Kickoff","type":"date"}),
    )
    .await;
    let (_, end) = create_item(
        &owner,
        &fields,
        SECOND,
        json!({"title":"Launch","type":"date"}),
    )
    .await;
    let start = data(&start, "id");
    let end = data(&end, "id");
    let views = owner.get(&format!("{project}/views")).await;
    let roadmap = views.body["items"]
        .as_array()
        .expect("views")
        .iter()
        .find(|view| view["layout"] == "roadmap")
        .expect("Roadmap");
    let path = format!(
        "{project}/views/{}",
        roadmap["id"].as_str().expect("Roadmap ID")
    );
    let selected = owner
        .write(
            "PATCH",
            &path,
            Some(FIRST),
            json!({
                "roadmapStartFieldId":start,
                "roadmapEndFieldId":end,
                "filter":"status:done"
            }),
        )
        .await;
    assert_eq!(selected.status, StatusCode::OK);
    assert_eq!(selected.headers[ETAG], SECOND);
    assert_eq!(selected.body["data"]["roadmapStartFieldId"], start);
    assert_eq!(selected.body["data"]["roadmapEndFieldId"], end);
    edit_roadmap_dates(&device, &owner, &project, &path, start, end).await;
    failure(
        &other.get(&format!("{path}/roadmap-tasks")).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    let table = views.body["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|view| view["layout"] == "table")
        .unwrap();
    failure(
        &owner
            .get(&format!(
                "{project}/views/{}/roadmap-tasks",
                table["id"].as_str().unwrap()
            ))
            .await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "ROADMAP_REQUIRED",
    );

    let cleared = owner
        .write(
            "PATCH",
            &path,
            Some(SECOND),
            json!({"roadmapStartFieldId":null}),
        )
        .await;
    assert_eq!(cleared.status, StatusCode::OK);
    assert_eq!(cleared.headers[ETAG], THIRD);
    assert!(cleared.body["data"]["roadmapStartFieldId"].is_null());
    assert_eq!(cleared.body["data"]["roadmapEndFieldId"], end);

    let project_revision = owner.get(&project).await;
    let archived = owner
        .write(
            "PATCH",
            &project,
            Some(project_revision.headers[ETAG].to_str().unwrap()),
            json!({"archived":true}),
        )
        .await;
    assert_eq!(archived.status, StatusCode::OK);
    let page = owner.get(&format!("{path}/roadmap-tasks?filter=")).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.headers[VIEW_REVISION_HEADER], "3");
    assert_eq!(page.body["items"][0]["start"], "2028-02-18");
    assert_eq!(page.body["items"][0]["end"], Value::Null);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn custom_board_column_move_updates_order_and_field_without_changing_status(pool: DbPool) {
    let (router, user, admin) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let project = project(&owner).await;
    let (field, created) = create_item(
        &owner,
        &format!("{project}/fields"),
        FIRST,
        json!({"title":"Lane","type":"singleSelect"}),
    )
    .await;
    let options = owner
        .write(
            "PUT",
            &format!("{field}/options"),
            Some(FIRST),
            json!({
                "options":[{"name":"Review","color":[255,0,0],"description":""},
                           {"name":"Later","color":[0,0,0],"description":""}]
            }),
        )
        .await;
    assert_eq!(options.status, StatusCode::OK);
    let choices = &options.body["data"]["options"];
    let option = &choices[0]["id"];
    let field_id = data(&created, "id");
    let (task, created) = create_item(
        &owner,
        &format!("{project}/tasks"),
        SECOND,
        json!({"title":"Draft"}),
    )
    .await;
    let task_id = data(&created, "id");
    let views = owner.get(&format!("{project}/views")).await;
    let board = views.body["items"]
        .as_array()
        .expect("views")
        .iter()
        .find(|view| view["layout"] == "board")
        .expect("Board");
    let board_id = board["id"].as_str().expect("view ID");
    let board = format!("{project}/views/{board_id}");
    failure(
        &owner.get(&format!("{board}/board-tasks")).await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "CUSTOM_BOARD_REQUIRED",
    );
    assert_eq!(
        owner
            .write(
                "PATCH",
                &board,
                Some(FIRST),
                json!({"boardColumnFieldId":field_id,"filter":"status:done"})
            )
            .await
            .status,
        StatusCode::OK
    );
    assert_board_read_scope(&owner, &other, &board, board_id).await;
    assert_board_pages(&owner, &board, &created["data"], field_id, choices).await;
    let (device, _) = start(&line(&router, &user, false), &user).await;
    assert_column_move(&device, &owner, &board, &task, task_id, field_id, option).await;
    assert_archived_board_read(&owner, &project, &board, task_id).await;
}

async fn assert_board_read_scope(
    owner: &Client<'_>,
    other: &Client<'_>,
    board: &str,
    board_id: &str,
) {
    let path = format!("{board}/board-tasks");
    failure(
        &owner.get(&format!("{path}?limit=101")).await,
        StatusCode::BAD_REQUEST,
        "VALIDATION_ERROR",
    );
    failure(
        &other.get(&path).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    let neighbor = crate::tasks::project(owner).await;
    failure(
        &owner
            .get(&format!("{neighbor}/views/{board_id}/board-tasks"))
            .await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
}

async fn assert_board_pages(
    owner: &Client<'_>,
    board: &str,
    task: &Value,
    field: &str,
    options: &Value,
) {
    let path = format!("{board}/board-tasks");
    for (query, total, items) in [
        ("", 0, json!([])),
        (
            "?limit=1&filter=",
            1,
            json!([{"task":task,"columnId":null}]),
        ),
        ("?limit=1&offset=1&filter=", 1, json!([])),
    ] {
        let response = owner.get(&format!("{path}{query}")).await;
        assert_eq!(response.status, StatusCode::OK);
        assert_eq!(response.headers[CACHE_CONTROL], "private, no-store");
        assert_eq!(response.headers[VIEW_REVISION_HEADER], "2");
        assert_eq!(
            response.body,
            json!({"data":{
                "fieldId":field,"fieldRevision":"2","source":{"type":"singleSelect","options":options},
                "items":items,"total":total
            }})
        );
    }
}

async fn assert_archived_board_read(owner: &Client<'_>, project: &str, board: &str, task_id: &str) {
    let current = owner.get(project).await;
    let archived = owner
        .write(
            "PATCH",
            project,
            Some(current.headers[ETAG].to_str().unwrap()),
            json!({"archived":true}),
        )
        .await;
    assert_eq!(archived.status, StatusCode::OK);
    let page = owner.get(&format!("{board}/board-tasks?filter=")).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.headers[VIEW_REVISION_HEADER], "4");
    assert_eq!(page.body["data"]["items"][0]["task"]["id"], task_id);
    assert!(page.body["data"]["items"][0]["columnId"].is_null());
}

async fn assert_column_move(
    device: &Engine<Line>,
    owner: &Client<'_>,
    board: &str,
    task: &str,
    task_id: &str,
    field_id: &str,
    option: &Value,
) {
    let path = format!("{board}/tasks/{task_id}/move-column");
    let snapshot = owner.get(&format!("{board}/board-tasks?filter=")).await;
    let mut input = json!({
        "taskRevision":"1","fieldId":field_id,"fieldRevision":data(&snapshot.body,"fieldRevision"),
        "previousId":null,"nextId":null
    });
    failure(
        &owner
            .write("POST", &path, Some(SECOND), input.clone())
            .await,
        StatusCode::BAD_REQUEST,
        "VALIDATION_ERROR",
    );
    input["value"] = json!({"type":"singleSelect","value":option});
    let mut stale = input.clone();
    stale["fieldRevision"] = json!("1");
    failure(
        &owner.write("POST", &path, Some(SECOND), stale).await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
    let moved = owner
        .write("POST", &path, Some(SECOND), input.clone())
        .await;
    assert_eq!(moved.status, StatusCode::OK);
    assert_eq!(moved.headers[ETAG], THIRD);
    let selected = owner.get(&format!("{task}/fields/{field_id}")).await;
    assert_eq!(selected.headers[ETAG], SECOND);
    assert_eq!(selected.body["data"], input["value"]);
    let item = owner.get(task).await;
    assert_eq!(item.body["data"]["status"], "todo");
    let page = owner.get(&format!("{board}/board-tasks?filter=")).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.headers[VIEW_REVISION_HEADER], "3");
    assert_eq!(
        page.body["data"]["items"],
        json!([{"task":item.body["data"],"columnId":option}])
    );
    preview_after(device, "moving a card into a custom column").await;
    failure(
        &owner.write("POST", &path, Some(THIRD), input.clone()).await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );

    input["taskRevision"] = json!("2");
    input["value"] = Value::Null;
    let cleared = owner.write("POST", &path, Some(THIRD), input).await;
    assert_eq!(cleared.status, StatusCode::OK);
    let selected = owner.get(&format!("{task}/fields/{field_id}")).await;
    assert_eq!(selected.headers[ETAG], THIRD);
    assert!(selected.body["data"].is_null());
    preview_after(device, "moving a card into the unassigned column").await;
}

struct IterationBoard {
    view: String,
    field: String,
    field_id: String,
    task_id: String,
    cycle: String,
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn iteration_board_reads_assignments_and_guards_moves(pool: DbPool) {
    let (router, user, admin) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let board = setup_iteration_board(&owner).await;
    let view_id = board.view.rsplit('/').next().expect("view ID");
    assert_board_read_scope(&owner, &other, &board.view, view_id).await;
    let before = iteration_board_page(&owner, &board, "2", "2").await;
    assert_eq!(before["items"][0]["columnId"], Value::Null);
    assert_eq!(before["items"][0]["task"]["id"], board.task_id);
    let other_project = project(&owner).await;
    let (_, _, foreign_cycle) = create_board_calendar(&owner, &other_project).await;
    assert_iteration_move(&owner, &board, &foreign_cycle).await;
}

async fn create_board_calendar(owner: &Client<'_>, project: &str) -> (String, String, String) {
    let (field, created) = create_item(
        owner,
        &format!("{project}/fields"),
        FIRST,
        json!({"title":"Calendar","type":"iteration"}),
    )
    .await;
    let result = owner
        .write(
            "POST",
            &format!("{field}/iterations"),
            Some(FIRST),
            json!({"firstDate":"2000-02-28","count":2,"durationDays":2,"breakDays":1}),
        )
        .await;
    assert_eq!(result.status, StatusCode::CREATED);
    assert_eq!(result.headers[ETAG], SECOND);
    let cycles = &result.body["data"]["iterations"];
    assert_eq!(cycles[0]["lastDate"], "2000-02-29");
    assert_eq!(cycles[1]["firstDate"], "2000-03-02");
    (
        field,
        data(&created, "id").to_owned(),
        cycles[0]["id"].as_str().expect("cycle ID").to_owned(),
    )
}

async fn setup_iteration_board(owner: &Client<'_>) -> IterationBoard {
    let project = project(owner).await;
    let (field, field_id, cycle) = create_board_calendar(owner, &project).await;
    let (_, task) = create_item(
        owner,
        &format!("{project}/tasks"),
        SECOND,
        json!({"title":"Draft"}),
    )
    .await;
    let views = owner.get(&format!("{project}/views")).await;
    let board = views.body["items"]
        .as_array()
        .expect("views")
        .iter()
        .find(|view| view["layout"] == "board")
        .expect("Board");
    let view_id = board["id"].as_str().expect("view ID");
    let view = format!("{project}/views/{view_id}");
    let selected = owner
        .write(
            "PATCH",
            &view,
            Some(FIRST),
            json!({"boardColumnFieldId":field_id}),
        )
        .await;
    assert_eq!(selected.status, StatusCode::OK);
    IterationBoard {
        view,
        field,
        field_id,
        task_id: data(&task, "id").to_owned(),
        cycle,
    }
}

async fn iteration_board_page(
    owner: &Client<'_>,
    board: &IterationBoard,
    view_revision: &str,
    field_revision: &str,
) -> Value {
    let page = owner
        .get(&format!("{}/board-tasks?limit=1", board.view))
        .await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(page.headers[VIEW_REVISION_HEADER], view_revision);
    let data = &page.body["data"];
    assert_eq!(data["fieldId"], board.field_id);
    assert_eq!(data["fieldRevision"], field_revision);
    assert_eq!(data["source"], json!({"type":"iteration"}));
    assert_eq!(data["total"], 1);
    data.clone()
}

async fn assert_iteration_move(owner: &Client<'_>, board: &IterationBoard, foreign_cycle: &str) {
    let renamed = owner
        .write(
            "PUT",
            &format!("{}/iterations/{}", board.field, board.cycle),
            Some(SECOND),
            json!({"name":"Discovery","durationDays":2}),
        )
        .await;
    assert_eq!(renamed.status, StatusCode::OK);
    assert_eq!(renamed.headers[ETAG], THIRD);
    let calendar = owner
        .get(&format!("{}/iterations?limit=1&offset=1", board.field))
        .await;
    assert_eq!(calendar.headers[ETAG], THIRD);
    assert_eq!(calendar.body["total"], 2);
    assert_eq!(calendar.body["items"][0]["ordinal"], 2);
    assert_eq!(calendar.body["items"][0]["firstDate"], "2000-03-02");

    let path = format!("{}/tasks/{}/move-column", board.view, board.task_id);
    let mut input = json!({"taskRevision":"1","fieldId":board.field_id,"fieldRevision":"2",
        "previousId":null,"nextId":null,"value":{"type":"iteration","value":board.cycle}});
    failure(
        &owner
            .write("POST", &path, Some(SECOND), input.clone())
            .await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
    assert_eq!(
        iteration_board_page(owner, board, "2", "3").await["items"][0]["columnId"],
        Value::Null
    );
    input["fieldRevision"] = json!("3");
    input["value"]["value"] = json!(foreign_cycle);
    failure(
        &owner
            .write("POST", &path, Some(SECOND), input.clone())
            .await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    input["value"]["value"] = json!(board.cycle);
    let moved = owner
        .write("POST", &path, Some(SECOND), input.clone())
        .await;
    assert_eq!(moved.status, StatusCode::OK);
    assert_eq!(moved.headers[ETAG], THIRD);
    let page = iteration_board_page(owner, board, "3", "3").await;
    assert_eq!(page["items"][0]["columnId"], board.cycle);
    assert_eq!(page["items"][0]["task"]["revision"], "2");
    assert_eq!(page["items"][0]["task"]["status"], "todo");
    input["taskRevision"] = json!("2");
    input["value"] = Value::Null;
    let cleared = owner.write("POST", &path, Some(THIRD), input).await;
    assert_eq!(cleared.status, StatusCode::OK);
    let page = iteration_board_page(owner, board, "4", "3").await;
    assert_eq!(page["items"][0]["columnId"], Value::Null);
}

async fn edit_roadmap_dates(
    device: &Engine<Line>,
    owner: &Client<'_>,
    project: &str,
    view: &str,
    start: &str,
    end: &str,
) {
    let (task, created) = create_item(
        owner,
        &format!("{project}/tasks"),
        FOURTH,
        json!({"title":"Launch plan","start":"2028-02-18","end":"2028-03-01"}),
    )
    .await;
    let path = format!("{view}/tasks/{}/dates", data(&created, "id"));
    let input = json!({"taskRevision":"1","start":"2028-02-29","end":"2028-03-02"});
    reject_invalid_roadmap_dates(owner, &path, start, &input).await;
    let edited = owner.write("PUT", &path, Some(SECOND), input.clone()).await;
    assert_eq!(edited.status, StatusCode::OK);
    assert_eq!(edited.headers[VIEW_REVISION_HEADER], "2");
    assert_eq!(edited.body["data"]["taskRevision"], "2");
    for (field, key) in [(start, "start"), (end, "end")] {
        assert_eq!(edited.body["data"][key], input[key]);
        let value = owner.get(&format!("{task}/fields/{field}")).await;
        assert_eq!(value.headers[ETAG], SECOND);
        assert_eq!(value.body["data"]["value"], input[key]);
    }
    assert_effective_roadmap_dates(owner, view, &task, &input).await;
    preview_after(device, "setting custom roadmap dates").await;
    failure(
        &owner.write("PUT", &path, Some(SECOND), input).await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
    let clear = json!({"taskRevision":"2","start":null,"end":null});
    let cleared = owner.write("PUT", &path, Some(SECOND), clear).await;
    assert_eq!(cleared.status, StatusCode::OK);
    assert_eq!(cleared.body["data"]["taskRevision"], "3");
    assert_eq!(owner.get(view).await.headers[ETAG], SECOND);
    let page = owner.get(&format!("{view}/roadmap-tasks?filter=")).await;
    let row = &page.body["items"][0];
    assert_eq!(row["start"], Value::Null);
    assert_eq!(row["end"], Value::Null);
    assert_eq!(row["task"]["revision"], "3");
    preview_after(device, "clearing custom roadmap dates").await;
}

async fn reject_invalid_roadmap_dates(owner: &Client<'_>, path: &str, field: &str, input: &Value) {
    for invalid in [
        json!({"taskRevision":"1","start":null}),
        json!({"taskRevision":1,"start":null,"end":null}),
        json!({"taskRevision":"1","start":"2027-02-29","end":null}),
        json!({"taskRevision":"1","start":null,"end":null,"fieldId":field}),
    ] {
        assert_eq!(
            owner.write("PUT", path, Some(SECOND), invalid).await.status,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        owner.write("PUT", path, None, input.clone()).await.status,
        StatusCode::PRECONDITION_REQUIRED
    );
    failure(
        &owner.write("PUT", path, Some(FIRST), input.clone()).await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
}

async fn assert_effective_roadmap_dates(owner: &Client<'_>, view: &str, task: &str, input: &Value) {
    let listing = format!("{view}/roadmap-tasks");
    let saved = owner.get(&listing).await;
    assert_eq!(saved.status, StatusCode::OK);
    assert_eq!(saved.body, json!({"items":[],"total":0}));
    let page = owner.get(&format!("{listing}?limit=1&filter=")).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.headers[VIEW_REVISION_HEADER], "2");
    assert_eq!(page.body["total"], 1);
    let row = &page.body["items"][0];
    assert_eq!(row["task"], owner.get(task).await.body["data"]);
    assert_eq!(row["task"]["start"], "2028-02-18");
    assert_eq!(row["task"]["end"], "2028-03-01");
    assert_eq!(row["start"], input["start"]);
    assert_eq!(row["end"], input["end"]);
}
