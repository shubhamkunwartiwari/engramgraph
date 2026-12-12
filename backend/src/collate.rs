//! `a.localeCompare(b)` with the default locale and options: ICU root collation, tertiary strength,
//! non-ignorable punctuation (what V8 uses for `localeCompare` without arguments).

use std::cmp::Ordering;
use std::sync::OnceLock;

use icu_collator::{CollatorBorrowed, CollatorPreferences};

fn collator() -> &'static CollatorBorrowed<'static> {
    static COLLATOR: OnceLock<CollatorBorrowed<'static>> = OnceLock::new();
    COLLATOR.get_or_init(|| {
        CollatorBorrowed::try_new(CollatorPreferences::default(), Default::default())
            .expect("root collation data is compiled in")
    })
}

/// Equivalent of JS `a.localeCompare(b)`, returned as an `Ordering`.
pub fn locale_compare(a: &str, b: &str) -> Ordering {
    collator().compare(a, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_node_localecompare_samples() {
        // node -e "console.log(['node_a','node1','Node','node'].sort((a,b)=>a.localeCompare(b)))"
        // => [ 'node', 'Node', 'node_a', 'node1' ]
        let mut v = vec!["node_a", "node1", "Node", "node"];
        v.sort_by(|a, b| locale_compare(a, b));
        assert_eq!(v, vec!["node", "Node", "node_a", "node1"]);
    }
}
