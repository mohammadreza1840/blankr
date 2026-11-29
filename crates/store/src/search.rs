//! Finding an entry: plain text first, then a forgiving match; `/…/` searches with a
//! regular expression.

use crate::clipboard::Item;

/// The entries matching `query`, keeping their order. Exact matches come first when only
/// some entries match loosely.
pub fn filter<'a>(items: &'a [Item], query: &str) -> Vec<&'a Item> {
    let query = query.trim();
    if query.is_empty() {
        return items.iter().collect();
    }
    if let Some(pattern) = query.strip_prefix('/').and_then(|q| q.strip_suffix('/')).filter(|p| !p.is_empty()) {
        return match regex_lite::Regex::new(&format!("(?i){pattern}")) {
            Ok(regex) => items.iter().filter(|i| regex.is_match(&i.text)).collect(),
            Err(_) => Vec::new(),
        };
    }
    let needle = query.to_lowercase();
    let exact: Vec<&Item> = items.iter().filter(|i| i.text.to_lowercase().contains(&needle)).collect();
    if !exact.is_empty() {
        return exact;
    }
    // Loose matching only looks at the start of an entry; across a long text almost
    // any query would "match".
    items.iter().filter(|i| subsequence(&i.title.to_lowercase(), &needle)).collect()
}

/// Whether the characters of `needle` appear in `haystack` in order.
fn subsequence(haystack: &str, needle: &str) -> bool {
    let mut rest = haystack.chars();
    needle.chars().filter(|c| !c.is_whitespace()).all(|c| rest.any(|h| h == c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::Kind;

    fn item(id: i64, text: &str) -> Item {
        Item {
            id,
            kind: Kind::Text,
            title: text.into(),
            text: text.into(),
            app_id: None,
            app_name: None,
            first_copied: 0,
            last_copied: 0,
            copies: 1,
            pin: None,
            bytes: 0,
        }
    }

    #[test]
    fn matches_exactly_then_loosely_then_by_pattern() {
        let items = [item(1, "Hello World"), item(2, "help wanted"), item(3, "other 42")];
        let ids = |q: &str| filter(&items, q).iter().map(|i| i.id).collect::<Vec<_>>();
        assert_eq!(ids(""), [1, 2, 3]);
        assert_eq!(ids("HEL"), [1, 2]);
        assert_eq!(ids("hlwd"), [1, 2]);
        assert_eq!(ids("hlwrd"), [1]);
        assert_eq!(ids(r"/\d+$/"), [3]);
        assert_eq!(ids("/(/"), [] as [i64; 0]);
        assert_eq!(ids("zzz"), [] as [i64; 0]);
    }
}
