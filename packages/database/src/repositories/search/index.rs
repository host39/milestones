use async_trait::async_trait;
use milestones_core::{
    DomainError, DomainResult, Goal, Label, ProjectHeader, Record, SearchQuery, WorkHeader,
    WorkParent, search_words,
};
use sqlx::{Postgres, Sqlite, Transaction};

// ASCII words keep the engines' different tokenizers and query grammars out
// of matching. Hex preserves every UTF-8 prefix. No user text becomes syntax.
pub(super) fn encode(word: &str, token: &mut String) {
    const HEX: &[u8] = b"0123456789abcdef";
    token.push('x');
    for byte in word.bytes() {
        token.push(char::from(HEX[usize::from(byte >> 4)]));
        token.push(char::from(HEX[usize::from(byte & 15)]));
    }
}

pub(crate) fn terms(text: &str) -> String {
    let mut tokens = search_words(text);
    for word in &mut tokens {
        if let Some((end, _)) = word.char_indices().nth(SearchQuery::MAX_PREFIX) {
            word.truncate(end);
        }
    }
    tokens.sort_unstable();
    tokens.dedup();
    let mut result = String::new();
    for word in tokens {
        if !result.is_empty() {
            result.push(' ');
        }
        encode(&word, &mut result);
    }
    result
}

const CONTENT: &str = "INSERT INTO search_documents (owner_id, id, kind, weight, terms)
    VALUES ($1, $2, $3, 3, $4), ($1, $2, $3, 1, $5)
    ON CONFLICT (owner_id, id, weight) DO UPDATE SET terms = excluded.terms
    WHERE search_documents.terms <> excluded.terms";
const LABEL: &str = "INSERT INTO search_documents (owner_id, id, kind, weight, terms)
    VALUES ($1, $2, $3, 2, $4)
    ON CONFLICT (owner_id, id, weight) DO UPDATE SET terms = excluded.terms
    WHERE search_documents.terms <> excluded.terms";

#[async_trait]
pub(crate) trait SearchWriter: Send {
    async fn index_goal(&mut self, goal: &Goal) -> DomainResult<()> {
        self.index(
            goal.record(),
            "goal",
            goal.title(),
            Some(&goal.presentation().description),
        )
        .await
    }

    async fn index_project(&mut self, project: &ProjectHeader) -> DomainResult<()> {
        let fields = project.fields();
        let body = format!("{}\n{}", fields.presentation.description, fields.readme);
        self.index(project.record(), "project", &fields.title, Some(&body))
            .await
    }

    async fn index_work(&mut self, parent: WorkParent, item: &WorkHeader) -> DomainResult<()> {
        if matches!(parent, WorkParent::Project(_)) {
            let fields = item.fields();
            self.index(
                item.record(),
                "task",
                &fields.title,
                Some(&fields.details.description),
            )
            .await?;
        }
        Ok(())
    }

    async fn index_label(&mut self, label: &Label) -> DomainResult<()> {
        self.index(label.record(), "label", label.name(), None)
            .await
    }

    async fn index(
        &mut self,
        record: &Record,
        kind: &str,
        name: &str,
        body: Option<&str>,
    ) -> DomainResult<()>;
}

macro_rules! writer {
    ($db:ty) => {
        #[async_trait]
        impl SearchWriter for Transaction<'_, $db> {
            async fn index(
                &mut self,
                record: &Record,
                kind: &str,
                name: &str,
                body: Option<&str>,
            ) -> DomainResult<()> {
                // The records trigger also removes documents during cascades.
                if record.is_deleted() {
                    return Ok(());
                }
                let mut query = sqlx::query(if body.is_some() { CONTENT } else { LABEL })
                    .bind(record.owner())
                    .bind(record.id())
                    .bind(kind)
                    .bind(terms(name));
                if let Some(text) = body {
                    query = query.bind(terms(text));
                }
                query
                    .execute(&mut **self)
                    .await
                    .map_err(|err| DomainError::internal("database.search.index.failed", err))?;
                Ok(())
            }
        }
    };
}

writer!(Postgres);
writer!(Sqlite);
