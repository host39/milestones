use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

use jiff::Timestamp;
use uuid::{Uuid, Variant, Version};

use crate::domains::hierarchy::entities::{MAX_TITLE_LENGTH, title, validate_text};
use crate::{DomainError, DomainResult, Edit, ProjectHeader, Record, TaskFilter, ViewSort};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum ViewLayout {
    #[default]
    Table,
    Board,
    Roadmap,
}

fn table_column_key(key: &str) -> bool {
    matches!(key, "title" | "priority" | "status" | "due")
        || Uuid::parse_str(key).is_ok_and(|id| {
            id.get_variant() == Variant::RFC4122
                && id.get_version() == Some(Version::SortRand)
                && id.hyphenated().to_string() == key
        })
}

impl ViewLayout {
    pub fn validate_table_columns(self, columns: &[String]) -> DomainResult<()> {
        if columns.is_empty() {
            return Ok(());
        }
        if self != Self::Table {
            return Err(DomainError::validation("Choose columns on a Table view.")
                .with_field("tableColumns"));
        }
        let keys: BTreeSet<&str> = columns.iter().map(String::as_str).collect();
        if columns.len() > 104
            || keys.len() != columns.len()
            || !keys.contains("title")
            || keys.iter().any(|key| !table_column_key(key))
        {
            return Err(
                DomainError::validation("Choose distinct Table columns including Task.")
                    .with_field("tableColumns"),
            );
        }
        Ok(())
    }

    pub fn validate_table_column_widths(self, widths: &BTreeMap<String, u16>) -> DomainResult<()> {
        if self != Self::Table && !widths.is_empty() {
            return Err(DomainError::validation("Resize columns on a Table view.")
                .with_field("tableColumnWidths"));
        }
        if widths.len() > 104
            || widths
                .iter()
                .any(|(key, width)| !table_column_key(key) || !(88..=960).contains(width))
        {
            return Err(DomainError::validation(
                "Use valid Table columns and widths between 88 and 960 pixels.",
            )
            .with_field("tableColumnWidths"));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum BoardSwimlane {
    #[default]
    None,
    Priority,
    Assignee,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum TableGrouping {
    #[default]
    None,
    Status,
    Priority,
    Assignee,
}

impl TableGrouping {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Status => "status",
            Self::Priority => "priority",
            Self::Assignee => "assignee",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "none" => Some(Self::None),
            "status" => Some(Self::Status),
            "priority" => Some(Self::Priority),
            "assignee" => Some(Self::Assignee),
            _ => None,
        }
    }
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
    pub visible_field_ids: Option<Vec<Uuid>>,
    pub board_column_field_id: Option<Option<Uuid>>,
    pub board_swimlane: Option<BoardSwimlane>,
    pub table_grouping: Option<TableGrouping>,
    pub table_column_widths: Option<BTreeMap<String, u16>>,
    pub table_columns: Option<Vec<String>>,
    pub roadmap_start_field_id: Option<Option<Uuid>>,
    pub roadmap_end_field_id: Option<Option<Uuid>>,
    pub order: Option<u32>,
}

pub enum ViewChange {
    Update(Box<ViewPatch>),
    Delete,
}

impl ViewChange {
    pub fn update(patch: ViewPatch) -> Self {
        Self::Update(Box::new(patch))
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ProjectView {
    record: Record,
    project_id: Uuid,
    title: String,
    layout: ViewLayout,
    filter: String,
    sort: ViewSort,
    visible_field_ids: Vec<Uuid>,
    board_column_field_id: Option<Uuid>,
    board_swimlane: BoardSwimlane,
    table_grouping: TableGrouping,
    table_column_widths: BTreeMap<String, u16>,
    table_columns: Vec<String>,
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

    /// Move one step within the live views ordered by rank and ID.
    pub fn move_view(
        &self,
        edit: Edit,
        view: Uuid,
        earlier: bool,
        mut views: Vec<(Uuid, u32)>,
    ) -> DomainResult<Vec<(Uuid, u32)>> {
        self.require_view_edit(edit.owner)?;
        self.record().checked(edit, true)?;
        let current = views
            .iter()
            .position(|(id, _)| *id == view)
            .ok_or_else(|| DomainError::not_found("View", view.to_string()))?;
        let step = if earlier { -1 } else { 1 };
        let Some(next) = current
            .checked_add_signed(step)
            .filter(|&next| next < views.len())
        else {
            return Ok(Vec::new());
        };
        let ranks: Vec<u32> = views.iter().map(|&(_, rank)| rank).collect();
        views.swap(current, next);
        // Reuse existing rank slots unless a tie would sort the moved views back.
        let reusable = views
            .iter()
            .zip(&ranks)
            .map(|(&(id, _), &rank)| (rank, id))
            .is_sorted();
        let mut changes = Vec::new();
        for (position, (id, previous)) in views.into_iter().enumerate() {
            let rank = if reusable {
                ranks[position]
            } else {
                u32::try_from(position).map_err(|_| view_order_limit())?
            };
            if rank != previous {
                changes.push((id, rank));
            }
        }
        Ok(changes)
    }
}

fn view_title(value: &str) -> DomainResult<String> {
    validate_text("title", value)?;
    title(value)
}

fn view_order_limit() -> DomainError {
    DomainError::business_rule("Choose an explicit view order.", "VIEW_ORDER_LIMIT")
}

fn append_order(last: u32) -> DomainResult<u32> {
    last.checked_add(1).ok_or_else(view_order_limit)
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
    if patch.is_some_and(|swimlane| swimlane != BoardSwimlane::None) {
        return Err(
            DomainError::validation("Group cards on a Board view.").with_field("boardSwimlane")
        );
    }
    Ok(BoardSwimlane::None)
}

fn table_grouping(
    layout: ViewLayout,
    previous: TableGrouping,
    patch: Option<TableGrouping>,
) -> DomainResult<TableGrouping> {
    if layout == ViewLayout::Table {
        return Ok(patch.unwrap_or(previous));
    }
    if patch.is_some_and(|grouping| grouping != TableGrouping::None) {
        return Err(
            DomainError::validation("Group rows on a Table view.").with_field("tableGrouping")
        );
    }
    Ok(TableGrouping::None)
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

fn visible_fields(layout: ViewLayout, mut ids: Vec<Uuid>) -> DomainResult<Vec<Uuid>> {
    if layout == ViewLayout::Roadmap && !ids.is_empty() {
        return Err(
            DomainError::validation("Show custom fields on a Table or Board.")
                .with_field("visibleFieldIds"),
        );
    }
    if ids.len() > 100 {
        return Err(DomainError::validation("Choose at most 100 custom fields.")
            .with_field("visibleFieldIds"));
    }
    ids.sort_unstable();
    if ids.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(
            DomainError::validation("Choose each field once.").with_field("visibleFieldIds")
        );
    }
    Ok(ids)
}

pub struct ViewValues {
    pub board_field_revision: Option<i64>,
    pub fields: Vec<crate::ProjectField>,
    pub items: Vec<TaskValues>,
}

pub struct TaskValues {
    pub task_id: Uuid,
    pub task_revision: i64,
    pub values: Vec<Option<String>>,
}

impl ViewValues {
    pub fn check_size(tasks: usize, fields: usize) -> DomainResult<()> {
        if !(1..=50).contains(&tasks) || tasks.saturating_mul(fields) > 400 {
            return Err(DomainError::validation(
                "Request up to 50 tasks and 400 field values at a time.",
            )
            .with_field("taskIds"));
        }
        Ok(())
    }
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
            visible_field_ids: Vec::new(),
            board_column_field_id: None,
            board_swimlane: BoardSwimlane::None,
            table_grouping: TableGrouping::None,
            table_column_widths: BTreeMap::new(),
            table_columns: Vec::new(),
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

    /// For a restored backup, whose history may go on from an earlier one.
    pub fn with_record(self, record: Record) -> Self {
        Self { record, ..self }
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

    pub fn visible_field_ids(&self) -> &[Uuid] {
        &self.visible_field_ids
    }

    pub fn restore_visible_fields(mut self, ids: Vec<Uuid>) -> DomainResult<Self> {
        self.visible_field_ids = visible_fields(self.layout, ids)?;
        Ok(self)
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

    pub fn table_grouping(&self) -> TableGrouping {
        self.table_grouping
    }

    pub fn table_columns(&self) -> &[String] {
        &self.table_columns
    }

    pub fn restore_table_columns(mut self, columns: Vec<String>) -> DomainResult<Self> {
        self.layout.validate_table_columns(&columns)?;
        self.table_columns = columns;
        Ok(self)
    }

    pub fn table_column_widths(&self) -> &BTreeMap<String, u16> {
        &self.table_column_widths
    }

    pub fn restore_table_column_widths(
        mut self,
        widths: BTreeMap<String, u16>,
    ) -> DomainResult<Self> {
        self.layout.validate_table_column_widths(&widths)?;
        self.table_column_widths = widths;
        Ok(self)
    }

    pub fn restore_table_grouping(mut self, value: TableGrouping) -> DomainResult<Self> {
        self.table_grouping = table_grouping(self.layout, TableGrouping::None, Some(value))?;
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
            (None, Some(last)) => append_order(last)?,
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

    pub fn duplicate(&self, project: &ProjectHeader, edit: Edit, last: u32) -> DomainResult<Self> {
        if self.project_id != project.id() {
            return Err(DomainError::not_found("View", edit.id.to_string()));
        }
        project.require_view_edit(edit.owner)?;
        self.check_revision(edit)?;
        project.record().related(edit)?;

        let suffix = " Copy";
        let prefix: String = self
            .title
            .chars()
            .take(MAX_TITLE_LENGTH - suffix.len())
            .collect();
        let mut copy = self.clone();
        copy.title = format!("{}{suffix}", prefix.trim_end());
        copy.order = append_order(last)?;
        copy.record = Record::new(edit.owner, None, edit.at)?;
        Ok(copy)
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

    /// Goes away with its project. Any other deletion goes through `apply`.
    pub fn delete(&mut self, edit: Edit) -> DomainResult<()> {
        self.record.delete(edit, std::iter::empty())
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
    /// Membership, ordering, visibility and custom source changes also advance the project.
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
                let patch = *patch;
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
                let grouping = table_grouping(layout, self.table_grouping, patch.table_grouping)?;
                let widths = patch.table_column_widths.or_else(|| {
                    (layout != ViewLayout::Table && !self.table_column_widths.is_empty())
                        .then(BTreeMap::new)
                });
                if let Some(widths) = &widths {
                    layout.validate_table_column_widths(widths)?;
                }
                let columns = patch.table_columns.or_else(|| {
                    (layout != ViewLayout::Table && !self.table_columns.is_empty()).then(Vec::new)
                });
                if let Some(columns) = &columns {
                    layout.validate_table_columns(columns)?;
                }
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
                let visible = match patch.visible_field_ids {
                    Some(ids) => Some(visible_fields(layout, ids)?),
                    None if layout == ViewLayout::Roadmap => Some(Vec::new()),
                    None => None,
                };
                let project_changed = order != self.order
                    || visible
                        .as_ref()
                        .is_some_and(|ids| *ids != self.visible_field_ids)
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
                    || grouping != self.table_grouping
                    || widths
                        .as_ref()
                        .is_some_and(|widths| *widths != self.table_column_widths)
                    || columns
                        .as_ref()
                        .is_some_and(|columns| *columns != self.table_columns)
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
                if let Some(ids) = visible {
                    self.visible_field_ids = ids;
                }
                self.layout = layout;
                self.order = order;
                self.board_column_field_id = column;
                self.board_swimlane = swimlane;
                self.table_grouping = grouping;
                if let Some(widths) = widths {
                    self.table_column_widths = widths;
                }
                if let Some(columns) = columns {
                    self.table_columns = columns;
                }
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
    fn visible_fields_are_a_set_and_follow_the_effective_layout() -> DomainResult<()> {
        let project = project()?;
        let [mut view, ..] = ProjectView::defaults(&project, ViewLayout::Table)?;
        let mut ids = [Uuid::now_v7(), Uuid::now_v7()];
        ids.sort();
        let patch = |visible_field_ids, layout| {
            ViewChange::update(ViewPatch {
                visible_field_ids,
                layout,
                ..ViewPatch::default()
            })
        };
        let original = view.record().edit();
        assert!(view.apply(
            &project,
            original,
            patch(Some(vec![ids[1], ids[0]]), None),
            3
        )?);
        assert_eq!(view.visible_field_ids(), ids);
        let edit = view.record().edit();
        let same = || patch(Some(ids.to_vec()), None);
        assert_eq!(
            view.apply(&project, original, same(), 3)
                .unwrap_err()
                .code(),
            "STALE_REVISION"
        );
        assert!(!view.apply(&project, edit, same(), 3)?);
        assert_eq!(view.record().revision(), 2);
        for invalid in [
            patch(Some(vec![ids[0]; 2]), None),
            patch(Some(vec![ids[0]; 101]), None),
            patch(Some(ids.to_vec()), Some(ViewLayout::Roadmap)),
        ] {
            let before = view.clone();
            assert!(view.apply(&project, edit, invalid, 3).is_err());
            assert_eq!(before, view);
        }
        assert!(!view.apply(&project, edit, patch(None, Some(ViewLayout::Board)), 3)?);
        assert_eq!(view.visible_field_ids(), ids);
        let edit = view.record().edit();
        assert!(view.apply(&project, edit, patch(None, Some(ViewLayout::Roadmap)), 3)?);
        assert!(view.visible_field_ids().is_empty());
        Ok(())
    }

    #[test]
    fn value_batches_bound_tasks_and_cells() {
        for (tasks, fields) in [(50, 8), (4, 100), (1, 1)] {
            assert!(ViewValues::check_size(tasks, fields).is_ok());
        }
        for (tasks, fields) in [(0, 8), (51, 1), (50, 9), (5, 100)] {
            assert!(ViewValues::check_size(tasks, fields).is_err());
        }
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
            ViewChange::update(ViewPatch {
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
            ViewChange::update(ViewPatch {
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
                view.apply(&project, edit, ViewChange::update(patch), 3)
                    .is_err()
            );
            assert_eq!(view, original);
        }
        let patch = || {
            ViewChange::update(ViewPatch {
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
            let result = view.apply(&project, edit, ViewChange::update(patch), 3);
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
