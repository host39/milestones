use crate::shared::constants::DEFAULT_PAGE_SIZE;

/// A slice of items plus the total count. Use in services that return pages.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PaginatedResult<T> {
    pub items: Vec<T>,
    pub total: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PaginationOptions {
    pub limit: u32,
    pub offset: u32,
}

impl Default for PaginationOptions {
    fn default() -> Self {
        Self {
            limit: DEFAULT_PAGE_SIZE,
            offset: 0,
        }
    }
}
