use async_trait::async_trait;
use uuid::Uuid;

use crate::{DomainResult, PaginatedResult, PaginationOptions, SearchHit, SearchQuery};

#[async_trait]
pub trait SearchRepository: Send + Sync {
    async fn search(
        &self,
        owner: Uuid,
        query: SearchQuery,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<SearchHit>>;
}
