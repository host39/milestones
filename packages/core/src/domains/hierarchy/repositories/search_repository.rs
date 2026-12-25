use async_trait::async_trait;
use uuid::Uuid;

use crate::{DomainResult, PaginatedResult, PaginationOptions, SearchHit, SearchQuery};

#[async_trait]
pub trait SearchRepository: Send + Sync {
    async fn search(
        &self,
        owner: Uuid,
        query: SearchQuery,
        projects: Option<&[Uuid]>,
        include_goals: bool,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<SearchHit>>;
}
