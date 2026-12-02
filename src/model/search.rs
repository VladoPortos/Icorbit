//! Partial-name search across every item.

use super::item::{Item, ItemId};

/// Match quality: prefix 6, word start 4, substring 2, subsequence 1 (scaled ×2 to stay integral).
fn score(name: &str, q: &str) -> Option<u8> {
    if name.starts_with(q) {
        return Some(6);
    }
    let word_start = name.match_indices(q).any(|(i, _)| {
        name[..i]
            .chars()
            .next_back()
            .is_some_and(|c| !c.is_alphanumeric())
    });
    if word_start {
        return Some(4);
    }
    if name.contains(q) {
        return Some(2);
    }
    let mut chars = name.chars();
    q.chars()
        .filter(|c| !c.is_whitespace())
        .all(|qc| chars.any(|c| c == qc))
        .then_some(1)
}

/// Items whose name matches `query`, best first; ties by usage, then insertion order.
pub fn search(items: &[Item], query: &str) -> Vec<ItemId> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<(u8, &Item)> = items
        .iter()
        .filter_map(|i| score(&i.name.to_lowercase(), &q).map(|s| (s, i)))
        .collect();
    hits.sort_by(|(sa, a), (sb, b)| {
        sb.cmp(sa)
            .then(b.usage.count.cmp(&a.usage.count))
            .then(a.added_seq.cmp(&b.added_seq))
    });
    hits.into_iter().map(|(_, i)| i.id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::item::{GroupId, IconSource, Item, ItemId, Target, Usage};
    use std::path::PathBuf;
    use std::time::Instant;

    fn item(id: u64, name: &str) -> Item {
        Item {
            id: ItemId(id),
            name: name.into(),
            target: Target::Path {
                path: PathBuf::from(format!("C:/{id}")),
            },
            icon: IconSource::None,
            custom_icon: None,
            group: if id.is_multiple_of(2) {
                Some(GroupId::new("games"))
            } else {
                None
            },
            pinned_slot: None,
            usage: Usage::default(),
            added_seq: id,
            origin: None,
            path_is_dir: None,
            missing: false,
        }
    }

    #[test]
    fn search_partial_case_insensitive_and_prefix_first() {
        let items = vec![
            item(1, "Fun Tools"),
            item(2, "Unity Hub"),
            item(3, "OBS Studio"),
            item(4, "Obsidian"),
            item(5, "Blender"),
            item(6, "My Unreal"),
        ];
        let r = search(&items, "un");
        assert_eq!(r, vec![ItemId(2), ItemId(6), ItemId(1)]);
        let r = search(&items, "OBS");
        assert_eq!(r, vec![ItemId(3), ItemId(4)]);
        assert_eq!(search(&items, "bldr"), vec![ItemId(5)], "subsequence match");
        assert!(search(&items, "zzz").is_empty());
        assert!(search(&items, "  ").is_empty());
    }

    #[test]
    fn search_ties_break_by_usage_then_added() {
        let mut items = vec![item(1, "Alpha"), item(2, "Alpine"), item(3, "Alps")];
        items[2].usage.count = 4;
        assert_eq!(search(&items, "al"), vec![ItemId(3), ItemId(1), ItemId(2)]);
    }

    #[test]
    #[ignore = "perf: run with --release -- --ignored"]
    fn large_collection_is_fast() {
        let items: Vec<Item> = (0..5000)
            .map(|i| item(i, &format!("Application number {i}")))
            .collect();
        let c = crate::model::store::Collection {
            items: items.clone(),
            ..Default::default()
        };
        let t = Instant::now();
        let _ = crate::model::ranking::frequent(&c, 10);
        assert!(
            t.elapsed().as_millis() < 5,
            "frequent took {:?}",
            t.elapsed()
        );
        let t = Instant::now();
        let r = search(&items, "number 49");
        assert!(t.elapsed().as_millis() < 5, "search took {:?}", t.elapsed());
        assert!(!r.is_empty());
    }
}
