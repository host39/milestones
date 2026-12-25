use std::sync::Arc;

use uuid::Uuid;

use crate::{
    DomainResult, PaginatedResult, PaginationOptions, SearchHit, SearchQuery, SearchRepository,
};

pub struct SearchService {
    repository: Arc<dyn SearchRepository>,
}

impl SearchService {
    pub fn new(repository: Arc<dyn SearchRepository>) -> Self {
        Self { repository }
    }

    pub async fn search(
        &self,
        owner: Uuid,
        text: &str,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<SearchHit>> {
        self.repository
            .search(owner, SearchQuery::parse(text)?, None, true, page)
            .await
    }

    pub async fn search_scoped(
        &self,
        owner: Uuid,
        text: &str,
        projects: &[Uuid],
        include_goals: bool,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<SearchHit>> {
        self.repository
            .search(
                owner,
                SearchQuery::parse(text)?,
                Some(projects),
                include_goals,
                page,
            )
            .await
    }
}
