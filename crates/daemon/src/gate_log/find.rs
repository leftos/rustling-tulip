//! What a search of a gate log matches: a line's text and the query folded
//! a character at a time, as the native client's viewer folds them, so both
//! find the same places.

/// The most matches one search answers with.
pub(crate) const MAX_MATCHES: usize = 1000;

/// `text` with every character lower-cased on its own.
fn fold(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).collect()
}

/// A query folded once, to be looked for in many lines.
pub(crate) struct Needle(String);

impl Needle {
    /// The needle of `query`; `None` for an empty one, which matches nothing.
    pub(crate) fn new(query: &str) -> Option<Self> {
        (!query.is_empty()).then(|| Self(fold(query)))
    }

    /// Whether `text` holds the query without regard to case.
    pub(crate) fn is_in(&self, text: &str) -> bool {
        fold(text).contains(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn holds(text: &str, query: &str) -> bool {
        Needle::new(query).is_some_and(|needle| needle.is_in(text))
    }

    #[test]
    fn the_match_takes_no_account_of_case() {
        assert!(holds("Disk Full", "disk full"));
        assert!(holds("disk full", "DISK"));
        assert!(holds("ÜBER größe", "über GRÖ"));
        assert!(!holds("disk full", "disks"));
    }

    #[test]
    fn each_character_is_folded_on_its_own() {
        assert_eq!(fold("İ"), "i\u{307}", "one character folds to two");
        assert!(holds("İ", "i"));
        assert!(holds("stra\u{1e9e}e", "straße"));
        assert!(holds("STRAẞE", "straße"));
        assert!(!holds("STRASSE", "straße"), "ß is not folded to ss");
        assert!(!holds("straße", "strasse"));
    }

    #[test]
    fn an_empty_query_matches_nothing() {
        assert!(Needle::new("").is_none());
    }
}
