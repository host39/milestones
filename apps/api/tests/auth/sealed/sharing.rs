use crate::sealed::{
    Access, Caller, DbPool, Device, Operation, OsRandom, People, Planned, SEALED, StatusCode, Uuid,
    Value, conflict, done, json, open, raw_sessions, seal,
};

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn sharing_commits_only_when_the_records_and_members_commit(pool: DbPool) {
    let (router, first, second) = raw_sessions(pool.clone()).await;
    let owner = Device::new(&router, &first).await;
    let mut guest = Device::new(&router, &second).await;
    let id = Uuid::now_v7().to_string();
    let history = Uuid::now_v7();
    let caller = Caller {
        identity: &owner.identity,
        keys: &owner.keys,
        access: Access::EndToEnd,
    };
    let mut trust = owner.trust.clone();
    let key = guest.identity.public();
    trust
        .accept(&guest.account, &key, true)
        .expect("known person");
    let people = People::from([(guest.account.clone(), Some(key))]);
    let revision = owner.client.get("/api/auth/sharing").await.body["data"]["revision"]
        .as_i64()
        .expect("sharing revision");
    let Planned::Ready(plan) = owner
        .ring
        .plan(
            &mut OsRandom,
            caller,
            (&trust, revision),
            &[
                Operation::Create {
                    group: id.clone(),
                    parent: None,
                },
                Operation::Share {
                    group: id.clone(),
                    people: vec![guest.account.clone()],
                    inside: Vec::new(),
                },
            ],
            &people,
        )
        .expect("sharing plan")
    else {
        panic!("expected a sharing change");
    };
    let key = plan.group(&id).expect("planned group key").keys();
    let example = json!({"title":"Atomic sharing"});
    let request = json!({
        "sharing": {
            "accountHistory": owner.history().await,
            "groups": plan.request(),
            "spaces": [{"target":{"kind":"goal","id":id},"history":history}],
            "invited":[{"spaceId":id,"accountId":guest.account,"role":"viewer","invitedAs":"guest"}],
        },
        "changes": [{
            "spaceId":id,"history":history,"expectedSeq":0,"kind":"goal","id":id,"version":1,
            "content":seal(key,&id,"goal",&id,1,&example),
        }],
    });
    let bypass = owner
        .client
        .write(
            "POST",
            "/api/auth/sharing/changes",
            None,
            json!(plan.request()),
        )
        .await;
    assert_eq!(bypass.status, StatusCode::NOT_FOUND);
    let groups = owner.client.get("/api/auth/sharing/groups").await.body;
    let spaces = owner.spaces().await;
    let guest_spaces = guest.spaces().await;
    let invitations = guest
        .client
        .get(&format!("{SEALED}/invitations"))
        .await
        .body;
    let group_id = id.parse::<Uuid>().expect("group ID");
    let mut stale = request.clone();
    stale["sharing"]["accountHistory"] = json!(Uuid::now_v7());
    let path = "/api/v1/sealed/changes";
    let mut wrong_version = request.clone();
    wrong_version["changes"][0]["version"] = json!(2);
    wrong_version["changes"][0]["content"] = json!(seal(key, &id, "goal", &id, 2, &example));

    for (request, code) in [
        (stale, "SEALED_HISTORY_CHANGED"),
        (wrong_version, "SEALED_CONFLICT"),
    ] {
        conflict(&owner.client.write("POST", path, None, request).await, code);
        assert_eq!(
            owner.client.get("/api/auth/sharing/groups").await.body,
            groups
        );
        assert_eq!(
            owner.client.get("/api/auth/sharing").await.body["data"]["revision"],
            revision
        );
        assert_eq!(owner.spaces().await, spaces);
        assert_eq!(guest.spaces().await, guest_spaces);
        assert_eq!(
            guest
                .client
                .get(&format!("{SEALED}/invitations"))
                .await
                .body,
            invitations
        );
        let absent: bool = sqlx::query_scalar(
            "SELECT NOT EXISTS (SELECT FROM sealed_spaces WHERE id = $1)
               AND NOT EXISTS (SELECT FROM sealed_records WHERE space_id = $1)
               AND NOT EXISTS (SELECT FROM sealed_members WHERE space_id = $1)
               AND NOT EXISTS (SELECT FROM record_reservations WHERE id = $1)",
        )
        .bind(group_id)
        .fetch_one(&pool)
        .await
        .expect("check transaction rollback");
        assert!(absent, "{code} left a partial sharing write");
    }

    let saved = owner.client.write("POST", path, None, request).await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    assert_eq!(saved.body["data"]["spaces"][0]["id"], id);
    let joined = guest
        .observed(&format!("{SEALED}/spaces/{id}/invitation"))
        .await;
    done(&guest.client.write("POST", &joined, None, Value::Null).await);
    let group = guest
        .group(&id, &owner.account, &owner.identity.public())
        .await;
    let records = guest.records(&id).await;
    assert_eq!(records.len(), 1);
    assert_eq!(open(group.keys(), &id, &records[0]), Some(example));
}
