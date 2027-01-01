//! A restored installation changes all space histories, including each recipient's private one.

use super::*;

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn file_staging_requires_the_current_private_history(pool: DbPool) {
    let (folder, storage) = storage(&pool).await;
    let (router, user, _) = raw_sessions_with_storage(pool.clone(), Some((storage, 1 << 20))).await;
    let owner = Device::new(&router, &user).await;
    let path = format!("{SEALED}/spaces/{}/files", owner.account);
    let observed = owner.observed(&path).await;
    let bytes = seal_file(&Keys::generate(&mut OsRandom), ID, SECRET.as_bytes());
    assert_eq!(
        send_file(&owner.client, &path, &bytes).await.status,
        StatusCode::BAD_REQUEST
    );
    owner.upload(&observed, &bytes).await;
    sqlx::query("UPDATE sealed_spaces SET previous_history=history, history=gen_random_uuid(), restore_seq=seq")
        .execute(&pool).await.expect("restore");
    let before = files(&folder);
    conflict(
        &send_file(&owner.client, &observed, &bytes).await,
        "SEALED_HISTORY_CHANGED",
    );
    assert_eq!(
        send_file(
            &owner.client,
            &format!("{SEALED}/plain-files"),
            SECRET.as_bytes()
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(files(&folder), before);
    std::fs::remove_dir_all(folder).expect("clean up");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn stale_membership_actions_leave_the_restored_invitation_untouched(pool: DbPool) {
    let (router, user, root) = raw_sessions(pool.clone()).await;
    let mut owner = Device::new(&router, &user).await;
    let recipient = Device::new(&router, &root).await;
    let space = Uuid::now_v7().to_string();
    owner.place_group(&space, "project").await;
    owner.invite_guest(&space, &recipient, None).await;
    let path = format!("{SEALED}/spaces/{space}");
    let role = owner
        .observed(&format!("{path}/members/{}", recipient.account))
        .await;
    let leave = recipient
        .observed(&format!("{path}/members/{}", recipient.account))
        .await;
    let answer = recipient.observed(&format!("{path}/invitation")).await;
    let listed = owner.spaces().await;
    let observed = listed["spaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == space)
        .expect("project");
    let stale_sharing = [
        owner
            .sharing_body(
                json!({"invited":[invitation(&space, &recipient.account, None)]}),
                None,
            )
            .await,
        owner
            .sharing_body(
                json!({"removed":[{"spaceId":space,"accountId":recipient.account}]}),
                None,
            )
            .await,
        owner
            .sharing_body(
                json!({"ended":[{"id":space,"history":observed["history"],"seq":observed["seq"]}]}),
                None,
            )
            .await,
    ];

    sqlx::query("UPDATE sealed_spaces SET previous_history=history, history=gen_random_uuid(), restore_seq=seq")
        .execute(&pool).await.expect("restore");
    for sharing in stale_sharing {
        let reply = owner
            .client
            .write("POST", &format!("{SEALED}/changes"), None, sharing)
            .await;
        conflict(&reply, "SEALED_HISTORY_CHANGED");
    }
    for (actor, method, url, body) in [
        (&owner, "PATCH", &role, json!({"role":"editor"})),
        (&recipient, "DELETE", &leave, Value::Null),
        (&recipient, "POST", &answer, Value::Null),
        (&recipient, "DELETE", &answer, Value::Null),
    ] {
        conflict(
            &actor.client.write(method, url, None, body).await,
            "SEALED_HISTORY_CHANGED",
        );
    }
    let open = recipient.client.get(&format!("{SEALED}/invitations")).await;
    assert_eq!(open.body["total"], 1);
    assert_eq!(open.body["items"][0]["role"], "viewer");
    let fresh = recipient.observed(&format!("{path}/invitation")).await;
    done(
        &recipient
            .client
            .write("POST", &fresh, None, Value::Null)
            .await,
    );
    let fresh = owner
        .observed(&format!("{path}/members/{}", recipient.account))
        .await;
    done(
        &owner
            .client
            .write("PATCH", &fresh, None, json!({"role":"editor"}))
            .await,
    );
    let leave = recipient
        .observed(&format!("{path}/members/{}", recipient.account))
        .await;
    done(
        &recipient
            .client
            .write("DELETE", &leave, None, Value::Null)
            .await,
    );
}
