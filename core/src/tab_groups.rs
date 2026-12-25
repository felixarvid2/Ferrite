//! Tab groups: where tabs go so that the tabs of a group stay next to each
//! other and pinned tabs stay first and ungrouped. Works on plain lists; the
//! browser keeps the tabs.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(default)]
pub struct Group {
    pub id: u32,
    /// May be empty: the header is then only its colour.
    pub name: String,
    pub color: String,
    pub collapsed: bool,
}

/// What matters about one tab of a strip.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Item {
    pub group: Option<u32>,
    pub pinned: bool,
}

/// First and last position of a group's tabs.
pub fn run(items: &[Item], group: u32) -> Option<(usize, usize)> {
    let first = items.iter().position(|i| i.group == Some(group))?;
    let last = items.iter().rposition(|i| i.group == Some(group))?;
    Some((first, last))
}

/// `at`, or the end of the group that a tab put at `at` would split.
fn outside_groups(items: &[Item], mut at: usize) -> usize {
    at = at.min(items.len());
    while at > 0 && at < items.len() {
        match (items[at - 1].group, items[at].group) {
            (Some(a), Some(b)) if a == b => at += 1,
            _ => break,
        }
    }
    at
}

/// Where a tab of `group` goes that would like to be at `wanted`.
pub fn insert_at(items: &[Item], wanted: usize, group: Option<u32>, pinned: bool) -> usize {
    let pins = items.iter().filter(|i| i.pinned).count();
    let wanted = wanted.min(items.len());
    if pinned {
        return wanted.min(pins);
    }
    let wanted = wanted.max(pins);
    match group.and_then(|g| run(items, g)) {
        Some((first, last)) => wanted.clamp(first, last + 1),
        None => outside_groups(items, wanted),
    }
}

/// What a moved tab is to be part of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Join {
    /// From where it lands: it joins a group it is put inside, and stays in
    /// its own only next to it.
    Infer,
    /// This group (or none).
    Set(Option<u32>),
}

/// Move the tab at `from` to position `to` among the others. Returns its new
/// position and group.
pub fn move_tab(items: &[Item], from: usize, to: usize, join: Join) -> (usize, Option<u32>) {
    let mut others = items.to_vec();
    if from >= others.len() {
        return (from, None);
    }
    let moved = others.remove(from);
    let to = to.min(others.len());
    if moved.pinned {
        return (insert_at(&others, to, None, true), None);
    }
    let pins = others.iter().filter(|i| i.pinned).count();
    let to = to.max(pins);
    let group = match join {
        Join::Set(group) => group,
        Join::Infer => {
            let left = to.checked_sub(1).and_then(|i| others.get(i)?.group);
            let right = others.get(to).and_then(|i| i.group);
            match (left, right, moved.group) {
                (Some(l), Some(r), _) if l == r => Some(l),
                (_, _, Some(own)) => match run(&others, own) {
                    Some((first, last)) => (first..=last + 1).contains(&to).then_some(own),
                    // Alone in its group: the group goes with it.
                    None => Some(own),
                },
                _ => None,
            }
        }
    };
    (insert_at(&others, to, group, false), group)
}

/// The new order (as old positions) when a whole group is moved to position
/// `to` among the other tabs.
pub fn move_group(items: &[Item], group: u32, to: usize) -> Vec<usize> {
    let (moved, mut order): (Vec<usize>, Vec<usize>) =
        (0..items.len()).partition(|&i| items[i].group == Some(group));
    let others: Vec<Item> = order.iter().map(|&i| items[i]).collect();
    let at = insert_at(&others, to, None, false);
    order.splice(at..at, moved);
    order
}

/// Is the tab hidden in a collapsed group?
pub fn hidden(item: Item, collapsed: &[u32]) -> bool {
    item.group.is_some_and(|g| collapsed.contains(&g))
}

/// The visible tab closest to `from`, the one to the right first.
pub fn nearest_visible(items: &[Item], collapsed: &[u32], from: usize) -> Option<usize> {
    let visible = |i: usize| items.get(i).is_some_and(|x| !hidden(*x, collapsed));
    (0..=items.len()).find_map(|d| {
        if visible(from + d) {
            Some(from + d)
        } else {
            from.checked_sub(d).filter(|&i| visible(i))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "p" pinned, "." loose, a digit for a group.
    fn strip(s: &str) -> Vec<Item> {
        s.chars()
            .map(|c| Item {
                pinned: c == 'p',
                group: c.to_digit(10),
            })
            .collect()
    }

    fn show(items: &[Item]) -> String {
        items
            .iter()
            .map(|i| match (i.pinned, i.group) {
                (true, _) => 'p',
                (_, Some(g)) => char::from_digit(g, 10).unwrap(),
                _ => '.',
            })
            .collect()
    }

    fn moved(s: &str, from: usize, to: usize, join: Join) -> String {
        let mut items = strip(s);
        let (at, group) = move_tab(&items, from, to, join);
        let mut item = items.remove(from);
        item.group = group;
        items.insert(at, item);
        show(&items)
    }

    #[test]
    fn inserting() {
        let s = strip("p11.22.");
        assert_eq!(insert_at(&s, 0, None, false), 1, "after pinned");
        assert_eq!(insert_at(&s, 5, None, true), 1, "pinned first");
        assert_eq!(insert_at(&s, 2, None, false), 3, "not inside a group");
        assert_eq!(insert_at(&s, 7, Some(1), false), 3, "at its group");
        assert_eq!(insert_at(&s, 0, Some(2), false), 4);
        assert_eq!(insert_at(&s, 5, Some(2), false), 5);
        assert_eq!(insert_at(&s, 7, Some(9), false), 7, "a new group");
    }

    #[test]
    fn moving() {
        // Into the middle of a group: joins it.
        assert_eq!(moved(".11.", 0, 1, Join::Infer), "111.");
        // Away from its group: leaves it.
        assert_eq!(moved("111..", 0, 4, Join::Infer), "11...");
        // Reordering inside and at the edge of its group: stays.
        assert_eq!(moved(".111", 3, 1, Join::Infer), ".111");
        assert_eq!(moved("11..", 0, 1, Join::Infer), "11..");
        // Told where to go.
        assert_eq!(moved(".11.", 3, 1, Join::Set(None)), "..11");
        assert_eq!(moved(".11.", 3, 1, Join::Set(Some(1))), ".111");
        assert_eq!(moved("11..", 1, 3, Join::Set(Some(1))), "11..");
        // A group of one takes its group along.
        assert_eq!(moved("1..", 0, 2, Join::Infer), "..1");
        // Pinned tabs stay first and ungrouped, others after them.
        assert_eq!(moved("p11", 0, 2, Join::Set(Some(1))), "p11");
        assert_eq!(moved("p..", 2, 0, Join::Infer), "p..");
    }

    #[test]
    fn moving_groups() {
        let s = strip("p.11.22");
        let order = |to| {
            let o = move_group(&s, 2, to);
            show(&o.into_iter().map(|i| s[i]).collect::<Vec<_>>())
        };
        assert_eq!(order(0), "p22.11.");
        assert_eq!(order(3), "p.1122.", "not into another group");
        assert_eq!(order(9), "p.11.22");
    }

    #[test]
    fn nearest() {
        let s = strip(".11.");
        assert_eq!(nearest_visible(&s, &[1], 1), Some(0));
        assert_eq!(nearest_visible(&s, &[1], 2), Some(3));
        assert_eq!(nearest_visible(&strip(".11"), &[1], 2), Some(0));
        assert_eq!(nearest_visible(&strip("11"), &[1], 0), None);
        assert_eq!(nearest_visible(&s, &[], 2), Some(2));
    }
}
