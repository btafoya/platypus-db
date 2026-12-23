//! The order rows of a table that refers to itself can be written in: a row after the row it
//! points at (insert parents first), and deleted before it (children first).

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

/// A foreign key of a table to itself, as the indexes of its columns in the compared layout:
/// the column that refers, and the column it refers to.
pub type SelfRef = (usize, usize);

/// The order of `rows` that puts each row after the rows it refers to through `refs`, keeping
/// the original order wherever the references allow it, and whether the rows refer to each
/// other in a cycle. The rows of a cycle (and those that wait for them) come last, in their
/// original order. A row that refers to itself does not wait for anything.
#[must_use]
pub fn parents_first(rows: &[Vec<Option<String>>], refs: &[SelfRef]) -> (Vec<usize>, bool) {
    let n = rows.len();
    let mut waiting = vec![0usize; n];
    let mut unblocks: Vec<Vec<usize>> = vec![Vec::new(); n];
    for &(child, parent) in refs {
        let mut by_value: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, row) in rows.iter().enumerate() {
            if let Some(v) = row[parent].as_deref() {
                by_value.entry(v).or_default().push(i);
            }
        }
        for (i, row) in rows.iter().enumerate() {
            let Some(v) = row[child].as_deref() else {
                continue;
            };
            for &p in by_value.get(v).into_iter().flatten().filter(|&&p| p != i) {
                waiting[i] += 1;
                unblocks[p].push(i);
            }
        }
    }
    let mut ready: BinaryHeap<Reverse<usize>> =
        (0..n).filter(|&i| waiting[i] == 0).map(Reverse).collect();
    let mut order = Vec::with_capacity(n);
    while let Some(Reverse(i)) = ready.pop() {
        order.push(i);
        for &next in &unblocks[i] {
            waiting[next] -= 1;
            if waiting[next] == 0 {
                ready.push(Reverse(next));
            }
        }
    }
    let cycle = order.len() < n;
    if cycle {
        let mut placed = vec![false; n];
        for &i in &order {
            placed[i] = true;
        }
        order.extend((0..n).filter(|&i| !placed[i]));
    }
    (order, cycle)
}

/// `rows` in the order of [`parents_first`], and whether they form a cycle.
#[must_use]
pub fn sorted(
    rows: Vec<Vec<Option<String>>>,
    refs: &[SelfRef],
) -> (Vec<Vec<Option<String>>>, bool) {
    let (order, cycle) = parents_first(&rows, refs);
    let mut slots: Vec<Option<Vec<Option<String>>>> = rows.into_iter().map(Some).collect();
    let ordered = order.into_iter().filter_map(|i| slots[i].take()).collect();
    (ordered, cycle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, parent: Option<&str>) -> Vec<Option<String>> {
        vec![Some(id.to_owned()), parent.map(str::to_owned)]
    }

    #[test]
    fn a_parent_comes_before_its_children_and_the_rest_keeps_its_order() {
        let rows = vec![
            row("5", Some("9")),
            row("3", None),
            row("9", None),
            row("7", Some("5")),
        ];
        let (order, cycle) = parents_first(&rows, &[(1, 0)]);
        assert!(!cycle);
        assert_eq!(order, [1, 2, 0, 3]);
    }

    #[test]
    fn a_row_pointing_at_a_row_outside_the_set_or_at_itself_waits_for_nothing() {
        let rows = vec![row("1", Some("1")), row("2", Some("100"))];
        assert_eq!(parents_first(&rows, &[(1, 0)]), (vec![0, 1], false));
    }

    #[test]
    fn a_cycle_is_reported_and_its_rows_come_last() {
        let rows = vec![row("1", Some("2")), row("2", Some("1")), row("3", None)];
        let (order, cycle) = parents_first(&rows, &[(1, 0)]);
        assert!(cycle);
        assert_eq!(order, [2, 0, 1]);
    }
}
