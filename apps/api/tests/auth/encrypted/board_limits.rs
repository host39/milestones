use axum::http::StatusCode;
use milestones_client::{Call, Engine, Payload, Reply};
use milestones_database::DbPool;
use serde_json::{Value, json};

use crate::data;
use crate::encrypted::{Line, PROJECTS, ask, get, line, me, start};
use crate::resources::raw_sessions;

async fn remove(device: &Engine<Line>, path: &str, view: &str, field: &str) -> Reply {
    device
        .request(Call {
            method: "DELETE".to_owned(),
            path: path.to_owned(),
            headers: vec![
                ("if-match".to_owned(), format!("\"{view}\"")),
                ("x-field-revision".to_owned(), field.to_owned()),
            ],
            payload: Payload::Empty,
        })
        .await
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_fresh_device_removes_only_the_unavailable_limit_it_reviewed(pool: DbPool) {
    let (router, user, other) = raw_sessions(pool).await;
    let (first, keys) = start(&line(&router, &user, false), &user).await;
    let project = ask(&first, "POST", PROJECTS, "", json!({"title":"Beds"})).await;
    let root = format!("{PROJECTS}/{}", data(&project, "id"));
    let field = ask(
        &first,
        "POST",
        &format!("{root}/fields"),
        data(&project, "revision"),
        json!({"title":"Lane","type":"singleSelect"}),
    )
    .await;
    let options = format!("{root}/fields/{}/options", data(&field, "id"));
    let choices = ask(
        &first,
        "PUT",
        &options,
        "1",
        json!({
            "options":[{"name":"Review","color":[255,0,0],"description":""},
                       {"name":"Park","color":[0,0,0],"description":""},
                       {"name":"Later","color":[0,0,0],"description":""}]
        }),
    )
    .await;
    let choices = choices["data"]["options"].as_array().expect("options");
    let [retired, parked, active] = choices.as_slice() else {
        panic!("expected three options");
    };
    let views = format!("{root}/views");
    let board = get(&first, &views).await;
    let board = board["items"]
        .as_array()
        .expect("views")
        .iter()
        .find(|view| view["layout"] == "board")
        .expect("Board");
    let board = format!("{views}/{}", board["id"].as_str().expect("view ID"));
    ask(
        &first,
        "PATCH",
        &board,
        "1",
        json!({"boardColumnFieldId":data(&field, "id")}),
    )
    .await;

    let second = Engine::open(line(&router, &user, false), me(&user), keys.clone(), None)
        .await
        .expect("second device");
    ask(&first, "PUT", &options, "2", json!({"options":[active]})).await;
    let limits = format!("{board}/wip-limits");
    let limits_for = |choices: &[&Value]| {
        choices
            .iter()
            .map(|option| json!({"lane":{"kind":"singleSelect","id":option["id"]},"maxItems":2}))
            .collect::<Vec<_>>()
    };
    ask(
        &second,
        "PUT",
        &limits,
        "2",
        json!({"limits":limits_for(&[retired, parked, active])}),
    )
    .await;

    let fresh = Engine::open(line(&router, &user, false), me(&user), keys.clone(), None)
        .await
        .expect("fresh device");
    let original = get(&fresh, &limits).await;
    assert_eq!(original["total"], 3);
    let path = |option: &Value| format!("{limits}/options/{}", option["id"].as_str().unwrap());
    let (outsider, _) = start(&line(&router, &other, false), &other).await;
    for (device, option, view, field, status) in [
        (&fresh, retired, "2", "3", StatusCode::PRECONDITION_FAILED),
        (&fresh, retired, "3", "2", StatusCode::PRECONDITION_FAILED),
        (&fresh, active, "3", "3", StatusCode::UNPROCESSABLE_ENTITY),
        (&outsider, retired, "3", "3", StatusCode::NOT_FOUND),
    ] {
        assert_eq!(
            remove(device, &path(option), view, field).await.status,
            status.as_u16()
        );
        assert_eq!(get(&fresh, &limits).await, original);
    }

    let removed = remove(&fresh, &path(retired), "3", "3").await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT.as_u16());
    let reopened = Engine::open(line(&router, &user, false), me(&user), keys, None)
        .await
        .expect("another fresh device");
    let current = get(&reopened, &limits).await;
    let original = original["items"].as_array().unwrap();
    let remaining: Vec<_> = original
        .iter()
        .filter(|item| item["lane"]["id"] != retired["id"])
        .cloned()
        .collect();
    assert_eq!(current, json!({"items":remaining,"total":2}));
}
