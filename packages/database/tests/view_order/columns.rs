use jiff::civil::date;
use milestones_core::{
    ColumnLane, ColumnValue, DomainResult, Edit, FieldType, FieldValue, IterationBatch, NewField,
    OptionInput, PaginationOptions, ProjectPatch, TaskMove, ViewChange, ViewPatch, WorkParent,
    WorkScope,
};
use uuid::Uuid;

use crate::{Plan, Store, movement};

fn lane(field_id: Uuid, value: Option<ColumnValue>) -> ColumnLane {
    ColumnLane { field_id, value }
}

impl Store {
    async fn select_column(&self, plan: Plan, kind: FieldType) -> DomainResult<Uuid> {
        let project = self.projects.get(self.owner, plan.project).await?;
        let field = self
            .fields
            .create(
                self.edit(plan.project, project.record().revision()),
                NewField {
                    title: "Columns".into(),
                    field_type: kind,
                    unit: None,
                    order: None,
                },
            )
            .await?;
        self.views
            .change(
                plan.project,
                self.edit(plan.board, 1),
                ViewChange::Update(ViewPatch {
                    board_column_field_id: Some(Some(field.id())),
                    ..ViewPatch::default()
                }),
            )
            .await?;
        Ok(field.id())
    }

    pub(super) async fn column_moves(&self) -> DomainResult<()> {
        let plan = self.plan().await?;
        let field = self.select_column(plan, FieldType::SingleSelect).await?;
        let (_, options) = self
            .fields
            .replace_options(
                plan.project,
                self.edit(field, 1),
                vec![OptionInput {
                    id: None,
                    name: "Next".into(),
                    color: [0, 0, 0],
                    description: String::new(),
                }],
            )
            .await?;
        let option = options[0].id;
        self.fields
            .set_value(
                plan.project,
                field,
                self.edit(plan.b, 1),
                Some(&FieldValue::SingleSelect(option)),
            )
            .await?;
        let destination = lane(field, Some(ColumnValue::Option(option)));
        self.invalid_column_moves(plan, destination).await?;
        self.check_column_order(plan, destination, option).await?;
        self.iteration_move().await
    }

    async fn invalid_column_moves(&self, plan: Plan, destination: ColumnLane) -> DomainResult<()> {
        let edit = self.edit(plan.board, 2);
        let cursor = self.changes.cursor(self.owner).await?;
        for (change, position, column, code) in [
            (
                self.edit(plan.board, 1),
                movement(plan.a, None, Some(plan.b)),
                destination,
                "STALE_REVISION",
            ),
            (
                Edit {
                    owner: self.other,
                    ..edit
                },
                movement(plan.a, None, Some(plan.b)),
                destination,
                "ENTITY_NOT_FOUND",
            ),
            (
                edit,
                movement(plan.a, None, Some(plan.c)),
                destination,
                "STALE_REVISION",
            ),
            (
                edit,
                movement(plan.a, None, Some(plan.b)),
                lane(plan.table, destination.value),
                "STALE_REVISION",
            ),
            (
                edit,
                movement(plan.a, None, None),
                lane(
                    destination.field_id,
                    Some(ColumnValue::Option(Uuid::now_v7())),
                ),
                "ENTITY_NOT_FOUND",
            ),
        ] {
            assert_eq!(
                self.views
                    .move_column(plan.project, change, position, column)
                    .await
                    .unwrap_err()
                    .code(),
                code
            );
        }
        assert_eq!(self.changes.cursor(self.owner).await?, cursor);
        assert_eq!(
            self.ordered(plan.project, plan.board, 2).await?,
            [plan.a, plan.b, plan.c]
        );
        assert_eq!(
            self.fields
                .value(self.owner, plan.project, plan.a, destination.field_id)
                .await?,
            (1, None)
        );
        Ok(())
    }

    async fn check_column_order(
        &self,
        plan: Plan,
        destination: ColumnLane,
        option: Uuid,
    ) -> DomainResult<()> {
        let cursor = self.changes.cursor(self.owner).await?;
        let moved = self
            .views
            .move_column(
                plan.project,
                self.edit(plan.board, 2),
                movement(plan.a, None, Some(plan.b)),
                destination,
            )
            .await?;
        assert_eq!(moved.record().revision(), 3);
        assert_eq!(self.changes.cursor(self.owner).await?, cursor + 2);
        assert_eq!(
            self.fields
                .value(self.owner, plan.project, plan.a, destination.field_id)
                .await?,
            (2, Some(FieldValue::SingleSelect(option)))
        );
        let history = self
            .work
            .activity(
                self.owner,
                WorkScope {
                    parent: WorkParent::Project(plan.project),
                    item_id: plan.a,
                },
                PaginationOptions::default(),
            )
            .await?;
        assert_eq!(
            history.items.last().expect("column change").changed_fields,
            ["customFields"]
        );

        let after = TaskMove {
            task_revision: 2,
            ..movement(plan.a, Some(plan.b), None)
        };
        let reordered = self
            .views
            .move_column(plan.project, self.edit(plan.board, 3), after, destination)
            .await?;
        assert_eq!(reordered.record().revision(), 4);
        assert_eq!(
            self.ordered(plan.project, plan.board, 4).await?,
            [plan.b, plan.a, plan.c]
        );
        assert_eq!(self.changes.cursor(self.owner).await?, cursor + 3);
        assert_eq!(
            self.views
                .move_column(plan.project, self.edit(plan.board, 4), after, destination)
                .await?,
            reordered
        );
        assert_eq!(self.changes.cursor(self.owner).await?, cursor + 3);
        self.clear_column(plan, destination.field_id).await
    }

    async fn clear_column(&self, plan: Plan, field: Uuid) -> DomainResult<()> {
        let clear = TaskMove {
            task_revision: 2,
            ..movement(plan.a, None, Some(plan.c))
        };
        self.views
            .move_column(
                plan.project,
                self.edit(plan.board, 4),
                clear,
                lane(field, None),
            )
            .await?;
        assert_eq!(
            self.fields
                .value(self.owner, plan.project, plan.a, field)
                .await?,
            (3, None)
        );
        Ok(())
    }

    pub(super) async fn iteration_board(&self) -> DomainResult<(Plan, Uuid, Uuid)> {
        let plan = self.plan().await?;
        let field = self.select_column(plan, FieldType::Iteration).await?;
        let (_, cycles) = self
            .fields
            .append_iterations(
                plan.project,
                self.edit(field, 1),
                IterationBatch {
                    first_date: date(2028, 2, 29),
                    duration_days: 1,
                    count: 1,
                    break_days: 0,
                },
            )
            .await?;
        Ok((plan, field, cycles[0].id))
    }

    async fn iteration_move(&self) -> DomainResult<()> {
        let (plan, field, cycle) = self.iteration_board().await?;
        let target = movement(plan.a, None, None);
        let edit = self.edit(plan.board, 2);
        assert_eq!(
            self.views
                .move_column(
                    plan.project,
                    edit,
                    target,
                    lane(field, Some(ColumnValue::Option(cycle)))
                )
                .await
                .unwrap_err()
                .code(),
            "VALIDATION_ERROR"
        );
        let moved = self
            .views
            .move_column(
                plan.project,
                edit,
                target,
                lane(field, Some(ColumnValue::Iteration(cycle))),
            )
            .await?;
        assert_eq!(moved.record().revision(), 3);
        assert_eq!(
            self.fields
                .value(self.owner, plan.project, plan.a, field)
                .await?,
            (2, Some(FieldValue::Iteration(cycle)))
        );
        let project = self.projects.get(self.owner, plan.project).await?;
        self.projects
            .update(
                self.edit(plan.project, project.record().revision()),
                ProjectPatch {
                    archived: Some(true),
                    ..ProjectPatch::default()
                },
            )
            .await?;
        assert_eq!(
            self.views
                .move_column(
                    plan.project,
                    self.edit(plan.board, 3),
                    target,
                    lane(field, None)
                )
                .await
                .unwrap_err()
                .code(),
            "PROJECT_ARCHIVED"
        );
        Ok(())
    }
}
