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
            .search(owner, SearchQuery::parse(text)?, page)
            .await
    }
}
