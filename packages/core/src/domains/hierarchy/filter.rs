//! Planning filters parsed independently of storage and the system clock.

use std::collections::BTreeMap;

use jiff::{Span, Timestamp, civil::Date, tz::Offset};
use uuid::{Uuid, Variant, Version};

use crate::{DomainError, DomainResult, FieldType, Priority, ProjectStatus, TaskStatus};

const MAX_QUERY_CHARS: usize = 2048;
const MAX_TERMS: usize = 32;
const MAX_ALTERNATIVES: usize = 16;
const MAX_VALUES: usize = 64;
const MAX_RELATIVE_DAYS: u32 = 10_000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TaskFilter {
    clauses: Vec<TaskFilterClause>,
    reader: Option<Uuid>,
}

pub type TaskFilterClause = FilterClause<TaskFilterPredicate>;

#[derive(Clone, Debug, PartialEq)]
pub struct FilterClause<P> {
    /// Negates the entire OR group.
    pub negated: bool,
    pub any: Vec<P>,
}

#[derive(Debug, Default, PartialEq)]
pub struct GoalFilter(Vec<FilterClause<Vec<String>>>);

impl GoalFilter {
    pub fn parse_at(query: &str, at: Timestamp) -> Result<Self, TaskFilterError> {
        parse(
            query,
            Offset::UTC.to_datetime(at).date(),
            |predicate| match predicate {
                TaskFilterPredicate::Goal(TaskNameTest::Any(names)) => Some(names),
                _ => None,
            },
            "Use goal names to filter goals.",
        )
        .map(Self)
    }

    pub fn clauses(&self) -> &[FilterClause<Vec<String>>] {
        &self.0
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct ProjectFilter(Vec<FilterClause<ProjectPredicate>>);

#[derive(Debug, PartialEq)]
pub enum ProjectPredicate {
    Goal(TaskNameTest),
    Status(ProjectStatus),
    Start(TaskDateTest),
    Due(TaskDateTest),
}

impl ProjectFilter {
    pub fn parse_at(query: &str, at: Timestamp) -> Result<Self, TaskFilterError> {
        parse(
            query,
            Offset::UTC.to_datetime(at).date(),
            ProjectPredicate::parse,
            "This filter field is unsupported for projects.",
        )
        .map(Self)
    }

    pub fn clauses(&self) -> &[FilterClause<ProjectPredicate>] {
        &self.0
    }
}

impl ProjectPredicate {
    fn parse(predicate: TaskFilterPredicate) -> Option<Self> {
        Some(match predicate {
            TaskFilterPredicate::Goal(test) => Self::Goal(test),
            TaskFilterPredicate::Status(status) => Self::Status(match status {
                TaskStatus::Todo => ProjectStatus::Open,
                TaskStatus::InProgress => ProjectStatus::InProgress,
                TaskStatus::Done => ProjectStatus::Completed,
            }),
            TaskFilterPredicate::Date {
                field: TaskDateField::Start,
                test,
            } => Self::Start(test),
            TaskFilterPredicate::Date {
                field: TaskDateField::Due,
                test,
            } => Self::Due(test),
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TaskFilterPredicate {
    Label(TaskNameTest),
    Goal(TaskNameTest),
    Assignee(AssigneeTest),
    Status(TaskStatus),
    Priority(Priority),
    EstimatePresent(bool),
    Estimate {
        comparison: TaskComparison,
        value: f64,
    },
    Number {
        field: Uuid,
        comparison: TaskComparison,
        value: f64,
    },
    Iteration {
        relative: TaskIteration,
        today: Date,
    },
    Date {
        field: TaskDateField,
        test: TaskDateTest,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskIteration {
    Current,
    Next,
    Previous,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TaskNameTest {
    Present(bool),
    /// Exact alternatives for one live association. Preserve case and accents.
    Any(Vec<String>),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AssigneeTest {
    Present(bool),
    /// Whoever reads the tasks. Nobody until `TaskFilter::seen_by` names the account.
    Me,
    Account(Uuid),
    /// Usernames ignore case.
    Username(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskDateField {
    Start,
    Due,
    Custom(Uuid),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskDateTest {
    Present(bool),
    /// A missing date does not match a comparison, before any clause negation.
    Compare {
        comparison: TaskComparison,
        date: Date,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskComparison {
    Equal,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("{message}")]
pub struct TaskFilterError {
    pub message: &'static str,
    /// Unicode character offsets into the query, with an exclusive end.
    pub start: usize,
    pub end: usize,
}

impl From<TaskFilterError> for DomainError {
    fn from(error: TaskFilterError) -> Self {
        Self::validation(error.message)
            .with_field("filter")
            .with_context("start", error.start)
            .with_context("end", error.end)
    }
}

/// Only omission uses the saved expression. An explicit blank overrides it.
#[derive(Debug, PartialEq)]
pub enum ViewFilter {
    Saved { today: Date, account: Uuid },
    Override(TaskFilter),
}

impl ViewFilter {
    /// The account is the one that reads the view, whose tasks `assignee:@me` finds.
    pub fn parse(query: Option<&str>, today: Date, account: Uuid) -> DomainResult<Self> {
        match query {
            None => Ok(Self::Saved { today, account }),
            Some(source) => Ok(Self::Override(
                TaskFilter::parse(source, today)?.seen_by(account),
            )),
        }
    }

    pub fn resolve(self, saved: &str) -> Result<TaskFilter, TaskFilterError> {
        match self {
            Self::Saved { today, account } => Ok(TaskFilter::parse(saved, today)?.seen_by(account)),
            Self::Override(filter) => Ok(filter),
        }
    }
}

impl TaskFilter {
    /// Only parsed custom field references are identities. A quoted label or
    /// assignee can contain exactly the same text and must remain unchanged.
    pub(crate) fn remap_fields(
        query: &str,
        at: Timestamp,
        fields: &BTreeMap<Uuid, Uuid>,
    ) -> Option<String> {
        let mut chars: Vec<_> = query.chars().collect();
        let mut reference = |end: usize, old| {
            if let Some(new) = fields.get(&old) {
                let start = end - uuid::fmt::Hyphenated::LENGTH;
                for (out, value) in chars[start..end].iter_mut().zip(new.to_string().chars()) {
                    *out = value;
                }
            }
        };
        parse_with_references(
            query,
            Offset::UTC.to_datetime(at).date(),
            Some,
            "Invalid field",
            &mut reference,
        )
        .ok()?;
        Some(chars.into_iter().collect())
    }

    /// Whitespace joins clauses with AND. A comma adds another value to the same
    /// field with OR. A leading minus negates that clause. Double quotes preserve
    /// spaces and commas in a value. Blank input matches all tasks.
    pub fn parse(query: &str, today: Date) -> Result<Self, TaskFilterError> {
        let clauses = parse(query, today, Some, "This task filter field is unsupported.")?;
        Ok(Self {
            clauses,
            reader: None,
        })
    }

    pub fn parse_at(query: &str, at: Timestamp) -> Result<Self, TaskFilterError> {
        Self::parse(query, Offset::UTC.to_datetime(at).date())
    }

    /// Resolve `assignee:@me` and restrict goal matches to this account's visible goals.
    pub fn seen_by(mut self, account: Uuid) -> Self {
        self.reader = Some(account);
        for predicate in self.clauses.iter_mut().flat_map(|clause| &mut clause.any) {
            if *predicate == TaskFilterPredicate::Assignee(AssigneeTest::Me) {
                *predicate = TaskFilterPredicate::Assignee(AssigneeTest::Account(account));
            }
        }
        self
    }

    /// An owner-only query has no separate reader.
    pub fn reader(&self) -> Option<Uuid> {
        self.reader
    }

    pub fn field_references(&self) -> impl Iterator<Item = (Uuid, FieldType)> + '_ {
        self.clauses
            .iter()
            .flat_map(|clause| &clause.any)
            .filter_map(|predicate| match *predicate {
                TaskFilterPredicate::Number { field, .. } => Some((field, FieldType::Number)),
                TaskFilterPredicate::Date {
                    field: TaskDateField::Custom(field),
                    ..
                } => Some((field, FieldType::Date)),
                _ => None,
            })
    }

    /// Every clause must match.
    pub fn clauses(&self) -> &[TaskFilterClause] {
        &self.clauses
    }
}

fn parse<P: PartialEq>(
    query: &str,
    today: Date,
    convert: impl Fn(TaskFilterPredicate) -> Option<P>,
    unsupported: &'static str,
) -> Result<Vec<FilterClause<P>>, TaskFilterError> {
    parse_with_references(query, today, convert, unsupported, &mut |_, _| {})
}

fn parse_with_references<P: PartialEq>(
    query: &str,
    today: Date,
    convert: impl Fn(TaskFilterPredicate) -> Option<P>,
    unsupported: &'static str,
    reference: &mut impl FnMut(usize, Uuid),
) -> Result<Vec<FilterClause<P>>, TaskFilterError> {
    let chars: Vec<_> = query.chars().take(MAX_QUERY_CHARS + 1).collect();
    if chars.len() > MAX_QUERY_CHARS {
        return Err(TaskFilterError {
            message: "Use at most 2048 characters in a task filter.",
            start: MAX_QUERY_CHARS,
            end: MAX_QUERY_CHARS + 1,
        });
    }

    let mut parser = Parser {
        chars,
        at: 0,
        today,
        remaining_values: MAX_VALUES,
    };
    let mut clauses = Vec::new();
    parser.skip_space();
    for _ in 0..MAX_TERMS {
        if parser.peek().is_none() {
            return Ok(clauses);
        }
        let start = parser.at;
        let clause = parser.clause(reference)?;
        let mut any = Vec::new();
        for predicate in clause.any {
            let predicate = convert(predicate).ok_or_else(|| parser.error(unsupported, start))?;
            if !any.contains(&predicate) {
                any.push(predicate);
            }
        }
        let clause = FilterClause {
            negated: clause.negated,
            any,
        };
        if !clauses.contains(&clause) {
            clauses.push(clause);
        }
    }
    if parser.peek().is_some() {
        Err(parser.error("Use at most 32 filter terms.", parser.at))
    } else {
        Ok(clauses)
    }
}

#[derive(Clone, Copy)]
enum Field {
    Status,
    Completion,
    Priority,
    Label,
    Goal,
    Assignee,
    Iteration,
    Estimate,
    Number(Uuid),
    Date(TaskDateField),
    Presence(bool),
}

impl Field {
    fn parse(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "status" => Some(Self::Status),
            "is" => Some(Self::Completion),
            "priority" => Some(Self::Priority),
            "label" => Some(Self::Label),
            "goal" => Some(Self::Goal),
            "assignee" => Some(Self::Assignee),
            "iteration" => Some(Self::Iteration),
            "estimate" => Some(Self::Estimate),
            "start" => Some(Self::Date(TaskDateField::Start)),
            "due" => Some(Self::Date(TaskDateField::Due)),
            "has" => Some(Self::Presence(true)),
            "no" => Some(Self::Presence(false)),
            field => {
                let (kind, value) = field.split_once('.')?;
                let id = field_id(value)?;
                match kind {
                    "number" => Some(Self::Number(id)),
                    "date" => Some(Self::Date(TaskDateField::Custom(id))),
                    _ => None,
                }
            }
        }
    }

    fn add(
        self,
        mut value: String,
        today: Date,
        predicates: &mut Vec<TaskFilterPredicate>,
    ) -> Result<(), &'static str> {
        if !matches!(self, Self::Label | Self::Goal) {
            value.make_ascii_lowercase();
        }
        let predicate = match self {
            Self::Label | Self::Goal => {
                if value.contains('\0') {
                    return Err("Remove null characters from the name.");
                }
                // Each clause has one field. Keep alternatives together for a
                // single lookup even when the list fills the query budget.
                if let Some(
                    TaskFilterPredicate::Label(TaskNameTest::Any(names))
                    | TaskFilterPredicate::Goal(TaskNameTest::Any(names)),
                ) = predicates.last_mut()
                {
                    if !names.contains(&value) {
                        names.push(value);
                    }
                    return Ok(());
                }
                let names = TaskNameTest::Any(vec![value]);
                if matches!(self, Self::Label) {
                    TaskFilterPredicate::Label(names)
                } else {
                    TaskFilterPredicate::Goal(names)
                }
            }
            Self::Assignee => TaskFilterPredicate::Assignee(assignee(value)?),
            Self::Status => TaskFilterPredicate::Status(match value.as_str() {
                "todo" => TaskStatus::Todo,
                "inprogress" | "in progress" => TaskStatus::InProgress,
                "done" => TaskStatus::Done,
                _ => return Err("Choose Todo, In Progress or Done."),
            }),
            Self::Completion => {
                if value == "open" {
                    predicates.extend([
                        TaskFilterPredicate::Status(TaskStatus::Todo),
                        TaskFilterPredicate::Status(TaskStatus::InProgress),
                    ]);
                    return Ok(());
                }
                if value != "done" {
                    return Err("Choose open or done for completion.");
                }
                TaskFilterPredicate::Status(TaskStatus::Done)
            }
            Self::Priority => TaskFilterPredicate::Priority(match value.as_str() {
                "low" => Priority::Low,
                "medium" => Priority::Medium,
                "high" => Priority::High,
                "urgent" => Priority::Urgent,
                _ => return Err("Choose low, medium, high or urgent."),
            }),
            Self::Estimate => {
                let (comparison, value) = number_test(&value)?;
                TaskFilterPredicate::Estimate { comparison, value }
            }
            Self::Number(field) => {
                let (comparison, value) = number_test(&value)?;
                TaskFilterPredicate::Number {
                    field,
                    comparison,
                    value,
                }
            }
            Self::Iteration => TaskFilterPredicate::Iteration {
                relative: match value.as_str() {
                    "@current" => TaskIteration::Current,
                    "@next" => TaskIteration::Next,
                    "@previous" => TaskIteration::Previous,
                    _ => return Err("Choose @current, @next or @previous."),
                },
                today,
            },
            Self::Date(field) => TaskFilterPredicate::Date {
                field,
                test: date_test(&value, today)?,
            },
            Self::Presence(present) => match value.as_str() {
                "label" => TaskFilterPredicate::Label(TaskNameTest::Present(present)),
                "goal" => TaskFilterPredicate::Goal(TaskNameTest::Present(present)),
                "assignee" => TaskFilterPredicate::Assignee(AssigneeTest::Present(present)),
                "estimate" => TaskFilterPredicate::EstimatePresent(present),
                "start" | "due" => TaskFilterPredicate::Date {
                    field: if value == "start" {
                        TaskDateField::Start
                    } else {
                        TaskDateField::Due
                    },
                    test: TaskDateTest::Present(present),
                },
                field => {
                    let id = field.strip_prefix("date.").and_then(field_id).ok_or(
                        "Choose start, due, estimate, label, goal, assignee or date.<field-uuid> for a presence check.",
                    )?;
                    TaskFilterPredicate::Date {
                        field: TaskDateField::Custom(id),
                        test: TaskDateTest::Present(present),
                    }
                }
            },
        };
        predicates.push(predicate);
        Ok(())
    }
}

struct Parser {
    chars: Vec<char>,
    at: usize,
    today: Date,
    remaining_values: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn consume(&mut self, character: char) -> bool {
        let matches = self.peek() == Some(character);
        self.at += usize::from(matches);
        matches
    }

    fn skip_space(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.at += 1;
        }
    }

    fn take(&mut self, predicate: impl Fn(char) -> bool) -> String {
        let start = self.at;
        while self.peek().is_some_and(&predicate) {
            self.at += 1;
        }
        self.chars[start..self.at].iter().collect()
    }

    fn error(&self, message: &'static str, start: usize) -> TaskFilterError {
        let end = self.at + usize::from(start == self.at && self.peek().is_some());
        TaskFilterError {
            message,
            start,
            end,
        }
    }

    fn clause(
        &mut self,
        reference: &mut impl FnMut(usize, Uuid),
    ) -> Result<TaskFilterClause, TaskFilterError> {
        let negated = self.consume('-');
        let start = self.at;
        let name = self.take(|c| !c.is_whitespace() && !matches!(c, ':' | ',' | '"'));
        if name.is_empty() || self.peek() != Some(':') {
            return Err(self.error("Enter a filter using field:value.", start));
        }
        let field = Field::parse(&name)
            .ok_or_else(|| self.error("This task filter field is unsupported.", start))?;
        if let Field::Date(TaskDateField::Custom(id)) | Field::Number(id) = field {
            reference(self.at, id);
        }
        self.at += 1;

        let mut any = Vec::new();
        let mut alternatives = 0;
        loop {
            self.skip_space();
            let start = self.at;
            self.remaining_values = self.remaining_values.checked_sub(1).ok_or_else(|| {
                self.error("Use at most 64 values across the entire filter.", start)
            })?;
            let value = self.value()?;
            field
                .add(value, self.today, &mut any)
                .map_err(|message| self.error(message, start))?;
            let end = self.at;
            if matches!(field, Field::Presence(_))
                && let Some(TaskFilterPredicate::Date {
                    field: TaskDateField::Custom(id),
                    ..
                }) = any.last()
            {
                reference(end - usize::from(self.chars[start] == '"'), *id);
            }
            self.skip_space();
            if self.consume(',') {
                alternatives += 1;
                if alternatives == MAX_ALTERNATIVES {
                    return Err(self.error("Use at most 16 values in one filter term.", end));
                }
                continue;
            }
            if self.at == end && self.peek().is_some() {
                return Err(TaskFilterError {
                    message: "Separate filters with a space or values with a comma.",
                    start: self.at,
                    end: self.at + 1,
                });
            }
            return Ok(TaskFilterClause { negated, any });
        }
    }

    fn value(&mut self) -> Result<String, TaskFilterError> {
        let start = self.at;
        let value = if self.consume('"') {
            let value = self.take(|c| c != '"');
            if !self.consume('"') {
                return Err(self.error("Close the quoted filter value.", start));
            }
            value
        } else {
            self.take(|c| !c.is_whitespace() && !matches!(c, ',' | '"'))
        };
        if value.trim().is_empty() {
            return Err(self.error("Enter a filter value.", start));
        }
        Ok(value)
    }
}

fn assignee(value: String) -> Result<AssigneeTest, &'static str> {
    if value == "@me" {
        return Ok(AssigneeTest::Me);
    }
    if value.starts_with('@') || value.contains('\0') {
        return Err("Enter a username or @me.");
    }
    Ok(AssigneeTest::Username(value))
}

fn field_id(value: &str) -> Option<Uuid> {
    let id = Uuid::try_parse(value).ok()?;
    (id.get_variant() == Variant::RFC4122
        && id.get_version() == Some(Version::SortRand)
        && id.to_string() == value)
        .then_some(id)
}

fn comparison(value: &str) -> (TaskComparison, &str) {
    [
        ("<=", TaskComparison::LessOrEqual),
        (">=", TaskComparison::GreaterOrEqual),
        ("<", TaskComparison::Less),
        (">", TaskComparison::Greater),
        ("=", TaskComparison::Equal),
    ]
    .into_iter()
    .find_map(|(prefix, comparison)| value.strip_prefix(prefix).map(|value| (comparison, value)))
    .unwrap_or((TaskComparison::Equal, value))
}

fn number_test(value: &str) -> Result<(TaskComparison, f64), &'static str> {
    let (comparison, numeric) = comparison(value);
    let value = numeric
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .ok_or("Enter a finite number with an optional comparison operator.")?;
    Ok((comparison, value))
}

fn date_test(value: &str, today: Date) -> Result<TaskDateTest, &'static str> {
    let (comparison, value) = comparison(value);
    let date = match value.strip_prefix("@today") {
        Some("") => today,
        Some(offset) => relative_date(today, offset)?,
        None => iso_date(value)?,
    };
    if !(1..=9999).contains(&date.year()) {
        return Err("Choose a date between years 0001 and 9999.");
    }
    Ok(TaskDateTest::Compare { comparison, date })
}

fn relative_date(today: Date, offset: &str) -> Result<Date, &'static str> {
    let (negative, offset) = if let Some(offset) = offset.strip_prefix('-') {
        (true, offset)
    } else if let Some(offset) = offset.strip_prefix('+') {
        (false, offset)
    } else {
        return Err("Use @today, @today+Nd or @today-Nd.");
    };
    let days = offset
        .strip_suffix('d')
        .filter(|digits| digits.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|digits| digits.parse::<u32>().ok())
        .filter(|days| *days <= MAX_RELATIVE_DAYS)
        .ok_or("Use a relative offset from 0 to 10000 days.")?;
    let days = i64::from(days);
    today
        .checked_add(Span::new().days(if negative { -days } else { days }))
        .map_err(|_| "Choose a date between years 0001 and 9999.")
}

fn iso_date(value: &str) -> Result<Date, &'static str> {
    let bytes = value.as_bytes();
    if bytes.len() != 10
        || !bytes.iter().enumerate().all(|(at, byte)| {
            if matches!(at, 4 | 7) {
                *byte == b'-'
            } else {
                byte.is_ascii_digit()
            }
        })
    {
        return Err("Enter a date as YYYY-MM-DD or use @today with an optional day offset.");
    }
    value.parse().map_err(|_| "Enter a valid calendar date.")
}

#[cfg(test)]
mod tests {
    use super::*;

    use jiff::civil::date;

    #[test]
    fn number_filters_use_stable_field_ids_and_finite_values() -> Result<(), TaskFilterError> {
        let today = date(2028, 2, 29);
        let id = "018D0000-0000-7000-8000-0000000000A1";
        let field = Uuid::parse_str(id).expect("field UUID");
        let filter = TaskFilter::parse(&format!("-NUMBER.{id}:>=3,<-0.25"), today)?;
        let clause = &filter.clauses()[0];
        assert!(clause.negated);
        assert_eq!(
            clause.any,
            [
                TaskFilterPredicate::Number {
                    field,
                    comparison: TaskComparison::GreaterOrEqual,
                    value: 3.0
                },
                TaskFilterPredicate::Number {
                    field,
                    comparison: TaskComparison::Less,
                    value: -0.25
                },
            ]
        );
        assert_eq!(
            filter.field_references().collect::<Vec<_>>(),
            [(field, FieldType::Number); 2]
        );
        for query in [
            format!("number.{id}:NaN"),
            format!("number.{id}:>=1e999"),
            format!("number.{}:0", id.replace('-', "")),
            "number.018d0000-0000-4000-8000-0000000000a1:3".into(),
        ] {
            assert!(TaskFilter::parse(&query, today).is_err(), "{query}");
        }
        Ok(())
    }

    #[test]
    fn estimate_filters_use_finite_numbers_and_presence() -> Result<(), TaskFilterError> {
        let today = date(2028, 2, 29);
        let filter = TaskFilter::parse("-Estimate:>3,0,=2.5 has:ESTIMATE no:estimate", today)?;
        assert_eq!(filter.field_references().count(), 0);
        assert!(filter.clauses()[0].negated);
        assert_eq!(
            filter.clauses()[0].any,
            [
                TaskFilterPredicate::Estimate {
                    comparison: TaskComparison::Greater,
                    value: 3.0
                },
                TaskFilterPredicate::Estimate {
                    comparison: TaskComparison::Equal,
                    value: 0.0
                },
                TaskFilterPredicate::Estimate {
                    comparison: TaskComparison::Equal,
                    value: 2.5
                },
            ]
        );
        assert_eq!(
            filter.clauses()[1].any,
            [TaskFilterPredicate::EstimatePresent(true)]
        );
        assert_eq!(
            filter.clauses()[2].any,
            [TaskFilterPredicate::EstimatePresent(false)]
        );
        for query in [
            "estimate:NaN",
            "estimate:>=1e999",
            "estimate:>",
            "estimate:!=3",
        ] {
            let err = TaskFilter::parse(query, today).expect_err(query);
            assert_eq!((err.start, err.end), (9, query.len()));
        }
        Ok(())
    }

    #[test]
    fn custom_date_filters_share_utc_comparisons_and_presence() -> Result<(), TaskFilterError> {
        let at: Timestamp = "2028-03-01T00:30:00+01:00".parse().expect("timestamp");
        let id = "018D0000-0000-7000-8000-0000000000A1";
        let field = Uuid::parse_str(id).expect("field UUID");
        let filter =
            TaskFilter::parse_at(&format!("-DATE.{id}:<@today,>=@today+1d no:DATE.{id}"), at)?;
        let clauses = filter.clauses();
        assert!(clauses[0].negated);
        assert_eq!(
            clauses[0].any,
            [
                TaskFilterPredicate::Date {
                    field: TaskDateField::Custom(field),
                    test: TaskDateTest::Compare {
                        comparison: TaskComparison::Less,
                        date: date(2028, 2, 29),
                    },
                },
                TaskFilterPredicate::Date {
                    field: TaskDateField::Custom(field),
                    test: TaskDateTest::Compare {
                        comparison: TaskComparison::GreaterOrEqual,
                        date: date(2028, 3, 1),
                    },
                },
            ]
        );
        assert_eq!(
            clauses[1].any,
            [TaskFilterPredicate::Date {
                field: TaskDateField::Custom(field),
                test: TaskDateTest::Present(false),
            }]
        );
        assert_eq!(
            filter.field_references().collect::<Vec<_>>(),
            [(field, FieldType::Date); 3]
        );
        for query in [
            format!("date.{id}:2027-02-29"),
            format!("date.{id}:>@today+10001d"),
            format!("has:date.{}", id.replace('-', "")),
            "date.018d0000-0000-4000-8000-0000000000a1:2028-02-29".into(),
        ] {
            assert!(TaskFilter::parse_at(&query, at).is_err(), "{query}");
        }
        Ok(())
    }

    #[test]
    fn iteration_clauses_use_the_supplied_day_and_reject_unknown_choices()
    -> Result<(), TaskFilterError> {
        let today = date(2028, 2, 29);
        let filter = TaskFilter::parse("-iteration:@current,@NEXT iteration:@previous", today)?;
        assert!(filter.clauses()[0].negated);
        assert_eq!(
            filter.clauses()[0].any,
            [
                TaskFilterPredicate::Iteration {
                    relative: TaskIteration::Current,
                    today
                },
                TaskFilterPredicate::Iteration {
                    relative: TaskIteration::Next,
                    today
                },
            ]
        );
        assert_eq!(
            filter.clauses()[1].any,
            [TaskFilterPredicate::Iteration {
                relative: TaskIteration::Previous,
                today
            }]
        );
        assert!(TaskFilter::parse("iteration:current", today).is_err());
        Ok(())
    }

    #[test]
    fn limits_filter_terms_and_values_before_combining_duplicates() {
        let today = date(2028, 2, 29);
        let terms = |count| vec!["status:done"; count].join(" ");
        let alternatives = |count| format!("iteration:{}", vec!["@next"; count].join(","));
        let repeated = TaskFilter::parse(&terms(MAX_TERMS), today).unwrap();
        assert_eq!(repeated.clauses().len(), 1);
        let repeated = TaskFilter::parse(&alternatives(MAX_ALTERNATIVES), today).unwrap();
        assert_eq!(repeated.clauses()[0].any.len(), 1);
        assert!(TaskFilter::parse(&terms(MAX_TERMS + 1), today).is_err());
        assert!(TaskFilter::parse(&alternatives(MAX_ALTERNATIVES + 1), today).is_err());
        let groups = vec![alternatives(MAX_ALTERNATIVES); MAX_VALUES / MAX_ALTERNATIVES];
        assert!(TaskFilter::parse(&groups.join(" "), today).is_ok());
        assert!(TaskFilter::parse(&format!("{} status:done", groups.join(" ")), today).is_err());
    }

    #[test]
    fn groups_quoted_values_and_negates_the_whole_clause() -> Result<(), TaskFilterError> {
        let filter = TaskFilter::parse(
            r#"-status:todo, "In Progress" priority:high,urgent is:open is:done"#,
            date(2028, 3, 1),
        )?;
        assert_eq!(
            filter.clauses(),
            [
                TaskFilterClause {
                    negated: true,
                    any: vec![
                        TaskFilterPredicate::Status(TaskStatus::Todo),
                        TaskFilterPredicate::Status(TaskStatus::InProgress),
                    ],
                },
                TaskFilterClause {
                    negated: false,
                    any: vec![
                        TaskFilterPredicate::Priority(Priority::High),
                        TaskFilterPredicate::Priority(Priority::Urgent),
                    ],
                },
                TaskFilterClause {
                    negated: false,
                    any: vec![
                        TaskFilterPredicate::Status(TaskStatus::Todo),
                        TaskFilterPredicate::Status(TaskStatus::InProgress),
                    ],
                },
                TaskFilterClause {
                    negated: false,
                    any: vec![TaskFilterPredicate::Status(TaskStatus::Done)],
                },
            ]
        );
        assert!(
            TaskFilter::parse(" \t\n", date(2028, 3, 1))?
                .clauses()
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn names_keep_case_and_quotes_group_alternatives() -> Result<(), TaskFilterError> {
        let query = r#"LABEL:Work,"Café, V2" -Goal:"Launch V1",Other has:LABEL,goal no:goal"#;
        let filter = TaskFilter::parse(query, date(2028, 3, 1))?;
        assert_eq!(
            filter.clauses(),
            [
                TaskFilterClause {
                    negated: false,
                    any: vec![TaskFilterPredicate::Label(TaskNameTest::Any(vec![
                        "Work".into(),
                        "Café, V2".into()
                    ]))],
                },
                TaskFilterClause {
                    negated: true,
                    any: vec![TaskFilterPredicate::Goal(TaskNameTest::Any(vec![
                        "Launch V1".into(),
                        "Other".into()
                    ]))],
                },
                TaskFilterClause {
                    negated: false,
                    any: vec![
                        TaskFilterPredicate::Label(TaskNameTest::Present(true)),
                        TaskFilterPredicate::Goal(TaskNameTest::Present(true))
                    ],
                },
                TaskFilterClause {
                    negated: false,
                    any: vec![TaskFilterPredicate::Goal(TaskNameTest::Present(false))],
                },
            ]
        );
        Ok(())
    }

    #[test]
    fn assignees_are_usernames_or_the_account_that_reads() -> Result<(), TaskFilterError> {
        let today = date(2028, 3, 1);
        let account = Uuid::from_u128(1);
        let filter = TaskFilter::parse(r#"assignee:@Me,"Sam Lee" -has:assignee"#, today)?;
        let test = |test| TaskFilterPredicate::Assignee(test);
        let sam = test(AssigneeTest::Username("sam lee".into()));
        assert_eq!(
            filter.clauses()[0].any,
            [test(AssigneeTest::Me), sam.clone()]
        );
        assert!(filter.clauses()[1].negated);
        assert_eq!(filter.clauses()[1].any, [test(AssigneeTest::Present(true))]);
        assert_eq!(
            filter.seen_by(account).clauses()[0].any,
            [test(AssigneeTest::Account(account)), sam]
        );
        assert!(TaskFilter::parse("assignee:@team", today).is_err());
        Ok(())
    }

    #[test]
    fn retains_presence_and_comparison_as_distinct_tests() -> Result<(), TaskFilterError> {
        let filter = TaskFilter::parse(
            "no:start has:due -due:<=@today-1d start:>=2028-02-29",
            date(2028, 3, 1),
        )?;
        assert_eq!(
            filter.clauses(),
            [
                TaskFilterClause {
                    negated: false,
                    any: vec![TaskFilterPredicate::Date {
                        field: TaskDateField::Start,
                        test: TaskDateTest::Present(false),
                    }],
                },
                TaskFilterClause {
                    negated: false,
                    any: vec![TaskFilterPredicate::Date {
                        field: TaskDateField::Due,
                        test: TaskDateTest::Present(true),
                    }],
                },
                TaskFilterClause {
                    negated: true,
                    any: vec![TaskFilterPredicate::Date {
                        field: TaskDateField::Due,
                        test: TaskDateTest::Compare {
                            comparison: TaskComparison::LessOrEqual,
                            date: date(2028, 2, 29),
                        },
                    }],
                },
                TaskFilterClause {
                    negated: false,
                    any: vec![TaskFilterPredicate::Date {
                        field: TaskDateField::Start,
                        test: TaskDateTest::Compare {
                            comparison: TaskComparison::GreaterOrEqual,
                            date: date(2028, 2, 29),
                        },
                    }],
                },
            ]
        );
        Ok(())
    }

    #[test]
    fn resolves_civil_dates_and_checks_bounds() -> Result<(), TaskFilterError> {
        let leap_day = date(2028, 2, 29);
        for (query, comparison, expected) in [
            ("due:2028-02-29", TaskComparison::Equal, leap_day),
            ("due:=@today", TaskComparison::Equal, leap_day),
            ("due:>@today+1d", TaskComparison::Greater, date(2028, 3, 1)),
            ("due:<@today-1d", TaskComparison::Less, date(2028, 2, 28)),
            ("due:0001-01-01", TaskComparison::Equal, date(1, 1, 1)),
            ("due:9999-12-31", TaskComparison::Equal, date(9999, 12, 31)),
        ] {
            let parsed = TaskFilter::parse(query, leap_day)?;
            assert_eq!(
                parsed.clauses()[0].any,
                [TaskFilterPredicate::Date {
                    field: TaskDateField::Due,
                    test: TaskDateTest::Compare {
                        comparison,
                        date: expected
                    },
                }],
                "{query}"
            );
        }
        for (query, today) in [
            ("due:2027-02-29", leap_day),
            ("due:2028-2-29", leap_day),
            ("due:0000-01-01", leap_day),
            ("due:@today+10001d", leap_day),
            ("due:@today++1d", leap_day),
            ("due:@today-1d", date(1, 1, 1)),
            ("due:@today+1d", date(9999, 12, 31)),
        ] {
            assert!(TaskFilter::parse(query, today).is_err(), "{query}");
        }
        Ok(())
    }

    #[test]
    fn points_to_the_malformed_or_unsupported_input() {
        let today = date(2028, 2, 29);
        for (query, span, message) in [
            (
                r#"status:"é😀""#,
                (7, 11),
                "Choose Todo, In Progress or Done.",
            ),
            (
                r#"status:"In, Progress""#,
                (7, 21),
                "Choose Todo, In Progress or Done.",
            ),
            (
                r#"status:"In Progress"#,
                (7, 19),
                "Close the quoted filter value.",
            ),
            (
                r#"status:"Done"priority:low"#,
                (13, 14),
                "Separate filters with a space or values with a comma.",
            ),
            (
                "label:É,\0",
                (8, 9),
                "Remove null characters from the name.",
            ),
            (r#"goal:" ""#, (5, 8), "Enter a filter value."),
            ("label:É,", (8, 8), "Enter a filter value."),
            ("status:todo,", (12, 12), "Enter a filter value."),
            ("status:todo,,done", (12, 13), "Enter a filter value."),
            (
                "status:todo,priority:low",
                (12, 24),
                "Choose Todo, In Progress or Done.",
            ),
            (
                "priority:high é😀:x",
                (14, 16),
                "This task filter field is unsupported.",
            ),
            (
                "has:unknowns",
                (4, 12),
                "Choose start, due, estimate, label, goal, assignee or date.<field-uuid> for a presence check.",
            ),
            (
                "labels:work",
                (0, 6),
                "This task filter field is unsupported.",
            ),
            (
                "due:<",
                (4, 5),
                "Enter a date as YYYY-MM-DD or use @today with an optional day offset.",
            ),
        ] {
            let error = TaskFilter::parse(query, today).expect_err(query);
            assert_eq!(
                (error.start, error.end, error.message),
                (span.0, span.1, message),
                "{query}"
            );
        }
        let long = " ".repeat(MAX_QUERY_CHARS + 1);
        let error = TaskFilter::parse(&long, today).expect_err("query too long");
        assert_eq!(
            (error.start, error.end),
            (MAX_QUERY_CHARS, MAX_QUERY_CHARS + 1)
        );
    }
}
