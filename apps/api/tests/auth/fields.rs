use axum::Router;
use axum::http::StatusCode;
use axum::http::header::ETAG;
use milestones_database::DbPool;
use serde_json::{Value, json};

use crate::backups::preview_after;
use crate::encrypted::{line, start};
use crate::resources::{Client, FIRST, failure, guarded, sessions};
use crate::tasks::{
    FOURTH, SECOND, THIRD, conditional_writes, create_item, invalid_requests, project,
};
use crate::{data, request, send, unauthorized};

pub const COLLECTION: &str = "/api/v1/projects/018d0000-0000-7000-8000-000000000001/fields";
const ITEM: &str = "/api/v1/projects/018d0000-0000-7000-8000-000000000001/fields/018d0000-0000-7000-8000-000000000002";
const LIST: &str = "/api/v1/projects/{projectId}/fields";
const TEMPLATE: &str = "/api/v1/projects/{projectId}/fields/{fieldId}";

const VALUE: &str = "/api/v1/projects/018d0000-0000-7000-8000-000000000001/tasks/018d0000-0000-7000-8000-000000000002/fields/018d0000-0000-7000-8000-000000000003";

pub async fn anonymous(router: &Router, openapi: &Value) {
    let path = &openapi["paths"]["/api/v1/projects/{projectId}/tasks/{taskId}/fields/{fieldId}"];
    for method in ["get", "put", "delete"] {
        let req = request(&method.to_uppercase(), VALUE)
            .body(axum::body::Body::empty())
            .expect("request");
        unauthorized(&send(router, req).await);
        assert_eq!(path[method]["security"], json!([{"bearerAuth":[]}]));
    }
    for method in ["put", "delete"] {
        let params = path[method]["parameters"].as_array().expect("parameters");
        for name in ["If-Match", "X-Field-Revision"] {
            assert!(params.iter().any(|param| param["name"] == name
                && param["in"] == "header"
                && param["required"] == true));
        }
    }
    for (suffix, write) in [
        ("options", "put"),
        ("iterations", "post"),
        ("iterations/schedule", "put"),
    ] {
        for method in ["get", write] {
            let req = request(&method.to_uppercase(), &format!("{ITEM}/{suffix}"))
                .body(axum::body::Body::empty())
                .expect("request");
            unauthorized(&send(router, req).await);
            assert_eq!(
                openapi["paths"][format!("{TEMPLATE}/{suffix}")][method]["security"],
                json!([{"bearerAuth":[]}])
            );
        }
    }
    for (method, suffix) in [("post", "convert"), ("get", "impact")] {
        let req = request(&method.to_uppercase(), &format!("{ITEM}/{suffix}"))
            .body(axum::body::Body::empty())
            .expect("request");
        unauthorized(&send(router, req).await);
        assert_eq!(
            openapi["paths"][format!("{TEMPLATE}/{suffix}")][method]["security"],
            json!([{"bearerAuth":[]}])
        );
    }
    guarded(router, openapi, COLLECTION, ITEM, TEMPLATE).await;
    conditional_writes(openapi, LIST, TEMPLATE, &["projectId", "fieldId"]);
    assert_field_contracts(openapi);
}

fn assert_field_contracts(openapi: &Value) {
    let schemas = &openapi["components"]["schemas"];
    let update = &openapi["paths"][format!("{TEMPLATE}/iterations/{{iterationId}}")]["put"];
    assert_eq!(update["operationId"], "updateFieldIteration");
    assert_eq!(update["security"], json!([{"bearerAuth":[]}]));
    assert_eq!(
        schemas["UpdateIterationRequest"]["required"],
        json!(["name", "durationDays"])
    );
    assert_eq!(
        schemas["UpdateIterationRequest"]["additionalProperties"],
        false
    );
    assert_eq!(
        schemas["DeleteFieldRequest"]["required"],
        json!(["taskCount"])
    );
    assert_eq!(schemas["DeleteFieldRequest"]["additionalProperties"], false);
    assert!(openapi["paths"][format!("{TEMPLATE}/impact")]["get"]["responses"]["200"]["headers"]["ETag"].is_object());
    assert_eq!(
        schemas["FieldTypeDto"]["enum"],
        json!(["text", "number", "date", "singleSelect", "iteration"])
    );
    assert_eq!(schemas["PatchFieldRequest"]["additionalProperties"], false);
    assert!(
        schemas["PatchFieldRequest"]["properties"]
            .get("type")
            .is_none()
    );
    assert_eq!(
        schemas["CreateFieldRequest"]["properties"]["unit"]["maxLength"],
        16
    );
}

pub async fn invalid(router: &Router, token: &str) {
    let client = Client { router, token };
    invalid_conversion(&client).await;
    for body in [
        json!({}),
        json!([0]),
        json!({"taskCount": null}),
        json!({"taskCount": "0"}),
        json!({"taskCount": -1}),
        json!({"taskCount": 1.5}),
        json!({"taskCount": 9_007_199_254_740_992u64}),
        json!({"taskCount": 0, "ownerId": "other"}),
    ] {
        failure(
            &client.write("DELETE", ITEM, Some(FIRST), body).await,
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
        );
    }
    failure(
        &client.write("DELETE", ITEM, Some(FIRST), Value::Null).await,
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "UNSUPPORTED_MEDIA_TYPE",
    );
    let cycles = format!("{ITEM}/iterations");
    failure(
        &client.write("POST", &cycles, None, json!({})).await,
        StatusCode::PRECONDITION_REQUIRED,
        "PRECONDITION_REQUIRED",
    );
    for invalid in [
        json!({"firstDate":"2028-02-29T00:00:00Z","durationDays":7,"count":1}),
        json!({"firstDate":"2027-02-29","durationDays":7,"count":1}),
        json!({"firstDate":"2028-02-29","durationDays":7,"count":1,"breakDays":null}),
        json!({"firstDate":"2028-02-29","durationDays":7,"count":1,"ownerId":"other"}),
    ] {
        failure(
            &client.write("POST", &cycles, Some(FIRST), invalid).await,
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
        );
    }
    let path = format!("{ITEM}/options");
    failure(
        &client
            .write("PUT", &path, None, json!({"options":[]}))
            .await,
        StatusCode::PRECONDITION_REQUIRED,
        "PRECONDITION_REQUIRED",
    );
    for invalid in [
        json!({"options":null}),
        json!({"options":[],"order":1}),
        json!({"options":[{"name":"A","color":[300,1,2],"description":""}]}),
        json!({"options":[{"id":null,"name":"A","color":[1,2,3],"description":""}]}),
        json!({"options":[{"id":"bad","name":"A","color":[1,2,3],"description":""}]}),
    ] {
        failure(
            &client.write("PUT", &path, Some(FIRST), invalid).await,
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
        );
    }
    for body in [
        json!({"type":"number","value":"4"}),
        json!({"type":"text","value":null}),
        json!({"type":"date","value":"2025-02-29"}),
        json!({"type":"date","value":"2028-02-29T00:00:00Z"}),
        json!({"type":"text","value":"","unit":"km"}),
        json!({"type":"iteration","value":"bad"}),
        json!({"type":"singleSelect","value":"bad"}),
        json!({"type":"unknown","value":true}),
    ] {
        failure(
            &client.write_value("PUT", VALUE, FIRST, "1", body).await,
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
        );
    }
    invalid_value_headers(&client).await;
    invalid_requests(&client, COLLECTION, ITEM).await;
    for body in [
        json!({"title":"Weight","type":"checkbox"}),
        json!({"title":"Weight","type":{"number":null}}),
        json!({"title":"Weight","type":"number","unit":null}),
        json!({"title":"Weight","type":"text","ownerId":"other"}),
        json!({"title":"Weight","type":"text","order":null}),
        json!({"title":"Weight","type":"date","projectId":"other"}),
    ] {
        failure(
            &client.write("POST", COLLECTION, Some(FIRST), body).await,
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
        );
    }
    for body in [
        json!({"type":"text"}),
        json!({"order":null}),
        json!({"title":null}),
        json!({"unit":12}),
    ] {
        failure(
            &client.write("PATCH", ITEM, Some(FIRST), body).await,
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
        );
    }
    for path in [
        "/api/v1/projects/not-a-project/fields",
        &format!("{COLLECTION}/invalid"),
    ] {
        failure(
            &client.get(path).await,
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
        );
    }
}

async fn invalid_value_headers(client: &Client<'_>) {
    let field = ("X-Field-Revision", "1");
    let value = json!({"type":"number","value":1});
    for method in ["PUT", "DELETE"] {
        for missing in [
            client.write(method, VALUE, None, value.clone()).await,
            client
                .write(method, VALUE, Some(FIRST), value.clone())
                .await,
            client
                .write_with(method, VALUE, None, &[field], value.clone())
                .await,
        ] {
            failure(
                &missing,
                StatusCode::PRECONDITION_REQUIRED,
                "PRECONDITION_REQUIRED",
            );
        }
        let duplicate = client
            .write_with(method, VALUE, Some(FIRST), &[field, field], value.clone())
            .await;
        failure(&duplicate, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
        assert_eq!(duplicate.body["field"], field.0);
        for invalid in [
            "",
            "0",
            "01",
            "+1",
            "-1",
            "1.0",
            " 1",
            "1 ",
            FIRST,
            "*",
            "1, 2",
            "9223372036854775808",
        ] {
            let reply = client
                .write_value(method, VALUE, FIRST, invalid, value.clone())
                .await;
            failure(&reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
            assert_eq!(reply.body["field"], field.0);
        }
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn fields_follow_the_project_and_field_etags(pool: DbPool) {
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
    let collection = format!("{parent}/fields");
    let wrong = project(&owner).await;
    let input = json!({"type":"number","title":" Weight ","unit":" kg "});
    let (path, created) = create_item(&owner, &collection, FIRST, input.clone()).await;
    assert_eq!(created["data"]["type"], "number");
    assert_eq!(created["data"]["unit"], "kg");
    assert_eq!(created["data"]["title"], "Weight");
    assert_eq!(owner.get(&parent).await.headers[ETAG], SECOND);
    let stale = owner.write("POST", &collection, Some(FIRST), input).await;
    failure(&stale, StatusCode::PRECONDITION_FAILED, "STALE_REVISION");
    let misplaced = format!("{wrong}/fields/{}", data(&created, "id"));
    for (client, item) in [(&other, &path), (&owner, &misplaced)] {
        for reply in [
            client.get(item).await,
            client.get(&format!("{item}/impact")).await,
            client
                .write("PATCH", item, Some(FIRST), json!({"title":"Other"}))
                .await,
            client
                .write("DELETE", item, Some(FIRST), json!({"taskCount":0}))
                .await,
        ] {
            failure(&reply, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
        }
    }
    let invalid = owner
        .write(
            "POST",
            &collection,
            Some(SECOND),
            json!({"type":"text","title":"Notes","unit":"kg"}),
        )
        .await;
    failure(&invalid, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    let (_, text) = create_item(
        &owner,
        &collection,
        SECOND,
        json!({"type":"text","title":"Notes"}),
    )
    .await;
    assert_eq!(text["data"]["unit"], Value::Null);
    let changed = owner
        .write(
            "PATCH",
            &path,
            Some(FIRST),
            json!({"unit":null,"title":"Mass","order":5}),
        )
        .await;
    assert_eq!(changed.headers[ETAG], SECOND);
    assert_eq!(changed.body["data"]["unit"], Value::Null);
    assert_eq!(owner.get(&parent).await.headers[ETAG], THIRD);
    assert_eq!(
        owner
            .get(&format!("{collection}?limit=1&offset=1"))
            .await
            .body,
        json!({"items":[changed.body["data"]],"total":2})
    );
    failure(
        &owner
            .write("DELETE", &path, Some(FIRST), json!({"taskCount":0}))
            .await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
    assert_eq!(
        owner
            .write("DELETE", &path, Some(SECOND), json!({"taskCount":0}))
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    failure(
        &owner.get(&path).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );

    failure(
        &owner.get(&format!("{path}/impact")).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    let archived = owner
        .write("PATCH", &parent, Some(FOURTH), json!({"archived":true}))
        .await;
    assert_eq!(archived.status, StatusCode::OK);
    let text_path = format!("{collection}/{}", data(&text, "id"));
    assert_eq!(owner.get(&text_path).await.status, StatusCode::OK);
    let impact = owner.get(&format!("{text_path}/impact")).await;
    assert_eq!(impact.headers[ETAG], FIRST);
    assert_eq!(
        impact.body,
        json!({"data":{"taskCount":0,"conversionTasks":[]}})
    );
    failure(
        &owner
            .write("DELETE", &text_path, Some(FIRST), json!({"taskCount":0}))
            .await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "PROJECT_ARCHIVED",
    );
    let denied = owner
        .write("PATCH", &text_path, Some(FIRST), json!({"title":"Hidden"}))
        .await;
    failure(
        &denied,
        StatusCode::UNPROCESSABLE_ENTITY,
        "PROJECT_ARCHIVED",
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn task_values_use_task_revisions_and_live_fields(pool: DbPool) {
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
    let (task, _) = create_item(
        &owner,
        &format!("{parent}/tasks"),
        FIRST,
        json!({"title":"Test"}),
    )
    .await;
    let (field, created) = create_item(
        &owner,
        &format!("{parent}/fields"),
        SECOND,
        json!({"title":"Cost","type":"number"}),
    )
    .await;
    let path = format!("{task}/fields/{}", data(&created, "id"));
    let value = json!({"type":"number","value":2.5});
    assert_eq!(owner.get(&path).await.body, json!({"data":null}));
    failure(
        &other.get(&path).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    failure(
        &owner
            .write_value(
                "PUT",
                &path,
                FIRST,
                "1",
                json!({"type":"text","value":"2.5"}),
            )
            .await,
        StatusCode::BAD_REQUEST,
        "VALIDATION_ERROR",
    );
    let preview = format!("{field}/impact");
    let before = owner.get(&preview).await;
    assert_eq!(before.headers[ETAG], FIRST);
    assert_eq!(
        before.body,
        json!({"data":{"taskCount":0,"conversionTasks":null}})
    );
    let set = owner
        .write_value("PUT", &path, FIRST, "1", value.clone())
        .await;
    assert_eq!(set.status, StatusCode::OK);
    assert_eq!(set.headers[ETAG], SECOND);
    assert_eq!(set.body, json!({"data":value}));
    let stale = owner
        .write(
            "DELETE",
            &field,
            Some(FIRST),
            json!({"taskCount":before.body["data"]["taskCount"]}),
        )
        .await;
    failure(&stale, StatusCode::PRECONDITION_FAILED, "STALE_REVISION");
    let after = owner.get(&preview).await;
    assert_eq!(after.headers[ETAG], FIRST);
    assert_eq!(
        after.body,
        json!({"data":{"taskCount":1,"conversionTasks":null}})
    );
    assert_eq!(owner.get(&parent).await.headers[ETAG], THIRD);
    assert_eq!(owner.get(&path).await.body, set.body);
    assert_eq!(owner.get(&task).await.headers[ETAG], SECOND);
    failure(
        &owner
            .write_value("DELETE", &path, FIRST, "1", Value::Null)
            .await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
    let changed = owner
        .write("PATCH", &field, Some(FIRST), json!({"unit":"USD"}))
        .await;
    assert_eq!(changed.headers[ETAG], SECOND);
    for method in ["PUT", "DELETE"] {
        let hidden = other
            .write_value(method, &path, SECOND, "1", value.clone())
            .await;
        failure(&hidden, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
        let stale = owner
            .write_value(
                method,
                &path,
                SECOND,
                "1",
                json!({"type":"number","value":3}),
            )
            .await;
        failure(&stale, StatusCode::PRECONDITION_FAILED, "STALE_REVISION");
    }
    let unchanged = owner.get(&path).await;
    assert_eq!(unchanged.headers[ETAG], SECOND);
    assert_eq!(unchanged.body, set.body);
    let clear = owner
        .write_value("DELETE", &path, SECOND, "2", Value::Null)
        .await;
    assert_eq!(clear.status, StatusCode::NO_CONTENT);
    assert_eq!(clear.headers[ETAG], THIRD);
    assert_eq!(owner.get(&path).await.body, json!({"data":null}));
    assert_eq!(
        owner
            .write_value("PUT", &path, THIRD, "2", value)
            .await
            .headers[ETAG],
        FOURTH
    );
    assert_eq!(
        owner
            .write("DELETE", &field, Some(SECOND), json!({"taskCount":1}))
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    for (item, offset, expected) in [(&task, 1usize, "customFields"), (&parent, 2, "fields")] {
        let history = owner.get(&format!("{item}/activity?offset={offset}")).await;
        assert_eq!(history.status, StatusCode::OK);
        assert_eq!(history.body["total"], 4);
        let entries = history.body["items"].as_array().expect("activity page");
        assert_eq!(entries.len(), 4 - offset);
        for entry in entries {
            assert_eq!(entry["changedFields"], json!([expected]));
        }
    }
    failure(
        &owner.get(&path).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn option_order_and_task_selection_have_separate_revisions(pool: DbPool) {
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
    let (field, created) = create_item(
        &owner,
        &format!("{parent}/fields"),
        FIRST,
        json!({"title":"Team","type":"singleSelect"}),
    )
    .await;
    let (task, _) = create_item(
        &owner,
        &format!("{parent}/tasks"),
        SECOND,
        json!({"title":"Test"}),
    )
    .await;
    let path = format!("{field}/options");
    assert_eq!(owner.get(&path).await.body, json!({"data":{"options":[]}}));
    failure(
        &other.get(&path).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    let input = json!({"options":[{"name":"Red","color":[255,0,0],"description":"Primary"},{"name":"Blue","color":[0,0,255],"description":""}]});
    let options = owner.write("PUT", &path, Some(FIRST), input.clone()).await;
    assert_eq!(options.status, StatusCode::OK);
    assert_eq!(options.headers[ETAG], SECOND);
    assert_eq!(owner.get(&field).await.headers[ETAG], SECOND);
    failure(
        &owner.write("PUT", &path, Some(FIRST), input).await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
    let red = &options.body["data"]["options"][0];
    let blue = &options.body["data"]["options"][1];
    let value_path = format!("{task}/fields/{}", data(&created, "id"));
    let value = json!({"type":"singleSelect","value":red["id"]});
    let stored = owner
        .write_value("PUT", &value_path, FIRST, "2", value.clone())
        .await;
    assert_eq!(stored.status, StatusCode::OK);
    assert_eq!(stored.headers[ETAG], SECOND);
    failure(
        &owner
            .write("PUT", &path, Some(SECOND), json!({"options":[blue]}))
            .await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "OPTION_IN_USE",
    );
    let mut renamed = blue.clone();
    renamed["name"] = json!("Green");
    let reordered = json!({"options":[renamed,red]});
    let updated = owner
        .write("PUT", &path, Some(SECOND), reordered.clone())
        .await;
    assert_eq!(updated.headers[ETAG], THIRD);
    assert_eq!(owner.get(&path).await.body, json!({"data":reordered}));
    let stale = owner
        .write_value(
            "PUT",
            &value_path,
            SECOND,
            "2",
            json!({"type":"singleSelect","value":blue["id"]}),
        )
        .await;
    failure(&stale, StatusCode::PRECONDITION_FAILED, "STALE_REVISION");
    let selected = owner.get(&value_path).await;
    assert_eq!(selected.headers[ETAG], SECOND);
    assert_eq!(selected.body, json!({"data":value}));
    let remaining = json!({"options":[red]});
    let removed = owner
        .write("PUT", &path, Some(THIRD), remaining.clone())
        .await;
    assert_eq!(removed.status, StatusCode::OK);
    assert_eq!(removed.body, json!({"data":remaining}));
    let (device, _) = start(&line(&router, &user, false), &user).await;
    preview_after(&device, "removing an unused select option").await;
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn iteration_edits_preserve_history_and_assignments(pool: DbPool) {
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
    let (field, created) = create_item(
        &owner,
        &format!("{parent}/fields"),
        FIRST,
        json!({"title":"Sprint","type":"iteration"}),
    )
    .await;
    let (task, _) = create_item(
        &owner,
        &format!("{parent}/tasks"),
        SECOND,
        json!({"title":"Cycle task"}),
    )
    .await;
    let path = format!("{field}/iterations");
    let input = json!({"firstDate":"2000-02-28","durationDays":2,"count":2,"breakDays":1});
    failure(
        &other.write("POST", &path, Some(FIRST), input.clone()).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    let result = owner.write("POST", &path, Some(FIRST), input.clone()).await;
    assert_eq!(result.status, StatusCode::CREATED);
    assert_eq!(result.headers[ETAG], SECOND);
    let items = &result.body["data"]["iterations"];
    assert_eq!(items[0]["lastDate"], "2000-02-29");
    assert_eq!(items[1]["firstDate"], "2000-03-02");
    failure(
        &owner.write("POST", &path, Some(FIRST), input.clone()).await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
    failure(
        &owner.write("POST", &path, Some(SECOND), input).await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "ITERATION_OVERLAP",
    );
    let value_path = format!("{task}/fields/{}", data(&created, "id"));
    let value = json!({"type":"iteration","value":items[0]["id"]});
    let stored = owner
        .write_value("PUT", &value_path, FIRST, "2", value.clone())
        .await;
    assert_eq!(stored.headers[ETAG], SECOND);
    let more = owner
        .write(
            "POST",
            &path,
            Some(SECOND),
            json!({"firstDate":"2000-03-04","count":1,"durationDays":14}),
        )
        .await;
    assert_eq!(more.headers[ETAG], THIRD);
    let page = owner.get(&format!("{path}?limit=2")).await;
    assert_eq!(page.headers[ETAG], THIRD);
    assert_eq!(page.body, json!({"items":items,"total":3}));
    assert_eq!(owner.get(&value_path).await.body, json!({"data":value}));
    rename_and_reset(&owner, &other, &path, &items[0]).await;
    assert_eq!(owner.get(&value_path).await.body, json!({"data":value}));
    filter_next_iteration(&owner, &parent, &path, &value_path, &task).await;
}

async fn filter_next_iteration(
    owner: &Client<'_>,
    project: &str,
    calendar: &str,
    value_path: &str,
    task: &str,
) {
    let existing = owner.get(calendar).await;
    assert_eq!(existing.status, StatusCode::OK);
    let revision = existing.headers[ETAG].to_str().expect("field ETag");
    let choices = owner
        .write(
            "POST",
            calendar,
            Some(revision),
            json!({"firstDate":"9999-12-29","count":2,"durationDays":1,"breakDays":1}),
        )
        .await;
    assert_eq!(choices.status, StatusCode::CREATED);
    let cycles = &choices.body["data"]["iterations"];
    let future = &cycles[0]["id"];
    let tag = choices.headers[ETAG].to_str().expect("field ETag");
    let selected = owner
        .write_value(
            "PUT",
            value_path,
            SECOND,
            tag.trim_matches('"'),
            json!({"type":"iteration","value":future}),
        )
        .await;
    assert_eq!(selected.status, StatusCode::OK);
    resize_future(owner, calendar, cycles, tag).await;
    let assigned = owner.get(value_path).await;
    assert_eq!(assigned.headers[ETAG], selected.headers[ETAG]);
    assert_eq!(&assigned.body["data"]["value"], future);
    let views = owner.get(&format!("{project}/views")).await;
    let view = views.body["items"][0]["id"].as_str().expect("view ID");
    let list = format!("{project}/views/{view}/tasks");
    let page = owner
        .get(&format!("{list}?filter=iteration%3A%40next"))
        .await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.body["total"], 1);
    assert_eq!(
        page.body["items"][0]["id"],
        task.rsplit('/').next().expect("task ID")
    );
    let complement = owner
        .get(&format!("{list}?filter=-iteration%3A%40next"))
        .await;
    assert_eq!(complement.body["total"], 0);
}

async fn resize_future(owner: &Client<'_>, calendar: &str, cycles: &Value, revision: &str) {
    let path = format!("{calendar}/{}", cycles[0]["id"].as_str().unwrap());
    let edit = |duration| json!({"name":null, "durationDays":duration});
    failure(
        &owner.write("PUT", &path, None, edit(2)).await,
        StatusCode::PRECONDITION_REQUIRED,
        "PRECONDITION_REQUIRED",
    );
    failure(
        &owner.write("PUT", &path, Some(revision), edit(3)).await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "ITERATION_OVERLAP",
    );
    let saved = owner.write("PUT", &path, Some(revision), edit(2)).await;
    assert_eq!(saved.status, StatusCode::OK);
    assert_ne!(saved.headers[ETAG], revision);
    let mut expected = cycles[0].clone();
    expected["lastDate"] = json!("9999-12-30");
    expected["durationDays"] = json!(2);
    assert_eq!(saved.body["data"], expected);
    failure(
        &owner.write("PUT", &path, Some(revision), edit(2)).await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
    let list = owner.get(calendar).await;
    assert_eq!(list.headers[ETAG], saved.headers[ETAG]);
    let items = list.body["items"].as_array().unwrap();
    assert_eq!(items[items.len() - 2], expected);
    assert_eq!(items[items.len() - 1], cycles[1]);
}

async fn rename_and_reset(
    owner: &Client<'_>,
    other: &Client<'_>,
    calendar: &str,
    original: &Value,
) {
    let id = original["id"].as_str().expect("cycle ID");
    let path = format!("{calendar}/{id}");
    failure(
        &other
            .write(
                "PUT",
                &path,
                Some(THIRD),
                json!({"name":"Private","durationDays":3}),
            )
            .await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    for invalid in [
        json!({"name":null}),
        json!({"durationDays":2}),
        json!({"name":null,"durationDays":0}),
        json!({"name":null,"durationDays":367}),
        json!({"name":null,"durationDays":2,"firstDate":"2000-02-28"}),
        json!([null, 2]),
    ] {
        failure(
            &owner.write("PUT", &path, Some(THIRD), invalid).await,
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
        );
    }
    failure(
        &owner
            .write(
                "PUT",
                &path,
                Some(THIRD),
                json!({"name":"Rejected","durationDays":3}),
            )
            .await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "ITERATION_COMPLETED",
    );
    let named = owner
        .write(
            "PUT",
            &path,
            Some(THIRD),
            json!({"name":"  Sprint 1  ","durationDays":2}),
        )
        .await;
    assert_eq!(named.status, StatusCode::OK);
    assert_eq!(named.headers[ETAG], FOURTH);
    let mut expected = original.clone();
    expected["name"] = json!("Sprint 1");
    assert_eq!(named.body, json!({"data":expected}));
    assert_eq!(owner.get(calendar).await.body["items"][0], expected);
    let reset = owner
        .write(
            "PUT",
            &path,
            Some(FOURTH),
            json!({"name":null,"durationDays":2}),
        )
        .await;
    assert_eq!(reset.status, StatusCode::OK);
    assert_eq!(reset.headers[ETAG], "\"5\"");
    assert_eq!(reset.body, json!({"data":original}));
}

async fn invalid_conversion(client: &Client<'_>) {
    let path = format!("{ITEM}/convert");
    failure(
        &client.write("POST", &path, None, json!({})).await,
        StatusCode::PRECONDITION_REQUIRED,
        "PRECONDITION_REQUIRED",
    );
    let id = "018d0000-0000-7000-8000-000000000003";
    for body in [
        json!({"tasks":[]}),
        json!({"type":"singleSelect"}),
        json!({"type":"text","tasks":[]}),
        json!({"type":"singleSelect","tasks":[],"delete":true}),
        json!({"type":"singleSelect","tasks":[[id,"1"]]}),
        json!({"type":"singleSelect","tasks":[{"id":"bad","revision":"1"}]}),
        json!({"type":"singleSelect","tasks":[{"id":id,"revision":"01"}]}),
        json!({"type":"singleSelect","tasks":[{"id":id,"revision":"1"},{"id":id,"revision":"2"}]}),
    ] {
        failure(
            &client.write("POST", &path, Some(FIRST), body).await,
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
        );
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn conversion_checks_live_values_and_is_idempotent(pool: DbPool) {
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
    let (field, created) = create_item(
        &owner,
        &format!("{parent}/fields"),
        FIRST,
        json!({"title":"Team","type":"text"}),
    )
    .await;
    let (task, item) = create_item(
        &owner,
        &format!("{parent}/tasks"),
        SECOND,
        json!({"title":"Task"}),
    )
    .await;
    let path = format!("{field}/convert");
    let value_path = format!("{task}/fields/{}", data(&created, "id"));
    let preview = format!("{field}/impact");
    check_conversion_limit(&owner, &path).await;
    let text = |value: &str| json!({"type":"text","value":value});
    assert_eq!(
        owner
            .write_value("PUT", &value_path, FIRST, "1", text(" Blue "))
            .await
            .status,
        StatusCode::OK
    );
    let impact = owner.get(&preview).await;
    assert_eq!(impact.headers[ETAG], FIRST);
    assert_eq!(
        impact.body,
        json!({"data":{"taskCount":1,"conversionTasks":[{"id":data(&item,"id"),"revision":"2"}]}})
    );
    let request =
        |body: &Value| json!({"type":"singleSelect","tasks":body["data"]["conversionTasks"]});
    failure(
        &other
            .write("POST", &path, Some(FIRST), request(&impact.body))
            .await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    failure(
        &owner
            .write("POST", &path, Some(FIRST), request(&impact.body))
            .await,
        StatusCode::BAD_REQUEST,
        "VALIDATION_ERROR",
    );
    assert_eq!(
        owner.get(&value_path).await.body,
        json!({"data":text(" Blue ")})
    );
    assert_eq!(
        owner
            .write_value("PUT", &value_path, SECOND, "1", text("Blue"))
            .await
            .status,
        StatusCode::OK
    );
    failure(
        &owner
            .write("POST", &path, Some(FIRST), request(&impact.body))
            .await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
    let refreshed = owner.get(&preview).await;
    assert_eq!(refreshed.headers[ETAG], FIRST);
    assert_eq!(
        refreshed.body["data"]["conversionTasks"][0]["revision"],
        "3"
    );
    let converted = owner
        .write("POST", &path, Some(FIRST), request(&refreshed.body))
        .await;
    assert_eq!(converted.status, StatusCode::OK);
    assert_eq!(converted.headers[ETAG], SECOND);
    assert_eq!(converted.body["data"]["type"], "singleSelect");
    let latest = owner.get(&preview).await;
    assert_eq!(latest.headers[ETAG], SECOND);
    assert_eq!(
        latest.body,
        json!({"data":{"taskCount":1,"conversionTasks":null}})
    );
    let retry = json!({"type":"singleSelect","tasks":[{"id":data(&item,"id"),"revision":"4"}]});
    let noop = owner.write("POST", &path, Some(SECOND), retry).await;
    assert_eq!(noop.body, converted.body);
    assert_eq!(owner.get(&parent).await.headers[ETAG], FOURTH);
    let options = owner.get(&format!("{field}/options")).await;
    let blue = &options.body["data"]["options"][0];
    assert_eq!(blue["name"], "Blue");
    let selected = owner.get(&value_path).await;
    assert_eq!(selected.headers[ETAG], FOURTH);
    assert_eq!(
        selected.body,
        json!({"data":{"type":"singleSelect","value":blue["id"]}})
    );
}

async fn check_conversion_limit(owner: &Client<'_>, path: &str) {
    let task = || json!({"id":uuid::Uuid::now_v7().to_string(),"revision":i64::MAX.to_string()});
    let mut tasks: Vec<_> = (0..1024).map(|_| task()).collect();
    // A full capture reaches revision validation even with 19-digit revisions.
    let body = |tasks: &[Value]| json!({"type":"singleSelect","tasks":tasks});
    failure(
        &owner.write("POST", path, Some(FIRST), body(&tasks)).await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
    tasks.push(task());
    failure(
        &owner.write("POST", path, Some(FIRST), body(&tasks)).await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "FIELD_CONVERSION_LIMIT",
    );
    tasks.extend((0..16).map(|_| task()));
    failure(
        &owner.write("POST", path, Some(FIRST), body(&tasks)).await,
        StatusCode::PAYLOAD_TOO_LARGE,
        "PAYLOAD_TOO_LARGE",
    );
}

fn cadence() -> Value {
    json!({"schedule":{"durationDays":7,"breakDays":2}})
}

async fn enable(owner: &Client<'_>, other: &Client<'_>, calendar: &str, today: &str) -> Value {
    let path = format!("{calendar}/schedule");
    let initial = owner.get(&path).await;
    assert_eq!(initial.body, json!({"data":{"schedule":null}}));
    assert_eq!(initial.headers[ETAG], FIRST);
    assert_eq!(other.get(&path).await.status, StatusCode::NOT_FOUND);
    failure(
        &owner.write("PUT", &path, Some(FIRST), cadence()).await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "EMPTY_CALENDAR",
    );
    let existing = owner
        .write(
            "POST",
            calendar,
            Some(FIRST),
            json!({"firstDate":today,"durationDays":14,"count":1}),
        )
        .await;
    assert_eq!(existing.status, StatusCode::CREATED);
    for body in [
        json!({}),
        json!({"schedule":[7,2]}),
        json!({"schedule":{"durationDays":0,"breakDays":2}}),
        json!({"schedule":{"durationDays":1,"breakDays":366}}),
    ] {
        assert_eq!(
            owner.write("PUT", &path, Some(SECOND), body).await.status,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        other
            .write("PUT", &path, Some(SECOND), cadence())
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let scheduled = owner.write("PUT", &path, Some(SECOND), cadence()).await;
    assert_eq!(scheduled.body, json!({"data":cadence()}));
    assert_eq!(scheduled.headers[ETAG], THIRD);
    failure(
        &owner
            .write("PUT", &path, Some(SECOND), json!({"schedule":null}))
            .await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
    existing.body["data"]["iterations"][0].clone()
}

async fn archive(owner: &Client<'_>, project: &str, archived: bool) {
    let current = owner.get(project).await;
    let tag = current.headers[ETAG].to_str().unwrap();
    let patched = owner
        .write("PATCH", project, Some(tag), json!({"archived":archived}))
        .await;
    assert_eq!(patched.status, StatusCode::OK);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn scheduled_cycles_are_scoped_and_idempotent(pool: DbPool) {
    let (router, user, root) = sessions(pool.clone()).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&root, "token"),
    };
    let first = line(&router, &user, false);
    let second = line(&router, &user, false);
    let ((device, _), (peer, _)) = tokio::join!(start(&first, &user), start(&second, &user));
    let parent = project(&owner).await;
    let (field, created) = create_item(
        &owner,
        &format!("{parent}/fields"),
        FIRST,
        json!({"title":"Sprint","type":"iteration"}),
    )
    .await;
    let (task, _) = create_item(
        &owner,
        &format!("{parent}/tasks"),
        SECOND,
        json!({"title":"Assigned"}),
    )
    .await;
    let calendar = format!("{field}/iterations");
    let today: String = sqlx::query_scalar("SELECT to_char(now() AT TIME ZONE 'UTC','YYYY-MM-DD')")
        .fetch_one(&pool)
        .await
        .unwrap();
    let saved = enable(&owner, &other, &calendar, &today).await;
    let path = format!("{task}/fields/{}", data(&created, "id"));
    let assignment = json!({"type":"iteration","value":saved["id"]});
    assert_eq!(
        owner
            .write_value("PUT", &path, FIRST, "3", assignment.clone())
            .await
            .status,
        StatusCode::OK
    );
    archive(&owner, &parent, true).await;
    device.sync().await.unwrap();
    device.maintain().await.unwrap();
    assert_eq!(owner.get(&calendar).await.body["total"], 1);
    archive(&owner, &parent, false).await;
    let before = owner.get("/api/v1/changes").await.body;
    device.sync().await.unwrap();
    peer.sync().await.unwrap();
    let (a, b) = tokio::join!(device.maintain(), peer.maintain());
    a.unwrap();
    b.unwrap();
    let after = owner.get("/api/v1/changes").await.body;
    assert_ne!(before, after);
    device.maintain().await.unwrap();
    assert_eq!(owner.get("/api/v1/changes").await.body, after);
    let list = owner.get(&calendar).await;
    assert_eq!(list.headers[ETAG], FOURTH);
    assert_eq!(list.body["total"], 2);
    assert_eq!(list.body["items"][0], saved);
    let future = &list.body["items"][1];
    let day: jiff::civil::Date = today.parse().unwrap();
    assert_eq!(
        future["firstDate"],
        day.checked_add(jiff::Span::new().days(16))
            .unwrap()
            .to_string()
    );
    assert_eq!(future["durationDays"], 7);
    assert_eq!(future["ordinal"], 2);
    assert_eq!(owner.get(&path).await.body, json!({"data":assignment}));
    let disabled = owner
        .write(
            "PUT",
            &format!("{calendar}/schedule"),
            Some(FOURTH),
            json!({"schedule":null}),
        )
        .await;
    assert_eq!(disabled.body, json!({"data":{"schedule":null}}));
    assert_eq!(owner.get(&calendar).await.body, list.body);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn retired_and_disabled_calendars_do_not_generate(pool: DbPool) {
    let (router, user, _) = sessions(pool.clone()).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let wire = line(&router, &user, false);
    let (device, _) = start(&wire, &user).await;
    let parent = project(&owner).await;
    let mut calendars = Vec::new();
    for (revision, retire) in [(FIRST, false), (SECOND, true)] {
        let (field, _) = create_item(
            &owner,
            &format!("{parent}/fields"),
            revision,
            json!({"title":format!("Cycle {retire}"),"type":"iteration"}),
        )
        .await;
        let calendar = format!("{field}/iterations");
        let path = format!("{calendar}/schedule");
        calendars.push((calendar.clone(), retire));
        let saved = owner
            .write(
                "POST",
                &calendar,
                Some(FIRST),
                json!({"firstDate":"2000-01-01","durationDays":1,"count":1}),
            )
            .await;
        assert_eq!(saved.status, StatusCode::CREATED);
        assert_eq!(
            owner
                .write("PUT", &path, Some(SECOND), cadence())
                .await
                .status,
            StatusCode::OK
        );
        if retire {
            assert_eq!(
                owner
                    .write("DELETE", &field, Some(THIRD), json!({"taskCount":0}))
                    .await
                    .status,
                StatusCode::NO_CONTENT
            );
            preview_after(&device, "retiring an iteration calendar").await;
        } else {
            assert_eq!(
                owner
                    .write("PUT", &path, Some(THIRD), json!({"schedule":null}))
                    .await
                    .status,
                StatusCode::OK
            );
        }
    }
    device.sync().await.unwrap();
    device.maintain().await.unwrap();
    for (calendar, retired) in calendars {
        let reply = owner.get(&calendar).await;
        if retired {
            assert_eq!(reply.status, StatusCode::NOT_FOUND);
        } else {
            assert_eq!(reply.body["total"], 1);
        }
    }
}
