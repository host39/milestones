use unicode_normalization::char::is_combining_mark;
use uuid::Uuid;

use crate::{DomainError, DomainResult, title_key};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SearchTarget {
    Goal,
    Project,
    Task { project_id: Uuid },
}

#[derive(Debug, Eq, PartialEq)]
pub struct SearchHit {
    pub target: SearchTarget,
    pub id: Uuid,
    pub title: String,
    pub revision: i64,
}

#[derive(Debug, Eq, PartialEq)]
pub struct SearchQuery(Vec<String>);

// Preserve marks attached to non-Latin letters. Punctuation always separates
// words, including characters with special meaning to a full-text engine.
pub fn search_words(text: &str) -> Vec<String> {
    title_key(text)
        .split(|ch: char| !ch.is_alphanumeric() && !is_combining_mark(ch))
        .map(|word| word.trim_start_matches(is_combining_mark))
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

impl SearchQuery {
    pub const MAX_PREFIX: usize = 64;

    pub fn parse(text: &str) -> DomainResult<Self> {
        if text.chars().count() > 256 || text.chars().any(char::is_control) {
            return Err(DomainError::validation(
                "Enter up to 256 characters without control characters.",
            )
            .with_field("q"));
        }
        let mut words = search_words(text);
        if !(1..=8).contains(&words.len())
            || words
                .iter()
                .any(|word| word.chars().count() > Self::MAX_PREFIX)
        {
            return Err(DomainError::validation(
                "Enter one to eight words of up to 64 characters each.",
            )
            .with_field("q"));
        }
        words.sort_unstable();
        words.dedup();
        Ok(Self(words))
    }

    pub fn prefixes(&self) -> &[String] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_and_documents_share_word_boundaries() -> DomainResult<()> {
        let query = SearchQuery::parse("CAFÉ, cafe\u{301}:Straße* / का #42")?;
        assert_eq!(query.prefixes(), ["42", "cafe", "strasse", "का"]);
        assert_eq!(search_words("one-two_‘three’"), ["one", "two", "three"]);
        assert_eq!(search_words("क का"), ["क", "का"]);
        Ok(())
    }

    #[test]
    fn queries_have_bounded_input_and_prefixes() {
        for text in [
            "",
            " ",
            "!!!",
            "\u{301}",
            "hello\0",
            "hello\nworld",
            "1 2 3 4 5 6 7 8 9",
        ] {
            assert!(SearchQuery::parse(text).is_err());
        }
        assert!(SearchQuery::parse(&"ß".repeat(33)).is_err());
        assert!(SearchQuery::parse(&"ß".repeat(32)).is_ok());
        assert!(SearchQuery::parse(&format!("a{}", " ".repeat(256))).is_err());
        assert!(SearchQuery::parse(&format!("a{}", " ".repeat(255))).is_ok());
    }
}
