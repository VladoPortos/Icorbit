//! Ordering of items for the Frequent view, categories and the fan.

use std::cmp::Ordering;

use super::item::{GroupId, Item, ItemId, Usage};
use super::store::Collection;

/// Most-used first; ties by most recent use, then by insertion order (stable).
fn by_usage(a: &Item, b: &Item) -> Ordering {
    b.usage
        .count
        .cmp(&a.usage.count)
        .then_with(|| b.usage.last_used.cmp(&a.usage.last_used))
        .then_with(|| a.added_seq.cmp(&b.added_seq))
}

fn ranked<'a>(items: impl Iterator<Item = &'a Item>) -> Vec<ItemId> {
    let mut v: Vec<&Item> = items.collect();
    v.sort_by(|a, b| by_usage(a, b));
    v.into_iter().map(|i| i.id).collect()
}

/// Frequent order ignoring any frozen arrangement: pinned items at their slots, the rest by usage.
fn live_frequent(c: &Collection, limit: usize) -> Vec<ItemId> {
    let mut pinned: Vec<&Item> = c.items.iter().filter(|i| i.pinned_slot.is_some()).collect();
    pinned.sort_by_key(|i| (i.pinned_slot, i.added_seq));
    let rest = ranked(c.items.iter().filter(|i| i.pinned_slot.is_none()));
    let len = limit.min(c.items.len());
    let mut slots: Vec<Option<ItemId>> = vec![None; len];
    let mut overflow = Vec::new();
    for p in &pinned {
        let s = usize::from(p.pinned_slot.unwrap_or(0));
        match slots.get_mut(s) {
            Some(slot @ None) => *slot = Some(p.id),
            _ => overflow.push(p.id),
        }
    }
    // Pinned items whose slot is out of range (or taken) stay visible in the last free slots.
    for id in overflow {
        if let Some(slot) = slots.iter_mut().rev().find(|s| s.is_none()) {
            *slot = Some(id);
        }
    }
    let mut rest = rest.into_iter();
    slots
        .into_iter()
        .filter_map(|s| s.or_else(|| rest.next()))
        .collect()
}

/// The Frequent view: top `limit` items. Never invents usage: without any, pinned items come
/// first, then insertion order.
pub fn frequent(c: &Collection, limit: usize) -> Vec<ItemId> {
    match (&c.frozen_order, c.settings.freeze) {
        (Some(order), true) => {
            let mut v: Vec<ItemId> = order
                .iter()
                .copied()
                .filter(|id| c.items.iter().any(|i| i.id == *id))
                .collect();
            let mut new: Vec<&Item> = c.items.iter().filter(|i| !order.contains(&i.id)).collect();
            new.sort_by_key(|i| i.added_seq);
            v.extend(new.into_iter().map(|i| i.id));
            v.truncate(limit);
            v
        }
        _ => live_frequent(c, limit),
    }
}

/// Freezes (or unfreezes) the Frequent arrangement at its current order.
pub fn set_freeze(c: &mut Collection, on: bool) {
    c.settings.freeze = on;
    c.frozen_order = on.then(|| live_frequent(c, usize::MAX));
}

pub fn category_items(c: &Collection, g: &GroupId) -> Vec<ItemId> {
    ranked(c.items.iter().filter(|i| i.group.as_ref() == Some(g)))
}

/// Last launch first, independent of pinning and the frozen Frequent order.
pub fn recent(c: &Collection) -> Vec<ItemId> {
    let mut items: Vec<_> = c
        .items
        .iter()
        .filter(|item| item.usage.last_used.is_some() && item.usage.count > 0)
        .collect();
    items.sort_by_key(|item| (std::cmp::Reverse(item.usage.last_used), item.added_seq));
    items.into_iter().map(|item| item.id).collect()
}

pub fn all_items(c: &Collection) -> Vec<ItemId> {
    ranked(c.items.iter())
}

pub fn reset_usage(c: &mut Collection) {
    for i in &mut c.items {
        i.usage = Usage::default();
    }
}

/// Visual left-to-right order for the fan: rank 0 in the centre, then alternating left/right.
pub fn fan_order(ranked: &[ItemId]) -> Vec<ItemId> {
    let left = ranked.iter().skip(1).step_by(2).rev();
    let right = ranked.iter().skip(2).step_by(2);
    left.chain(ranked.first()).chain(right).copied().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::item::{GroupId, IconSource, Item, ItemId, Target, Usage};
    use crate::model::store::Collection;
    use std::path::PathBuf;

    fn item(id: u64, count: u64, last: Option<i64>) -> Item {
        Item {
            id: ItemId(id),
            name: format!("i{id}"),
            target: Target::Path {
                path: PathBuf::from(format!("C:/{id}")),
            },
            icon: IconSource::None,
            custom_icon: None,
            group: None,
            pinned_slot: None,
            usage: Usage {
                count,
                last_used: last,
            },
            added_seq: id,
            origin: None,
            path_is_dir: None,
            missing: false,
        }
    }

    fn coll(items: Vec<Item>) -> Collection {
        Collection {
            items,
            ..Collection::default()
        }
    }

    fn ids(v: &[u64]) -> Vec<ItemId> {
        v.iter().map(|&i| ItemId(i)).collect()
    }

    #[test]
    fn recent_ignores_pins_and_never_used_items() {
        let mut c = Collection {
            items: vec![
                item(1, 21, Some(10)),
                item(2, 1, Some(12)),
                item(3, 0, None),
                item(4, 8, Some(12)),
            ],
            ..Default::default()
        };
        c.items[0].pinned_slot = Some(0);
        set_freeze(&mut c, true);
        assert_eq!(recent(&c), [ItemId(2), ItemId(4), ItemId(1)]);
        reset_usage(&mut c);
        assert!(recent(&c).is_empty());
    }

    #[test]
    fn frequent_orders_by_count_then_recency_then_added() {
        let c = coll(vec![
            item(1, 5, Some(100)),
            item(2, 9, Some(50)),
            item(3, 5, Some(200)),
            item(4, 5, Some(100)),
            item(5, 0, None),
        ]);
        assert_eq!(frequent(&c, 10), ids(&[2, 3, 1, 4, 5]));
    }

    #[test]
    fn frequent_without_usage_is_pinned_then_added_order() {
        let mut items = vec![item(1, 0, None), item(2, 0, None), item(3, 0, None)];
        items[2].pinned_slot = Some(0);
        let c = coll(items);
        assert_eq!(frequent(&c, 10), ids(&[3, 1, 2]));
        assert!(c.items.iter().all(|i| i.usage.count == 0));
    }

    #[test]
    fn pinned_slot_is_fixed_regardless_of_count() {
        let mut items = vec![item(1, 50, Some(1)), item(2, 40, Some(1)), item(3, 0, None)];
        items[2].pinned_slot = Some(1);
        let c = coll(items);
        assert_eq!(frequent(&c, 10), ids(&[1, 3, 2]));
        // a slot beyond the visible range still keeps a pinned item visible (at the end)
        let mut items = vec![item(1, 9, Some(1)), item(2, 8, Some(1)), item(3, 0, None)];
        items[2].pinned_slot = Some(7);
        assert_eq!(frequent(&coll(items), 2), ids(&[1, 3]));
    }

    #[test]
    fn freeze_returns_frozen_order_and_appends_new_items_at_end() {
        let mut c = coll(vec![item(1, 1, Some(1)), item(2, 5, Some(1))]);
        set_freeze(&mut c, true);
        assert!(c.settings.freeze);
        c.items[0].usage.count = 100;
        c.items.push(item(3, 50, Some(1)));
        assert_eq!(frequent(&c, 10), ids(&[2, 1, 3]));
        set_freeze(&mut c, false);
        assert_eq!(frequent(&c, 10), ids(&[1, 3, 2]));
    }

    #[test]
    fn frequent_respects_limit_setting() {
        let c = coll((1..=8).map(|i| item(i, i, Some(1))).collect());
        assert_eq!(frequent(&c, 3), ids(&[8, 7, 6]));
    }

    #[test]
    fn category_items_filters_group_and_ranks() {
        let mut items: Vec<Item> = (1..=4).map(|i| item(i, i, Some(1))).collect();
        items[0].group = Some(GroupId::new("games"));
        items[2].group = Some(GroupId::new("games"));
        let c = coll(items);
        assert_eq!(category_items(&c, &GroupId::new("games")), ids(&[3, 1]));
        assert_eq!(all_items(&c), ids(&[4, 3, 2, 1]));
    }

    #[test]
    fn fan_order_centre_out() {
        let r = ids(&[1, 2, 3, 4, 5]); // a b c d e
        assert_eq!(fan_order(&r), ids(&[4, 2, 1, 3, 5])); // d b a c e
        assert_eq!(fan_order(&ids(&[1])), ids(&[1]));
        assert_eq!(fan_order(&ids(&[1, 2])), ids(&[2, 1]));
        assert!(fan_order(&[]).is_empty());
    }

    #[test]
    fn reset_usage_zeroes_counts_and_last_used() {
        let mut c = coll(vec![item(1, 5, Some(9)), item(2, 3, Some(4))]);
        reset_usage(&mut c);
        assert!(c.items.iter().all(|i| i.usage == Usage::default()));
    }
}
