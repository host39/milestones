use jiff::civil::date;
use milestones_core::{
    DomainResult, FieldChange, FieldPatch, FieldType, FieldValue, NewField, PaginationOptions,
    ProjectField, ViewChange, ViewFilter, ViewPatch, WorkParent,
};
use uuid::Uuid;

use crate::{Plan, Store};

fn saved(source: impl Into<String>) -> ViewChange {
    ViewChange::update(ViewPatch {
        filter: Some(source.into()),
        ..ViewPatch::default()
    })
}

impl Store {
    pub(super) async fn make_field(
        &self,
        project: Uuid,
        kind: FieldType,
    ) -> DomainResult<ProjectField> {
        let current = self.projects.get(self.owner, project).await?;
        self.fields
            .create(
                self.edit(project, current.record().revision()),
                NewField {
                    title: "Points".into(),
                    field_type: kind,
                    unit: None,
                    order: None,
                },
            )
            .await
    }

    pub(super) async fn number_filters(&self) -> DomainResult<()> {
        let plan = self.plan().await?;
        let field = self.make_field(plan.project, FieldType::Number).await?;
        for (task, value) in [(plan.a, -3.25), (plan.b, 0.0)] {
            self.fields
                .set_value(
                    plan.project,
                    field.id(),
                    field.record().revision(),
                    self.edit(task, 1),
                    Some(&FieldValue::Number(value)),
                )
                .await?;
        }
        let clause = format!("number.{}", field.id());
        let active = format!("-{}:<0,>2", clause.to_ascii_uppercase());
        self.views
            .change(plan.project, self.edit(plan.table, 1), saved(&active))
            .await?;
        self.assert_number_pages(plan, &clause).await?;
        self.assert_number_scope(plan).await?;
        self.assert_number_field_lifecycle(plan, field).await?;
        self.number_delete_race().await
    }

    async fn assert_number_pages(&self, plan: Plan, clause: &str) -> DomainResult<()> {
        let Plan {
            project,
            table,
            a,
            b,
            c,
            ..
        } = plan;
        assert_eq!(
            self.siblings(WorkParent::Project(project), &format!("{clause}:>=0"), 0)
                .await?,
            (1, vec![b])
        );
        let (_, saved_page) = self
            .views
            .tasks(
                self.owner,
                project,
                table,
                ViewFilter::Saved {
                    today: date(2028, 2, 29),
                    account: Uuid::nil(),
                },
                PaginationOptions {
                    limit: 1,
                    offset: 1,
                },
            )
            .await?;
        assert_eq!((saved_page.total, saved_page.items[0].id()), (2, c));
        assert_eq!(
            self.filtered(plan, &format!("{clause}:<-3,0"), 100, 0)
                .await?,
            (2, vec![a, b])
        );
        assert_eq!(
            self.filtered(plan, &format!("{clause}:>=0"), 100, 0)
                .await?,
            (1, vec![b])
        );
        assert_eq!(
            self.filtered(plan, &format!("{clause}:>0"), 100, 0).await?,
            (0, vec![])
        );
        assert_eq!(
            self.filtered(plan, &format!("-{clause}:<0,>2"), 1, 2)
                .await?,
            (2, vec![])
        );
        Ok(())
    }

    async fn assert_number_scope(&self, plan: Plan) -> DomainResult<()> {
        let foreign = self.plan().await?;
        let outside = self.make_field(foreign.project, FieldType::Number).await?;
        let wrong = self.make_field(plan.project, FieldType::Text).await?;
        for field in [outside.id(), wrong.id(), Uuid::now_v7()] {
            let query = format!("number.{field}:0");
            assert_eq!(
                self.siblings(WorkParent::Project(plan.project), &query, 0)
                    .await
                    .unwrap_err()
                    .code(),
                "VALIDATION_ERROR"
            );
            let error = self
                .views
                .change(plan.project, self.edit(plan.table, 2), saved(&query))
                .await
                .unwrap_err();
            assert_eq!(error.code(), "VALIDATION_ERROR");
            let filter = ViewFilter::parse(Some(&query), date(2028, 2, 29), Uuid::nil())?;
            let error = self
                .views
                .tasks(
                    self.owner,
                    plan.project,
                    plan.table,
                    filter,
                    PaginationOptions::default(),
                )
                .await
                .unwrap_err();
            assert_eq!(error.code(), "VALIDATION_ERROR");
        }
        Ok(())
    }

    async fn assert_number_field_lifecycle(
        &self,
        plan: Plan,
        field: ProjectField,
    ) -> DomainResult<()> {
        let id = field.id();
        let renamed = self
            .fields
            .change(
                plan.project,
                self.edit(id, 1),
                FieldChange::Update(FieldPatch {
                    title: Some("Effort".into()),
                    ..FieldPatch::default()
                }),
            )
            .await?;
        assert_eq!(renamed.record().revision(), 2);
        assert_eq!(
            self.ordered(plan.project, plan.table, 2).await?,
            [plan.b, plan.c]
        );
        assert_eq!(
            self.fields
                .change(
                    plan.project,
                    self.edit(id, 2),
                    FieldChange::Delete { task_count: 2 }
                )
                .await
                .unwrap_err()
                .code(),
            "FIELD_IN_USE"
        );
        // A matching needle inside a quoted label is not a Number reference.
        self.views
            .change(
                plan.project,
                self.edit(plan.table, 2),
                saved(format!("label:\"number.{id}:3\"")),
            )
            .await?;
        self.fields
            .change(
                plan.project,
                self.edit(id, 2),
                FieldChange::Delete { task_count: 2 },
            )
            .await?;
        let query = format!("number.{id}:0");
        assert_eq!(
            self.siblings(WorkParent::Project(plan.project), &query, 0)
                .await
                .unwrap_err()
                .code(),
            "VALIDATION_ERROR"
        );
        assert_eq!(
            self.views
                .change(plan.project, self.edit(plan.table, 3), saved(query))
                .await
                .unwrap_err()
                .code(),
            "VALIDATION_ERROR"
        );
        Ok(())
    }

    async fn number_delete_race(&self) -> DomainResult<()> {
        let plan = self.plan().await?;
        let field = self.make_field(plan.project, FieldType::Number).await?;
        let (save, delete) = tokio::join!(
            self.views.change(
                plan.project,
                self.edit(plan.table, 1),
                saved(format!("number.{}:0", field.id()))
            ),
            self.fields.change(
                plan.project,
                self.edit(field.id(), 1),
                FieldChange::Delete { task_count: 0 }
            ),
        );
        match (save, delete) {
            (Ok(_), Err(error)) => assert_eq!(error.code(), "FIELD_IN_USE"),
            (Err(error), Ok(_)) => assert_eq!(error.code(), "VALIDATION_ERROR"),
            _ => panic!("only one writer may win"),
        }
        Ok(())
    }
}
