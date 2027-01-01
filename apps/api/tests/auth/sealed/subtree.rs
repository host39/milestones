use milestones_contracts::sealed::{SavedRecordsDto, SpacePositionDto};
use rsauth::vault::{HeldGroup, Plan};

use crate::sealed::{
    Access, Caller, DbPool, Device, Operation, OsRandom, People, Planned, Reply, SEALED,
    StatusCode, Uuid, Value, done, failure, json, open, page_records, raw_sessions, record_page,
    restore_body, saved_change, seal,
};

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_share_saves_groups_people_and_records_together(pool: DbPool) {
    check_subtree_share(pool, "changes", 0).await;
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn the_restore_route_takes_sharing(pool: DbPool) {
    check_subtree_share(pool, "restore", 1_498).await;
}

struct Subtree {
    goal: SpacePositionDto,
    project: SpacePositionDto,
    goal_content: Value,
    project_content: Value,
    work_count: usize,
}

impl Subtree {
    fn new(work_count: usize) -> Self {
        let goal_id = Uuid::now_v7();
        Self {
            goal: SpacePositionDto {
                id: goal_id,
                history: Uuid::now_v7(),
                seq: 1,
            },
            project: SpacePositionDto {
                id: Uuid::now_v7(),
                history: Uuid::now_v7(),
                seq: i64::try_from(work_count + 1).unwrap(),
            },
            goal_content: json!({"title": "Garden"}),
            project_content: json!({"title": "Beds", "goalId": goal_id}),
            work_count,
        }
    }
}

async fn check_subtree_share(pool: DbPool, route: &str, work_count: usize) {
    let (router, first, second) = raw_sessions(pool.clone()).await;
    let owner = Device::new(&router, &first).await;
    let mut guest = Device::new(&router, &second).await;
    let subtree = Subtree::new(work_count);
    let path = format!("{SEALED}/{route}");
    let mut body = share_request(&owner, &guest, &subtree).await;
    let title = body["sharing"]["invited"][0]["title"].clone();
    let restore = route == "restore";
    if restore {
        check_replacement_refused(&owner, &guest, &path, &body).await;
        stage_archive_merge(&owner, &guest, &path, &mut body).await;
    }
    let saved = owner.client.write("POST", &path, None, body).await;
    check_receipt(&saved, &subtree, if restore { 3 } else { 2 });
    if restore {
        check_merged_archive(&pool, &owner).await;
    }
    join_and_read(&owner, &mut guest, &subtree, &title).await;
}

async fn plan_sharing(
    owner: &Device<'_>,
    guest: &Device<'_>,
    goal: &str,
    project: &str,
) -> Box<Plan> {
    let mut trust = owner.trust.clone();
    let recipient = guest.identity.public();
    trust
        .accept(&guest.account, &recipient, true)
        .expect("confirmed test recipient");
    let people = People::from([(guest.account.clone(), Some(recipient))]);
    let caller = Caller {
        identity: &owner.identity,
        keys: &owner.keys,
        access: Access::EndToEnd,
    };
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
                    group: goal.to_owned(),
                    parent: None,
                },
                Operation::Create {
                    group: project.to_owned(),
                    parent: Some(goal.to_owned()),
                },
                Operation::Share {
                    group: goal.to_owned(),
                    people: vec![guest.account.clone()],
                    inside: vec![project.to_owned()],
                },
            ],
            &people,
        )
        .expect("sharing plan")
    else {
        panic!("expected one plan for the entire subtree");
    };
    plan
}

async fn share_request(owner: &Device<'_>, guest: &Device<'_>, subtree: &Subtree) -> Value {
    let SpacePositionDto {
        id: goal_id,
        history: goal_history,
        ..
    } = subtree.goal;
    let SpacePositionDto {
        id: project_id,
        history: project_history,
        ..
    } = subtree.project;
    let goal = goal_id.to_string();
    let project = project_id.to_string();
    let plan = plan_sharing(owner, guest, &goal, &project).await;
    let goal_key = plan.group(&goal).expect("planned goal key").keys();
    let project_key = plan.group(&project).expect("planned project key").keys();
    let title = seal(goal_key, &goal, "invitation", &goal, 1, &json!("Garden"));
    let mut changes = vec![
        json!({"spaceId": goal_id, "history": goal_history, "kind": "goal", "id": goal_id, "version": 1,
               "content": seal(goal_key, &goal, "goal", &goal, 1, &subtree.goal_content)}),
        json!({"spaceId": project_id, "history": project_history, "kind": "project", "id": project_id, "version": 1,
               "content": seal(project_key, &project, "project", &project, 1, &subtree.project_content)}),
    ];
    changes.extend((0..subtree.work_count).map(|index| {
        let id = Uuid::now_v7().to_string();
        let content = json!({"title": format!("Task {index}"), "projectId": project_id});
        json!({"spaceId": project_id, "history": project_history, "kind": "work", "id": id, "version": 1,
               "content": seal(project_key, &project, "work", &id, 1, &content)})
    }));
    json!({
        "sharing": {
            "accountHistory": owner.history().await,
            "groups": plan.request(),
            "spaces": [
                {"target": {"kind": "goal", "id": goal_id}, "history": goal_history},
                {"target": {"kind": "project", "id": project_id, "goalId": goal_id}, "history": project_history},
            ],
            "invited": [{
                "spaceId": goal_id, "accountId": guest.account,
                "role": "viewer", "invitedAs": "root", "title": title,
            }],
        },
        "changes": changes,
    })
}

async fn check_replacement_refused(
    owner: &Device<'_>,
    guest: &Device<'_>,
    path: &str,
    body: &Value,
) {
    let preview = owner.client.get(&format!("{SEALED}/backup-position")).await;
    assert_eq!(preview.status, StatusCode::OK, "{}", preview.body);
    let mut replace = body.clone();
    replace["archive"] = json!("replace");
    replace["replacement"] = preview.body["data"].clone();
    let rejected = owner.client.write("POST", path, None, replace).await;
    failure(&rejected, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    let invited = guest.client.get(&format!("{SEALED}/invitations")).await;
    assert_eq!(invited.body["total"], 0);
}

async fn stage_archive_merge(owner: &Device<'_>, guest: &Device<'_>, path: &str, body: &mut Value) {
    let source = restore_body(guest, "Guest's goal").await;
    let source_id = source["changes"][0]["id"].clone();
    saved_change(&guest.client.write("POST", path, None, source).await);
    let imported = restore_body(owner, "Imported goal").await;
    let destination = imported["changes"][0]["id"].clone();
    body["changes"]
        .as_array_mut()
        .unwrap()
        .push(imported["changes"][0].clone());
    body["archive"] = json!("merge");
    body["transfer"] = json!({"sources": [Uuid::now_v7()], "destinations": [destination]});

    let stale = owner.client.write("POST", path, None, body.clone()).await;
    failure(&stale, StatusCode::UNPROCESSABLE_ENTITY, "BACKUP_CONFLICT");
    assert_eq!(
        guest
            .client
            .get(&format!("{SEALED}/invitations"))
            .await
            .body["total"],
        0
    );
    assert!(owner.records(&owner.account).await.is_empty());

    body["transfer"]["sources"] = json!([source_id]);
}

fn check_receipt(saved: &Reply, subtree: &Subtree, count: usize) {
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    let receipt: SavedRecordsDto =
        serde_json::from_value(saved.body["data"].clone()).expect("sharing receipt");
    assert!(receipt.groups.expect("group changes saved").position > 0);
    assert_eq!(receipt.spaces.len(), count);
    assert!(receipt.spaces.contains(&subtree.goal));
    assert!(receipt.spaces.contains(&subtree.project));
}

async fn check_merged_archive(pool: &DbPool, owner: &Device<'_>) {
    let audit: Vec<String> = sqlx::query_scalar(
        "SELECT outcome FROM security_audit WHERE actor_id = $1 AND event_type = 'backup.restore' ORDER BY outcome",
    )
    .bind(Uuid::parse_str(&owner.account).unwrap())
    .fetch_all(pool)
    .await
    .expect("archive audit");
    assert_eq!(audit, ["failed", "succeeded"]);
    let imported = owner.records(&owner.account).await;
    assert_eq!(imported.len(), 1);
    assert_eq!(
        open(&owner.keys, &owner.account, &imported[0]),
        Some(json!({"title": "Imported goal"}))
    );
}

async fn join_and_read(
    owner: &Device<'_>,
    guest: &mut Device<'_>,
    subtree: &Subtree,
    title: &Value,
) {
    let goal = subtree.goal.id.to_string();
    let project = subtree.project.id.to_string();
    let positions = json!({"spaces": [
        {"id": subtree.goal.id, "after": 0},
        {"id": subtree.project.id, "after": 0},
    ]});
    let path = format!("{SEALED}/records");
    accept_invitation(guest, &goal, title, &path, &positions).await;

    let records = guest.client.write("POST", &path, None, positions).await;
    assert_eq!(records.status, StatusCode::OK, "{}", records.body);
    assert_eq!(records.body["total"], 2);
    let owner_key = owner.identity.public();
    let opened_goal = guest.group(&goal, &owner.account, &owner_key).await;
    let opened_project = guest.group(&project, &owner.account, &owner_key).await;
    assert_eq!(opened_project.parent(), Some(goal.as_str()));
    check_guest_pages(guest, subtree, &records.body, &opened_goal, &opened_project).await;
}

async fn accept_invitation(
    guest: &Device<'_>,
    goal: &str,
    title: &Value,
    records_path: &str,
    positions: &Value,
) {
    let invitations = guest.client.get(&format!("{SEALED}/invitations")).await;
    assert_eq!(invitations.status, StatusCode::OK, "{}", invitations.body);
    assert_eq!(invitations.body["total"], 1);
    let invitation = &invitations.body["items"][0];
    assert_eq!(invitation["spaceId"], goal);
    assert_eq!(invitation["role"], "viewer");
    assert_eq!(&invitation["title"], title);

    let pending = guest
        .client
        .write("POST", records_path, None, positions.clone())
        .await;
    assert_eq!(pending.status, StatusCode::OK, "{}", pending.body);
    assert_eq!(pending.body["items"], json!([]));

    let joined = guest
        .observed(&format!("{SEALED}/spaces/{goal}/invitation"))
        .await;
    done(&guest.client.write("POST", &joined, None, Value::Null).await);
}

async fn check_guest_pages(
    guest: &Device<'_>,
    subtree: &Subtree,
    body: &Value,
    opened_goal: &HeldGroup,
    opened_project: &HeldGroup,
) {
    let goal = subtree.goal.id.to_string();
    let project = subtree.project.id.to_string();
    let first_project_page = (subtree.work_count + 1).min(999);
    for (index, (space, key, content, count)) in [
        (&goal, opened_goal.keys(), &subtree.goal_content, 1),
        (
            &project,
            opened_project.keys(),
            &subtree.project_content,
            first_project_page,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let page = &body["items"][index];
        assert_eq!(page["spaceId"], *space);
        let rows = page["records"].as_array().expect("space records");
        assert_eq!(rows.len(), count);
        assert_eq!(rows[0]["seq"], 1);
        assert_eq!(open(key, space, &rows[0]), Some(content.clone()));
    }
    if subtree.work_count == 0 {
        return;
    }
    let last_page = record_page(
        &guest.client,
        &project,
        i64::try_from(first_project_page).unwrap(),
    )
    .await;
    assert_eq!(last_page.status, StatusCode::OK, "{}", last_page.body);
    let rows = page_records(&last_page.body);
    assert_eq!(rows.len(), subtree.work_count + 1 - first_project_page);
    let last = rows.last().expect("last project record");
    assert_eq!(last["seq"], subtree.project.seq);
    assert_eq!(
        open(opened_project.keys(), &project, last),
        Some(
            json!({"title": format!("Task {}", subtree.work_count - 1), "projectId": subtree.project.id})
        )
    );
}
