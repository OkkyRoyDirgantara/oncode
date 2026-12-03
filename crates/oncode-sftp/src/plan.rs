//! What a sync would transfer: a pure comparison of the two listings, shown to the user before anything
//! is sent.

use std::collections::BTreeMap;
use std::time::UNIX_EPOCH;

use serde::Serialize;

/// Size and modification time (seconds since the Unix epoch) of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileStamp {
    pub size: u64,
    pub mtime: i64,
}

impl FileStamp {
    pub fn of(metadata: &std::fs::Metadata) -> Self {
        let mtime = metadata.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
        Self { size: metadata.len(), mtime }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Direction {
    LocalToRemote,
    RemoteToLocal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Upload,
    Download,
    /// Remove a file that exists only on the target (only when the user ticks it).
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Reason {
    New,
    Changed,
    OnlyOnTarget,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanItem {
    /// Relative to the mapped folder, with forward slashes.
    pub path: String,
    pub action: Action,
    pub reason: Reason,
    pub source: Option<FileStamp>,
    pub target: Option<FileStamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncPlan {
    pub items: Vec<PlanItem>,
    /// Files that are the same on both sides (not listed).
    pub unchanged: usize,
}

/// Seconds a file's time may differ before it counts as newer (file systems store times differently).
const TIME_TOLERANCE: i64 = 2;

/// Compares the listings. A file is changed when the sizes differ or the source is newer than the
/// target; files only on the target are offered for deletion.
pub fn plan(direction: Direction, local: &BTreeMap<String, FileStamp>, remote: &BTreeMap<String, FileStamp>) -> SyncPlan {
    let (source, target, transfer) = match direction {
        Direction::LocalToRemote => (local, remote, Action::Upload),
        Direction::RemoteToLocal => (remote, local, Action::Download),
    };
    let mut plan = SyncPlan::default();
    for (path, stamp) in source {
        match target.get(path) {
            None => plan.items.push(PlanItem { path: path.clone(), action: transfer, reason: Reason::New, source: Some(*stamp), target: None }),
            Some(existing) if existing.size != stamp.size || stamp.mtime > existing.mtime + TIME_TOLERANCE => {
                plan.items.push(PlanItem { path: path.clone(), action: transfer, reason: Reason::Changed, source: Some(*stamp), target: Some(*existing) })
            }
            Some(_) => plan.unchanged += 1,
        }
    }
    for (path, stamp) in target {
        if !source.contains_key(path) {
            plan.items.push(PlanItem { path: path.clone(), action: Action::Delete, reason: Reason::OnlyOnTarget, source: None, target: Some(*stamp) });
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(files: &[(&str, u64, i64)]) -> BTreeMap<String, FileStamp> {
        files.iter().map(|(path, size, mtime)| (path.to_string(), FileStamp { size: *size, mtime: *mtime })).collect()
    }

    #[test]
    fn new_changed_unchanged_and_only_on_the_target() {
        let local = listing(&[("a.php", 10, 100), ("b.php", 20, 500), ("c.php", 30, 100), ("d.php", 5, 101)]);
        let remote = listing(&[("b.php", 20, 100), ("c.php", 30, 900), ("d.php", 5, 100), ("old.tmp", 1, 1)]);
        let up = plan(Direction::LocalToRemote, &local, &remote);
        let shown: Vec<(&str, Action, Reason)> = up.items.iter().map(|i| (i.path.as_str(), i.action, i.reason)).collect();
        assert_eq!(shown, [("a.php", Action::Upload, Reason::New), ("b.php", Action::Upload, Reason::Changed), ("old.tmp", Action::Delete, Reason::OnlyOnTarget)]);
        assert_eq!(up.unchanged, 2, "c.php is newer on the server, d.php is within the tolerance");

        let down = plan(Direction::RemoteToLocal, &local, &remote);
        let shown: Vec<(&str, Action, Reason)> = down.items.iter().map(|i| (i.path.as_str(), i.action, i.reason)).collect();
        assert_eq!(shown, [("c.php", Action::Download, Reason::Changed), ("old.tmp", Action::Download, Reason::New), ("a.php", Action::Delete, Reason::OnlyOnTarget)]);
    }

    #[test]
    fn a_size_difference_is_a_change_whatever_the_times() {
        let up = plan(Direction::LocalToRemote, &listing(&[("a", 2, 1)]), &listing(&[("a", 3, 999)]));
        assert_eq!(up.items[0].reason, Reason::Changed);
    }
}
