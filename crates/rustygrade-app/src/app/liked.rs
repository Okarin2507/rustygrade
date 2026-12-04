//! Incremental liked-set maintenance.
//!
//! `CollectionsUpdated` used to make the UI rebuild the whole `Arc<HashSet<String>>` on every
//! like toggle: at 100k favourites that is a full string clone and hash pass. The controller now
//! also sends `ControllerEvent::LikedChanged { added, removed }` after the full update; the set
//! is updated in place (`Arc::make_mut`) and the list is only diffed for events that do not have a
//! delta (startup, ZIP import, reorder).

use std::collections::HashSet;
use std::sync::Arc;

use super::App;

/// Added/removed ids needed to turn the ordered `old` list into `new`. `old_set_len` is the
/// cardinality of the set built from `old`; it lets the single-change path skip a duplicate check
/// (a list with duplicates cannot be trusted to change the set by one).
pub(super) fn delta_between_lists(
    old: &[String],
    new: &[String],
    old_set_len: usize,
) -> (Vec<String>, Vec<String>) {
    // A toggle changes the length by one: find the single inserted/removed id positionally,
    // which is a sequential byte comparison instead of hashing every path. Only when the old
    // list was duplicate-free; otherwise removing one occurrence may not change the set.
    if old.len() == old_set_len {
        if new.len() == old.len() + 1
            && let Some(added) = single_added(old, new)
        {
            return (vec![added], Vec::new());
        }
        if old.len() == new.len() + 1
            && let Some(removed) = single_removed(old, new)
        {
            return (Vec::new(), vec![removed]);
        }
    }

    let old_set: HashSet<&str> = old.iter().map(String::as_str).collect();
    let new_set: HashSet<&str> = new.iter().map(String::as_str).collect();
    // A pure reorder (`SetLikedOrder`) changes no membership. Duplicates in `new` would make the
    // length check lie, so require the new set to be as large as the list.
    if old.len() == new.len()
        && new_set.len() == new.len()
        && new.iter().all(|id| old_set.contains(id.as_str()))
    {
        return (Vec::new(), Vec::new());
    }
    let removed: Vec<String> = old
        .iter()
        .filter(|id| !new_set.contains(id.as_str()))
        .cloned()
        .collect();
    let added: Vec<String> = new
        .iter()
        .filter(|id| !old_set.contains(id.as_str()))
        .cloned()
        .collect();
    (added, removed)
}

/// `new` has exactly one extra entry. Verifies the rest matches so a bulk replacement is not
/// mistaken for a one-track add.
fn single_added(old: &[String], new: &[String]) -> Option<String> {
    let mut i = 0;
    while i < old.len() && old[i] == new[i] {
        i += 1;
    }
    (old[i..] == new[i + 1..]).then(|| new[i].clone())
}

fn single_removed(old: &[String], new: &[String]) -> Option<String> {
    let mut i = 0;
    while i < new.len() && old[i] == new[i] {
        i += 1;
    }
    (old[i + 1..] == new[i..]).then(|| old[i].clone())
}

/// Applies a delta idempotently; the set ignores duplicates and absent removals.
pub(super) fn apply_delta(set: &mut HashSet<String>, added: &[String], removed: &[String]) {
    for id in removed {
        set.remove(id);
    }
    for id in added {
        set.insert(id.clone());
    }
}

impl App {
    /// Whether track `id` is in any custom playlist. Memoized per collections version and track:
    /// the player bar asks on every view, and a full scan walks every playlist's id list.
    pub(crate) fn in_any_playlist(&self, id: &str) -> bool {
        let version = self.collections_version;
        if let Some((v, memo_id, hit)) = self.in_playlist_memo.borrow().as_ref()
            && *v == version
            && memo_id == id
        {
            return *hit;
        }
        let hit = self
            .collections
            .playlists
            .iter()
            .any(|p| p.track_ids.iter().any(|tid| tid == id));
        *self.in_playlist_memo.borrow_mut() = Some((version, id.to_owned(), hit));
        hit
    }

    /// Reconciles `liked_set` with the new ordered `collections.liked` list without rebuilding
    /// every string. `old` is the list the set was built from.
    pub(super) fn sync_liked_set_from_lists(&mut self, old: &[String]) {
        // Startup / first collections: a direct collect is cheaper than diffing into a delta.
        if self.liked_set.is_empty() {
            self.liked_set = Arc::new(self.collections.liked.iter().cloned().collect());
            return;
        }
        let (added, removed) =
            delta_between_lists(old, &self.collections.liked, self.liked_set.len());
        self.apply_liked_delta(&added, &removed);
    }

    /// Applies a controller delta to the shared set; no-op deltas keep the same `Arc`.
    /// A delta that is already reflected by `CollectionsUpdated` returns before `Arc::make_mut`,
    /// so a background job holding the set cannot force a 100k-string copy.
    pub(super) fn apply_liked_delta(&mut self, added: &[String], removed: &[String]) {
        if added.is_empty() && removed.is_empty() {
            return;
        }
        let already_applied = removed.iter().all(|id| !self.liked_set.contains(id))
            && added.iter().all(|id| self.liked_set.contains(id));
        if already_applied {
            return;
        }
        let changed = added.len().saturating_add(removed.len());
        if self.liked_set.is_empty() || changed > self.liked_set.len() / 2 {
            self.liked_set = Arc::new(self.collections.liked.iter().cloned().collect());
            return;
        }
        let set = Arc::make_mut(&mut self.liked_set);
        apply_delta(set, added, removed);
    }
}

#[cfg(test)]
mod tests {
    use super::{apply_delta, delta_between_lists};
    use std::collections::HashSet;

    fn set(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    fn list(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    /// Diff two duplicate-free lists; `old_set_len` is their cardinality.
    fn delta(old: &[&str], new: &[&str]) -> (Vec<String>, Vec<String>) {
        let old = list(old);
        delta_between_lists(&old, &list(new), old.len())
    }

    #[test]
    fn adding_a_track_reports_only_the_new_id() {
        let (added, removed) = delta(&["/a"], &["/a", "/b"]);
        assert_eq!(added, list(&["/b"]));
        assert!(removed.is_empty());
        let (added, removed) = delta(&["/a", "/b"], &["/x", "/a", "/b"]);
        assert_eq!(added, list(&["/x"]));
        assert!(removed.is_empty());
    }

    #[test]
    fn removing_a_track_reports_only_the_gone_id() {
        let (added, removed) = delta(&["/a", "/b"], &["/a"]);
        assert!(added.is_empty());
        assert_eq!(removed, list(&["/b"]));
        let (added, removed) = delta(&["/x", "/a"], &["/a"]);
        assert!(added.is_empty());
        assert_eq!(removed, list(&["/x"]));
    }

    #[test]
    fn replace_reports_both_sides() {
        let (added, removed) = delta(&["/a", "/b"], &["/b", "/c"]);
        assert_eq!(added, list(&["/c"]));
        assert_eq!(removed, list(&["/a"]));
    }

    #[test]
    fn same_length_replacement_is_not_mistaken_for_a_reorder() {
        let (added, removed) = delta(&["/a", "/b"], &["/a", "/c"]);
        assert_eq!(added, list(&["/c"]));
        assert_eq!(removed, list(&["/b"]));
    }

    #[test]
    fn reorder_is_not_a_membership_change() {
        let (added, removed) = delta(&["/a", "/b"], &["/b", "/a"]);
        assert!(added.is_empty() && removed.is_empty());
    }

    #[test]
    fn multiple_changes_fall_back_to_the_set_diff() {
        let (added, removed) = delta(&["/a", "/b", "/c"], &["/a", "/x", "/y"]);
        assert_eq!(added, list(&["/x", "/y"]));
        assert_eq!(removed, list(&["/b", "/c"]));
    }

    #[test]
    fn duplicate_new_ids_are_reported_once_by_the_set() {
        let old = list(&[]);
        let (added, removed) = delta_between_lists(&old, &list(&["/a", "/a", "/b"]), 0);
        let mut target = set(&[]);
        apply_delta(&mut target, &added, &removed);
        assert_eq!(target, set(&["/a", "/b"]));
    }

    #[test]
    fn duplicate_old_occurrences_do_not_remove_a_kept_id() {
        let old = list(&["/a", "/a"]);
        let new = list(&["/a"]);
        let (added, removed) = delta_between_lists(&old, &new, 1);
        assert!(added.is_empty() && removed.is_empty());
    }

    #[test]
    fn same_length_duplicate_list_is_not_a_reorder() {
        let old = list(&["/a", "/b"]);
        let new = list(&["/a", "/a"]);
        let (added, removed) = delta_between_lists(&old, &new, 2);
        assert!(added.is_empty());
        assert_eq!(removed, list(&["/b"]));
    }

    #[test]
    fn delta_application_is_idempotent() {
        let mut target = set(&["/old"]);
        let added = list(&["/new"]);
        let removed = list(&["/old"]);
        apply_delta(&mut target, &added, &removed);
        assert_eq!(target, set(&["/new"]));
        apply_delta(&mut target, &added, &removed);
        assert_eq!(target, set(&["/new"]));
    }

    #[test]
    fn removing_an_unknown_id_is_a_no_op() {
        let mut target = set(&["/a"]);
        apply_delta(&mut target, &[], &list(&["/missing"]));
        assert_eq!(target, set(&["/a"]));
    }
}
