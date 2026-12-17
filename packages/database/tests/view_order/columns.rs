use jiff::civil::date;
use milestones_core::{
    ColumnLane, ColumnValue, DomainResult, Edit, FieldType, FieldValue, IterationBatch, NewField,
    OptionInput, PaginationOptions, ProjectPatch, SortDirection, TaskMove, TaskSort, TaskSortField,
    TaskStatus, ViewChange, ViewFilter, ViewPatch, ViewSort, WorkParent, WorkPatch, WorkScope,
};
use uuid::Uuid;

use crate::{Plan, Store, movement};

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
        let (field_revision, options) = self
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
        let original = ColumnLane {
            field_id: field,
            field_revision,
            value: Some(ColumnValue::Option(option)),
        };
        let (field_revision, renamed) = self
            .fields
            .replace_options(
                plan.project,
                self.edit(field, field_revision),
                vec![OptionInput {
                    id: Some(option),
                    name: "Review".into(),
                    color: [0, 0, 0],
                    description: String::new(),
                }],
            )
            .await?;
        assert_eq!(renamed[0].id, option);
        let destination = ColumnLane {
            field_revision,
            ..original
        };
        self.invalid_column_moves(plan, original, destination)
            .await?;
        self.check_column_order(plan, destination, option).await?;
        self.iteration_move().await
    }

    pub(super) async fn board_read(&self) -> DomainResult<(Plan, Uuid, Uuid)> {
        let plan = self.plan().await?;
        self.reject_non_select_board_reads(plan).await?;
        let field = self.select_column(plan, FieldType::SingleSelect).await?;
        self.assert_unassigned_board(plan).await?;
        self.reject_foreign_board_reads(plan).await?;
        let (_, options) = self
            .fields
            .replace_options(
                plan.project,
                self.edit(field, 1),
                ["Review", "Later"]
                    .into_iter()
                    .map(|name| OptionInput {
                        id: None,
                        name: name.into(),
                        color: [0, 0, 0],
                        description: String::new(),
                    })
                    .collect(),
            )
            .await?;
        self.fields
            .set_value(
                plan.project,
                field,
                self.edit(plan.b, 1),
                Some(&FieldValue::SingleSelect(options[0].id)),
            )
            .await?;
        self.work
            .update(
                WorkParent::Project(plan.project),
                self.edit(plan.c, 1),
                WorkPatch {
                    status: Some(TaskStatus::Done),
                    ..WorkPatch::default()
                },
            )
            .await?;
        self.views
            .change(
                plan.project,
                self.edit(plan.board, 2),
                ViewChange::Update(ViewPatch {
                    filter: Some("status:todo".into()),
                    sort: Some(ViewSort::new(vec![TaskSort {
                        field: TaskSortField::Title,
                        direction: SortDirection::Desc,
                    }])?),
                    ..ViewPatch::default()
                }),
            )
            .await?;
        self.assert_board_pages(plan, field, [options[0].id, options[1].id])
            .await?;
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
        Ok((plan, field, options[0].id))
    }

    async fn reject_non_select_board_reads(&self, plan: Plan) -> DomainResult<()> {
        for view in [plan.board, plan.table] {
            assert_eq!(
                self.views
                    .board_tasks(
                        self.owner,
                        plan.project,
                        view,
                        ViewFilter::Saved(date(2028, 2, 29)),
                        PaginationOptions::default()
                    )
                    .await
                    .unwrap_err()
                    .code(),
                "SINGLE_SELECT_BOARD_REQUIRED"
            );
        }
        Ok(())
    }

    async fn reject_foreign_board_reads(&self, plan: Plan) -> DomainResult<()> {
        let other = self.plan().await?;
        for (owner, project) in [(self.other, plan.project), (self.owner, other.project)] {
            assert_eq!(
                self.views
                    .board_tasks(
                        owner,
                        project,
                        plan.board,
                        ViewFilter::Saved(date(2028, 2, 29)),
                        PaginationOptions::default()
                    )
                    .await
                    .unwrap_err()
                    .code(),
                "ENTITY_NOT_FOUND"
            );
        }
        Ok(())
    }

    async fn assert_unassigned_board(&self, plan: Plan) -> DomainResult<()> {
        let (revision, board) = self
            .views
            .board_tasks(
                self.owner,
                plan.project,
                plan.board,
                ViewFilter::Saved(date(2028, 2, 29)),
                PaginationOptions::default(),
            )
            .await?;
        assert_eq!(revision, 2);
        assert_eq!(board.field_revision, 1);
        assert!(board.options.is_empty());
        assert_eq!(board.page.total, 3);
        assert_eq!(board.page.items.len(), 3);
        assert!(board.page.items.iter().all(|row| row.option_id.is_none()));
        Ok(())
    }

    async fn assert_board_pages(
        &self,
        plan: Plan,
        field: Uuid,
        options: [Uuid; 2],
    ) -> DomainResult<()> {
        for (filter, offset, total, expected) in [
            (None, 0, 2, Some((plan.b, Some(options[0])))),
            (None, 1, 2, Some((plan.a, None))),
            (None, 2, 2, None),
            (Some(""), 0, 3, Some((plan.c, None))),
        ] {
            let (revision, board) = self
                .views
                .board_tasks(
                    self.owner,
                    plan.project,
                    plan.board,
                    ViewFilter::parse(filter, date(2028, 2, 29))?,
                    PaginationOptions { limit: 1, offset },
                )
                .await?;
            assert_eq!(revision, 3);
            assert_eq!(board.field_id, field);
            assert_eq!(board.field_revision, 2);
            assert_eq!(
                board
                    .options
                    .iter()
                    .map(|option| option.id)
                    .collect::<Vec<_>>(),
                options
            );
            assert_eq!(board.page.total, total);
            assert_eq!(
                board
                    .page
                    .items
                    .into_iter()
                    .map(|row| (row.task.id(), row.option_id))
                    .collect::<Vec<_>>(),
                expected.into_iter().collect::<Vec<_>>()
            );
        }
        Ok(())
    }

    pub(super) async fn board_retired_option(&self, plan: Plan, retired: Uuid) -> DomainResult<()> {
        let (revision, board) = self
            .views
            .board_tasks(
                self.owner,
                plan.project,
                plan.board,
                ViewFilter::Saved(date(2028, 2, 29)),
                PaginationOptions {
                    limit: 1,
                    offset: 0,
                },
            )
            .await?;
        assert_eq!(revision, 3);
        assert_eq!(board.page.total, 2);
        assert_eq!(board.options.len(), 1);
        assert_ne!(board.options[0].id, retired);
        assert_eq!(board.page.items[0].task.id(), plan.b);
        assert_eq!(board.page.items[0].option_id, None);
        Ok(())
    }

    async fn invalid_column_moves(
        &self,
        plan: Plan,
        original: ColumnLane,
        destination: ColumnLane,
    ) -> DomainResult<()> {
        let edit = self.edit(plan.board, 2);
        let cursor = self.changes.cursor(self.owner).await?;
        for (change, position, column, code) in [
            (
                edit,
                movement(plan.a, Some(plan.b), None),
                original,
                "STALE_REVISION",
            ),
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
                ColumnLane {
                    field_id: plan.table,
                    ..destination
                },
                "STALE_REVISION",
            ),
            (
                edit,
                movement(plan.a, None, None),
                ColumnLane {
                    value: Some(ColumnValue::Option(Uuid::now_v7())),
                    ..destination
                },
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
        self.clear_column(plan, destination).await
    }

    async fn clear_column(&self, plan: Plan, destination: ColumnLane) -> DomainResult<()> {
        let clear = TaskMove {
            task_revision: 2,
            ..movement(plan.a, None, Some(plan.c))
        };
        self.views
            .move_column(
                plan.project,
                self.edit(plan.board, 4),
                clear,
                ColumnLane {
                    value: None,
                    ..destination
                },
            )
            .await?;
        assert_eq!(
            self.fields
                .value(self.owner, plan.project, plan.a, destination.field_id)
                .await?,
            (3, None)
        );
        Ok(())
    }

    pub(super) async fn iteration_board(&self) -> DomainResult<(Plan, Uuid, i64, Uuid)> {
        let plan = self.plan().await?;
        let field = self.select_column(plan, FieldType::Iteration).await?;
        let (field_revision, cycles) = self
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
        Ok((plan, field, field_revision, cycles[0].id))
    }

    async fn iteration_move(&self) -> DomainResult<()> {
        let (plan, field, field_revision, cycle) = self.iteration_board().await?;
        let lane = |value| ColumnLane {
            field_id: field,
            field_revision,
            value,
        };
        assert_eq!(
            self.views
                .board_tasks(
                    self.owner,
                    plan.project,
                    plan.board,
                    ViewFilter::Saved(date(2028, 2, 29)),
                    PaginationOptions::default()
                )
                .await
                .unwrap_err()
                .code(),
            "SINGLE_SELECT_BOARD_REQUIRED"
        );
        let target = movement(plan.a, None, None);
        let edit = self.edit(plan.board, 2);
        assert_eq!(
            self.views
                .move_column(
                    plan.project,
                    edit,
                    target,
                    lane(Some(ColumnValue::Option(cycle)))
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
                lane(Some(ColumnValue::Iteration(cycle))),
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
                .move_column(plan.project, self.edit(plan.board, 3), target, lane(None))
                .await
                .unwrap_err()
                .code(),
            "PROJECT_ARCHIVED"
        );
        Ok(())
    }
}
