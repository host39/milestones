//! Text that people write to each other.

const MAX_MESSAGE: usize = 2000;
/// Most people one text can mention.
const MAX_MENTIONS: usize = 50;

/// Trimmed text with plain line breaks, or `None` when it is too long or has control characters.
pub fn message(input: &str) -> Option<String> {
    let text = input.replace("\r\n", "\n");
    let text = text.trim_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}');
    let valid = text.chars().count() <= MAX_MESSAGE
        && !text
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'));
    valid.then(|| text.to_owned())
}

/// The usernames written as `@name`, in lower case and once each. An email address is not one.
pub fn mentions(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    for (at, _) in text.match_indices('@') {
        let inside_word = text[..at]
            .chars()
            .next_back()
            .is_some_and(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '.' | '-' | '+'));
        let name: String = text[at + 1..]
            .chars()
            .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
            .collect::<String>()
            .to_ascii_lowercase();
        if !inside_word && !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
        if names.len() == MAX_MENTIONS {
            break;
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mentions_are_names_after_an_at_sign() {
        assert_eq!(
            mentions("@Robin, ask @sam_lee. Then (@robin) or mail me@example.com, @ @@kim"),
            ["robin", "sam_lee", "kim"]
        );
        assert!(mentions("nobody").is_empty());
    }

    #[test]
    fn messages_are_trimmed_and_bounded() {
        assert_eq!(message(" a\r\nb ").as_deref(), Some("a\nb"));
        assert_eq!(message("a\u{7}"), None);
        assert_eq!(message("\u{feff}\n ").as_deref(), Some(""));
        assert_eq!(message("\u{feff} Hello \u{feff}").as_deref(), Some("Hello"));
        assert_eq!(
            message(&"é".repeat(2000)).map(|text| text.len()),
            Some(4000)
        );
        assert_eq!(message(&"é".repeat(2001)), None);
    }
}
