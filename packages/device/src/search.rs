use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::HashMap;

use async_trait::async_trait;
use milestones_core::{
    DomainResult, PaginatedResult, PaginationOptions, Record, SearchHit, SearchQuery,
    SearchRepository, SearchTarget, search_words,
};
use uuid::Uuid;

use crate::store::{Data, Store, is_live, page};

const TITLE: u32 = 3;
const LABEL: u32 = 2;
const BODY: u32 = 1;

/// The folded words of a record, sorted, so that a prefix is found without reading all of them.
struct Words {
    record: Record,
    title: Vec<String>,
    body: Vec<String>,
}

/// Kept between searches. An entry is only used for the exact revision it was made from.
#[derive(Default)]
pub(crate) struct Index(RefCell<HashMap<Uuid, Words>>);

struct Hit<'a> {
    score: u32,
    kind: u8,
    target: SearchTarget,
    title: &'a str,
    record: &'a Record,
}

fn words(text: &str) -> Vec<String> {
    let mut words = search_words(text);
    for word in &mut words {
        if let Some((end, _)) = word.char_indices().nth(SearchQuery::MAX_PREFIX) {
            word.truncate(end);
        }
    }
    words.sort_unstable();
    words.dedup();
    words
}

fn has_prefix(words: &[String], prefix: &str) -> bool {
    let at = words.partition_point(|word| word.as_str() < prefix);
    words.get(at).is_some_and(|word| word.starts_with(prefix))
}

impl Index {
    pub fn clear(&self) {
        self.0.borrow_mut().clear();
    }

    /// The best place of every prefix added up, or `None` when one of them is nowhere.
    fn score(
        &self,
        query: &SearchQuery,
        record: &Record,
        title: &str,
        body: impl FnOnce() -> String,
        labels: &[&[String]],
    ) -> Option<u32> {
        let mut index = self.0.borrow_mut();
        if index
            .get(&record.id())
            .is_none_or(|words| words.record != *record)
        {
            index.insert(
                record.id(),
                Words {
                    record: *record,
                    title: words(title),
                    body: words(&body()),
                },
            );
        }
        let entry = index.get(&record.id())?;
        query
            .prefixes()
            .iter()
            .map(|prefix| {
                if has_prefix(&entry.title, prefix) {
                    Some(TITLE)
                } else if labels.iter().any(|label| has_prefix(label, prefix)) {
                    Some(LABEL)
                } else {
                    has_prefix(&entry.body, prefix).then_some(BODY)
                }
            })
            .sum()
    }
}

impl Data {
    fn label_words(&self, owner: Uuid) -> HashMap<Uuid, Vec<String>> {
        self.labels
            .values()
            .filter(|label| is_live(label.record(), owner))
            .map(|label| (label.id(), words(label.name())))
            .collect()
    }

    fn hits(&self, owner: Uuid, query: &SearchQuery) -> Vec<Hit<'_>> {
        let mut hits = Vec::new();
        for goal in self.goals.values() {
            if is_live(goal.record(), owner)
                && let Some(score) = self.index.score(
                    query,
                    goal.record(),
                    goal.title(),
                    || goal.presentation().description.clone(),
                    &[],
                )
            {
                hits.push(Hit {
                    score,
                    kind: 1,
                    target: SearchTarget::Goal,
                    title: goal.title(),
                    record: goal.record(),
                });
            }
        }
        for row in self.projects.values() {
            let fields = row.header.fields();
            if is_live(row.record(), owner)
                && !fields.archived
                && let Some(score) = self.index.score(
                    query,
                    row.record(),
                    &fields.title,
                    || format!("{}\n{}", fields.presentation.description, fields.readme),
                    &[],
                )
            {
                hits.push(Hit {
                    score,
                    kind: 2,
                    target: SearchTarget::Project,
                    title: &fields.title,
                    record: row.record(),
                });
            }
        }
        self.task_hits(owner, query, &mut hits);
        hits
    }

    fn task_hits<'a>(&'a self, owner: Uuid, query: &SearchQuery, hits: &mut Vec<Hit<'a>>) {
        let names = self.label_words(owner);
        let mut labels: HashMap<Uuid, Vec<&[String]>> = HashMap::new();
        for row in self.assignments.values() {
            if is_live(row.record(), owner)
                && let Some(words) = names.get(&row.label_id())
            {
                labels.entry(row.scope().item_id).or_default().push(words);
            }
        }
        for row in self.work.values().filter(|row| row.is_task()) {
            let project_id = row.parent.project_id();
            let open = self
                .live_project(owner, project_id)
                .is_some_and(|project| !project.header.fields().archived);
            let fields = row.item.fields();
            if open
                && row.is_live()
                && let Some(score) = self.index.score(
                    query,
                    row.record(),
                    &fields.title,
                    || fields.details.description.clone(),
                    labels.get(&row.id()).map_or(&[], Vec::as_slice),
                )
            {
                hits.push(Hit {
                    score,
                    kind: 3,
                    target: SearchTarget::Task { project_id },
                    title: &fields.title,
                    record: row.record(),
                });
            }
        }
    }
}

#[async_trait]
impl SearchRepository for Store {
    async fn search(
        &self,
        owner: Uuid,
        query: SearchQuery,
        projects: Option<&[Uuid]>,
        include_goals: bool,
        options: PaginationOptions,
    ) -> DomainResult<PaginatedResult<SearchHit>> {
        Ok(self.read(|data| {
            let mut hits = data.hits(owner, &query);
            if let Some(projects) = projects {
                hits.retain(|hit| match hit.target {
                    SearchTarget::Goal => include_goals,
                    SearchTarget::Project => projects.contains(&hit.record.id()),
                    SearchTarget::Task { project_id } => projects.contains(&project_id),
                });
            }
            hits.sort_by_key(|hit| (Reverse(hit.score), hit.kind, hit.record.id()));
            page(hits, options, |hit| SearchHit {
                target: hit.target,
                id: hit.record.id(),
                title: hit.title.to_owned(),
                revision: hit.record.revision(),
            })
        }))
    }
}
