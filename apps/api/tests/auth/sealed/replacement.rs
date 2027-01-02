use crate::sealed::{
    DbPool, Device, Operation, People, SEALED, StatusCode, Uuid, Value, conflict, failure, json,
    open, placement, raw_sessions, seal,
};

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_replacement_cannot_keep_a_shared_group_without_removing_access(pool: DbPool) {
    let (router, first, second) = raw_sessions(pool).await;
    let mut owner = Device::new(&router, &first).await;
    let guest = Device::new(&router, &second).await;
    let goal = Uuid::now_v7().to_string();
    owner.place_group(&goal, "goal").await;
    let group = owner.invite_guest(&goal, &guest, None).await;
    let before = owner.spaces().await;
    let invitations = guest
        .client
        .get(&format!("{SEALED}/invitations"))
        .await
        .body;
    assert_eq!(invitations["total"], 1);
    let preview = owner.client.get(&format!("{SEALED}/backup-position")).await;
    assert_eq!(preview.status, StatusCode::OK);
    let history = json!(Uuid::now_v7());
    let mut request = owner
        .sharing_body(
            json!({
                "spaces": [placement(&goal, "goal", None, history.clone())],
            }),
            None,
        )
        .await;
    request["archive"] = json!("replace");
    request["replacement"] = preview.body["data"].clone();
    request["changes"] = json!([{
        "spaceId": goal, "history": history, "kind": "goal", "id": goal, "version": 1,
        "content": seal(group.keys(), &goal, "goal", &goal, 1, &json!({"title": "Private restore"})),
    }]);
    let refused = owner
        .client
        .write("POST", &format!("{SEALED}/restore"), None, request)
        .await;
    failure(
        &refused,
        StatusCode::UNPROCESSABLE_ENTITY,
        "BACKUP_REPLACE_CONFLICT",
    );
    assert_eq!(owner.spaces().await, before);
    assert_eq!(
        guest
            .client
            .get(&format!("{SEALED}/invitations"))
            .await
            .body,
        invitations
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_replacement_checks_each_space_then_creates_private_spaces(pool: DbPool) {
    let (router, first, _) = raw_sessions(pool).await;
    let mut owner = Device::new(&router, &first).await;
    let goal = Uuid::now_v7().to_string();
    let another = Uuid::now_v7().to_string();
    let project = Uuid::now_v7().to_string();
    let targets = [
        (&goal, "goal", None, json!({"title":"Garden"})),
        (&another, "goal", None, json!({"title":"Orchard"})),
        (
            &project,
            "project",
            Some(goal.as_str()),
            json!({"title":"Beds","goalId":goal}),
        ),
    ];
    let operations = targets
        .iter()
        .map(|(id, _, parent, _)| Operation::Create {
            group: id.to_string(),
            parent: parent.map(str::to_owned),
        })
        .collect::<Vec<_>>();
    let plan = owner.plan_sharing(&operations, &People::new()).await;
    let mut spaces = Vec::new();
    let mut records = Vec::new();
    for (id, kind, parent, content) in &targets {
        let history = json!(Uuid::now_v7());
        let key = plan.group(id).expect("planned group").keys();
        spaces.push(placement(id, kind, *parent, history.clone()));
        records.push(json!({
            "spaceId":id,"history":history,"expectedSeq":0,"kind":kind,"id":id,"version":1,
            "content":seal(key,id,kind,id,1,content),
        }));
    }

    let before = owner.spaces().await;
    let preview = owner.client.get(&format!("{SEALED}/backup-position")).await;
    assert_eq!(preview.status, StatusCode::OK, "{}", preview.body);
    let group_path = "/api/auth/sharing/groups";
    let groups = owner.client.get(group_path).await.body;
    let mut request = owner
        .sharing_body(json!({"spaces":spaces}), Some(&plan))
        .await;
    request["archive"] = json!("replace");
    request["replacement"] = preview.body["data"].clone();
    request["changes"] = json!(records);
    let path = format!("{SEALED}/restore");

    check_invalid(&owner, &path, &request).await;
    let mut wrong_key = request.clone();
    wrong_key["changes"][0]["content"] =
        json!(seal(&owner.keys, &goal, "goal", &goal, 1, &targets[0].3));
    conflict(
        &owner.client.write("POST", &path, None, wrong_key).await,
        "ENCRYPTION_KEY_REPLACED",
    );
    let mut stale = request.clone();
    stale["sharing"]["accountHistory"] = json!(Uuid::now_v7());
    conflict(
        &owner.client.write("POST", &path, None, stale).await,
        "SEALED_HISTORY_CHANGED",
    );
    let mut group_missing = request.clone();
    group_missing["sharing"]
        .as_object_mut()
        .unwrap()
        .remove("groups");
    failure(
        &owner.client.write("POST", &path, None, group_missing).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );

    assert_eq!(owner.spaces().await, before);
    assert_eq!(owner.client.get(group_path).await.body, groups);
    let saved = owner.client.write("POST", &path, None, request).await;
    owner.apply_sharing(*plan, &saved);
    for (id, _, _, content) in &targets {
        let group = owner.ring.group(id).expect("restored group");
        let records = owner.records(id).await;
        assert_eq!(records.len(), 1);
        assert_eq!(open(group.keys(), id, &records[0]).as_ref(), Some(content));
    }
}

async fn check_invalid(owner: &Device<'_>, path: &str, request: &Value) {
    let mut duplicate = request.clone();
    duplicate["sharing"]["spaces"][1] = request["sharing"]["spaces"][0].clone();
    let mut bad_parent = request.clone();
    bad_parent["sharing"]["spaces"][2]["target"]["goalId"] = json!(Uuid::now_v7());
    let mut bad_position = request.clone();
    bad_position["changes"][0]["expectedSeq"] = json!(1);
    bad_position["changes"][0]["kind"] = json!("comment");
    conflict(
        &owner.client.write("POST", path, None, bad_position).await,
        "SEALED_CONFLICT",
    );
    let mut changed_audience = request.clone();
    changed_audience["sharing"]["removed"] =
        json!([{"spaceId": Uuid::now_v7(), "accountId": Uuid::now_v7()}]);
    for invalid in [duplicate, bad_parent, changed_audience] {
        let refused = owner.client.write("POST", path, None, invalid).await;
        failure(&refused, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    }
}
