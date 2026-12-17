use jiff::Timestamp;
use uuid::Uuid;

use crate::domains::hierarchy::entities::{title, validate_text};
use crate::{DomainError, DomainResult, Edit, ProjectHeader, Record, TaskFilter, ViewSort};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ViewLayout {
    #[default]
    Table,
    Board,
    Roadmap,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BoardSwimlane {
    #[default]
    None,
    Priority,
}

pub struct NewView {
    pub title: String,
    pub layout: ViewLayout,
    pub filter: String,
    pub sort: ViewSort,
    pub order: Option<u32>,
}

#[derive(Default, Eq, PartialEq)]
pub struct ViewPatch {
    pub title: Option<String>,
    pub layout: Option<ViewLayout>,
    pub filter: Option<String>,
    pub sort: Option<ViewSort>,
    pub board_column_field_id: Option<Option<Uuid>>,
    pub board_swimlane: Option<BoardSwimlane>,
    pub roadmap_start_field_id: Option<Option<Uuid>>,
    pub roadmap_end_field_id: Option<Option<Uuid>>,
    pub order: Option<u32>,
}

pub enum ViewChange {
    Update(ViewPatch),
    Delete,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectView {
    record: Record,
    project_id: Uuid,
    title: String,
    layout: ViewLayout,
    filter: String,
    sort: ViewSort,
    board_column_field_id: Option<Uuid>,
    board_swimlane: BoardSwimlane,
    roadmap_start_field_id: Option<Uuid>,
    roadmap_end_field_id: Option<Uuid>,
    order: u32,
}

impl ProjectHeader {
    pub fn require_view_edit(&self, owner: Uuid) -> DomainResult<()> {
        self.record().require_live(owner)?;
        if self.fields().archived {
            return Err(DomainError::business_rule(
                "Restore this project before editing its views.",
                "PROJECT_ARCHIVED",
            ));
        }
        Ok(())
    }
}

fn view_title(value: &str) -> DomainResult<String> {
    validate_text("title", value)?;
    title(value)
}

fn view_filter(source: &str, at: Timestamp) -> DomainResult<String> {
    TaskFilter::parse_at(source, at)?;
    Ok(source.trim().to_owned())
}

fn board_column(
    layout: ViewLayout,
    previous: Option<Uuid>,
    patch: Option<Option<Uuid>>,
) -> DomainResult<Option<Uuid>> {
    if layout == ViewLayout::Board {
        return Ok(patch.unwrap_or(previous));
    }
    if patch.flatten().is_some() {
        return Err(
            DomainError::validation("Select a column field on a Board view.")
                .with_field("boardColumnFieldId"),
        );
    }
    Ok(None)
}

fn board_swimlane(
    layout: ViewLayout,
    previous: BoardSwimlane,
    patch: Option<BoardSwimlane>,
) -> DomainResult<BoardSwimlane> {
    if layout == ViewLayout::Board {
        return Ok(patch.unwrap_or(previous));
    }
    if patch == Some(BoardSwimlane::Priority) {
        return Err(
            DomainError::validation("Group by priority on a Board view.")
                .with_field("boardSwimlane"),
        );
    }
    Ok(BoardSwimlane::None)
}

fn roadmap_date(
    layout: ViewLayout,
    previous: Option<Uuid>,
    patch: Option<Option<Uuid>>,
    property: &'static str,
) -> DomainResult<Option<Uuid>> {
    if layout == ViewLayout::Roadmap {
        return Ok(patch.unwrap_or(previous));
    }
    if patch.flatten().is_some() {
        return Err(
            DomainError::validation("Select custom dates on a Roadmap view.").with_field(property),
        );
    }
    Ok(None)
}

impl ProjectView {
    /// The first live view in (order, id) order is the project's landing view.
    pub fn defaults(project: &ProjectHeader, first: ViewLayout) -> DomainResult<[Self; 3]> {
        let create = |layout, order| {
            let name = match layout {
                ViewLayout::Table => "Table",
                ViewLayout::Board => "Board",
                ViewLayout::Roadmap => "Roadmap",
            };
            let parent = project.record();
            Self::restore(
                Record::new(parent.owner(), None, parent.created_at())?,
                project.id(),
                name,
                layout,
                "",
                ViewSort::default(),
                order,
            )
        };
        let second = if first == ViewLayout::Table {
            ViewLayout::Board
        } else {
            ViewLayout::Table
        };
        let third = if first == ViewLayout::Roadmap {
            ViewLayout::Board
        } else {
            ViewLayout::Roadmap
        };
        Ok([create(first, 0)?, create(second, 1)?, create(third, 2)?])
    }

    pub fn restore(
        record: Record,
        project_id: Uuid,
        name: &str,
        layout: ViewLayout,
        filter: &str,
        sort: ViewSort,
        order: u32,
    ) -> DomainResult<Self> {
        Ok(Self {
            record,
            project_id,
            title: view_title(name)?,
            filter: view_filter(filter, record.updated_at())?,
            sort,
            board_column_field_id: None,
            board_swimlane: BoardSwimlane::None,
            roadmap_start_field_id: None,
            roadmap_end_field_id: None,
            layout,
            order,
        })
    }

    pub fn id(&self) -> Uuid {
        self.record.id()
    }

    pub fn record(&self) -> &Record {
        &self.record
    }

    pub fn project_id(&self) -> Uuid {
        self.project_id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn layout(&self) -> ViewLayout {
        self.layout
    }

    pub fn filter(&self) -> &str {
        &self.filter
    }

    pub fn parsed_filter(&self) -> DomainResult<TaskFilter> {
        Ok(TaskFilter::parse_at(
            &self.filter,
            self.record.updated_at(),
        )?)
    }

    pub fn sort(&self) -> &ViewSort {
        &self.sort
    }

    pub fn board_column_field_id(&self) -> Option<Uuid> {
        self.board_column_field_id
    }

    pub fn restore_board_column(mut self, value: Option<Uuid>) -> DomainResult<Self> {
        self.board_column_field_id = board_column(self.layout, None, Some(value))?;
        Ok(self)
    }

    pub fn board_swimlane(&self) -> BoardSwimlane {
        self.board_swimlane
    }

    pub fn restore_board_swimlane(mut self, value: BoardSwimlane) -> DomainResult<Self> {
        self.board_swimlane = board_swimlane(self.layout, BoardSwimlane::None, Some(value))?;
        Ok(self)
    }

    pub fn roadmap_start_field_id(&self) -> Option<Uuid> {
        self.roadmap_start_field_id
    }

    pub fn roadmap_end_field_id(&self) -> Option<Uuid> {
        self.roadmap_end_field_id
    }

    pub fn restore_roadmap_dates(
        mut self,
        start: Option<Uuid>,
        end: Option<Uuid>,
    ) -> DomainResult<Self> {
        self.roadmap_start_field_id =
            roadmap_date(self.layout, None, Some(start), "roadmapStartFieldId")?;
        self.roadmap_end_field_id =
            roadmap_date(self.layout, None, Some(end), "roadmapEndFieldId")?;
        Ok(self)
    }

    pub fn order(&self) -> u32 {
        self.order
    }

    /// The caller holds the project lock through the insert and parent revision change.
    pub fn create(
        project: &ProjectHeader,
        edit: Edit,
        id: Option<Uuid>,
        input: NewView,
        last: Option<u32>,
    ) -> DomainResult<Self> {
        project.require_view_edit(edit.owner)?;
        project.record().checked(edit, true)?;
        let order = match (input.order, last) {
            (Some(order), _) => order,
            (None, None) => 0,
            (None, Some(last)) => last.checked_add(1).ok_or_else(|| {
                DomainError::business_rule("Choose an explicit view order.", "VIEW_ORDER_LIMIT")
            })?,
        };
        Self::restore(
            Record::new(edit.owner, id, edit.at)?,
            project.id(),
            &input.title,
            input.layout,
            &input.filter,
            input.sort,
            order,
        )
    }

    pub fn require_board(&self) -> DomainResult<()> {
        if self.layout != ViewLayout::Board {
            return Err(DomainError::business_rule(
                "Choose a Board view for column limits.",
                "VIEW_LAYOUT",
            ));
        }
        Ok(())
    }

    pub fn check_revision(&self, edit: Edit) -> DomainResult<()> {
        self.record.checked(edit, false)?;
        Ok(())
    }

    pub fn advance_revision(&mut self, edit: Edit) -> DomainResult<()> {
        self.record = self.record.checked(edit, true)?;
        Ok(())
    }

    /// Validate membership, revision and the last-view rule against the locked collection.
    /// Membership, ordering and custom source changes also advance the project.
    pub fn apply(
        &mut self,
        project: &ProjectHeader,
        edit: Edit,
        change: ViewChange,
        live: i64,
    ) -> DomainResult<bool> {
        if self.project_id != project.id() {
            return Err(DomainError::not_found("View", edit.id.to_string()));
        }
        project.require_view_edit(edit.owner)?;
        self.record.checked(edit, false)?;
        match change {
            ViewChange::Delete => {
                if live <= 1 {
                    return Err(DomainError::business_rule(
                        "Keep at least one project view.",
                        "LAST_VIEW",
                    ));
                }
                project.record().related(edit)?;
                self.record.delete(edit, std::iter::empty())?;
                Ok(true)
            }
            ViewChange::Update(patch) => {
                if patch == ViewPatch::default() {
                    return Err(DomainError::validation(
                        "Choose at least one view field to change.",
                    ));
                }
                let name = patch.title.as_deref().map(view_title).transpose()?;
                let filter = patch
                    .filter
                    .as_deref()
                    .map(|s| view_filter(s, edit.at))
                    .transpose()?;
                let layout = patch.layout.unwrap_or(self.layout);
                let order = patch.order.unwrap_or(self.order);
                let column = board_column(
                    layout,
                    self.board_column_field_id,
                    patch.board_column_field_id,
                )?;
                let swimlane = board_swimlane(layout, self.board_swimlane, patch.board_swimlane)?;
                let start = roadmap_date(
                    layout,
                    self.roadmap_start_field_id,
                    patch.roadmap_start_field_id,
                    "roadmapStartFieldId",
                )?;
                let end = roadmap_date(
                    layout,
                    self.roadmap_end_field_id,
                    patch.roadmap_end_field_id,
                    "roadmapEndFieldId",
                )?;
                let project_changed = order != self.order
                    || (column, start, end)
                        != (
                            self.board_column_field_id,
                            self.roadmap_start_field_id,
                            self.roadmap_end_field_id,
                        );
                if project_changed {
                    project.record().related(edit)?;
                }
                let changed = project_changed
                    || layout != self.layout
                    || swimlane != self.board_swimlane
                    || patch.sort.as_ref().is_some_and(|s| *s != self.sort)
                    || filter.as_ref().is_some_and(|s| *s != self.filter)
                    || name.as_ref().is_some_and(|s| *s != self.title);
                self.record = self.record.checked(edit, changed)?;
                if let Some(name) = name {
                    self.title = name;
                }
                if let Some(filter) = filter {
                    self.filter = filter;
                }
                if let Some(sort) = patch.sort {
                    self.sort = sort;
                }
                self.layout = layout;
                self.order = order;
                self.board_column_field_id = column;
                self.board_swimlane = swimlane;
                self.roadmap_start_field_id = start;
                self.roadmap_end_field_id = end;
                Ok(project_changed)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::ProjectFields;

    fn project() -> DomainResult<ProjectHeader> {
        ProjectHeader::new(
            Record::sample(),
            None,
            ProjectFields {
                title: "Training".into(),
                ..ProjectFields::default()
            },
        )
    }

    #[test]
    fn layout_selection_only_changes_initial_order() -> DomainResult<()> {
        let project = project()?;
        for (layout, names) in [
            (ViewLayout::Table, ["Table", "Board", "Roadmap"]),
            (ViewLayout::Board, ["Board", "Table", "Roadmap"]),
            (ViewLayout::Roadmap, ["Roadmap", "Table", "Board"]),
        ] {
            let views = ProjectView::defaults(&project, layout)?;
            assert_eq!(views[0].layout(), layout);
            for ((view, title), order) in views.iter().zip(names).zip(0..) {
                assert_eq!(view.project_id(), project.id());
                assert_eq!(view.title(), title);
                assert_eq!(view.order(), order);
                assert_eq!(view.filter(), "");
                assert!(view.sort().is_manual());
                assert_eq!(view.board_swimlane(), BoardSwimlane::None);
                assert_eq!(view.record().revision(), 1);
                assert_eq!(view.record().owner(), project.record().owner());
                assert_eq!(view.record().created_at(), project.record().created_at());
            }
        }
        Ok(())
    }

    #[test]
    fn priority_swimlane_only_advances_the_view_and_checks_stale_no_ops() -> DomainResult<()> {
        let project = project()?;
        let [mut view, ..] = ProjectView::defaults(&project, ViewLayout::Board)?;
        let patch = || {
            ViewChange::Update(ViewPatch {
                board_swimlane: Some(BoardSwimlane::Priority),
                ..ViewPatch::default()
            })
        };
        let original = view.record().edit();
        assert!(!view.apply(&project, original, patch(), 3)?);
        assert_eq!(view.board_swimlane(), BoardSwimlane::Priority);
        assert_eq!(view.record().revision(), 2);
        assert_eq!(
            view.apply(&project, original, patch(), 3)
                .unwrap_err()
                .code(),
            "STALE_REVISION"
        );
        let current = view.record().edit();
        assert!(!view.apply(&project, current, patch(), 3)?);
        assert_eq!(view.record().revision(), 2);
        Ok(())
    }

    #[test]
    fn priority_swimlane_uses_the_effective_layout_and_resets_when_leaving_board()
    -> DomainResult<()> {
        let project = project()?;
        let [mut view, ..] = ProjectView::defaults(&project, ViewLayout::Table)?;
        let original = view.clone();
        let patch = |layout, board_swimlane| {
            ViewChange::Update(ViewPatch {
                layout,
                board_swimlane,
                ..ViewPatch::default()
            })
        };
        let priority = Some(BoardSwimlane::Priority);
        let edit = view.record().edit();
        assert!(
            view.apply(&project, edit, patch(None, priority), 3)
                .is_err()
        );
        assert_eq!(view, original);
        assert!(
            original
                .restore_board_swimlane(BoardSwimlane::Priority)
                .is_err()
        );

        assert!(!view.apply(&project, edit, patch(Some(ViewLayout::Board), priority), 3)?);
        assert_eq!(view.board_swimlane(), BoardSwimlane::Priority);
        let edit = view.record().edit();
        assert!(
            view.apply(
                &project,
                edit,
                patch(Some(ViewLayout::Roadmap), priority),
                3
            )
            .is_err()
        );
        assert!(!view.apply(&project, edit, patch(Some(ViewLayout::Roadmap), None), 3)?);
        assert_eq!(view.board_swimlane(), BoardSwimlane::None);
        assert_eq!(view.record().revision(), 3);
        Ok(())
    }

    #[test]
    fn patches_are_atomic_and_check_stale_no_ops() -> DomainResult<()> {
        let project = project()?;
        let [mut view, ..] = ProjectView::defaults(&project, ViewLayout::Table)?;
        let original = view.clone();
        let edit = view.record().edit();
        for title in [" ".into(), "a\0b".into(), "🪴".repeat(161)] {
            let patch = ViewPatch {
                title: Some(title),
                order: Some(9),
                layout: Some(ViewLayout::Board),
                filter: Some("is:open".into()),
                ..ViewPatch::default()
            };
            assert!(
                view.apply(&project, edit, ViewChange::Update(patch), 3)
                    .is_err()
            );
            assert_eq!(view, original);
        }
        let patch = || {
            ViewChange::Update(ViewPatch {
                title: Some("  By deadline  ".into()),
                ..ViewPatch::default()
            })
        };
        assert!(!view.apply(&project, edit, patch(), 3)?);
        assert_eq!(view.title(), "By deadline");
        assert_eq!(view.record().revision(), 2);
        assert_eq!(
            view.apply(&project, edit, patch(), 3).unwrap_err().code(),
            "STALE_REVISION"
        );
        let current = view.record().edit();
        assert!(!view.apply(&project, current, patch(), 3)?);
        assert_eq!(
            view.apply(&project, current, ViewChange::Delete, 1)
                .unwrap_err()
                .code(),
            "LAST_VIEW"
        );
        assert_eq!(view.record().revision(), 2);
        assert!(!view.record().is_deleted());
        Ok(())
    }

    #[test]
    fn filters_validate_before_trimming_and_changing_the_view() -> DomainResult<()> {
        let project = project()?;
        let [mut view, ..] = ProjectView::defaults(&project, ViewLayout::Table)?;
        let original = view.clone();
        let edit = view.record().edit();
        for source in [
            " ".repeat(2049),
            "due:2026-02-29".into(),
            "is:open\0".into(),
        ] {
            let patch = ViewPatch {
                order: Some(9),
                filter: Some(source),
                ..ViewPatch::default()
            };
            let result = view.apply(&project, edit, ViewChange::Update(patch), 3);
            assert_eq!(result.unwrap_err().code(), "VALIDATION_ERROR");
            assert_eq!(view, original);
        }
        Ok(())
    }

    #[test]
    fn append_never_wraps_the_last_order() -> DomainResult<()> {
        let project = project()?;
        let edit = project.record().edit();
        let input = NewView {
            title: "Backlog".into(),
            layout: ViewLayout::Board,
            filter: String::new(),
            sort: ViewSort::default(),
            order: None,
        };
        assert_eq!(
            ProjectView::create(&project, edit, None, input, Some(u32::MAX))
                .unwrap_err()
                .code(),
            "VIEW_ORDER_LIMIT"
        );
        Ok(())
    }
}
