//! Retention and garbage collection, section 8 of the spec. Offline `amber gc` runs this under the
//! state lock, and a mounted daemon runs it between requests, so it never overlaps publication or a
//! history open. Either way the steps are the same: plan, drop and queue in one transaction, unlink,
//! then verify.

use amber_core::{gc, retention};

use crate::store::{self, Digest, Store};

pub struct Report {
    /// The revisions that were dropped, so a mounted daemon can take them out of `.amber`.
    pub dropped: Vec<u64>,
    pub reachable: i64,
    pub reclaimed: u64,
    /// Objects still queued for deletion, because unlinking them failed.
    pub pending: u64,
    /// Whether protected history alone is over the byte cap.
    pub impossible: bool,
    /// Referenced objects that are missing or damaged.
    pub broken: u64,
}

impl Report {
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![
            format!("dropped revisions: {}", self.dropped.len()),
            format!("reachable bytes: {}", self.reachable),
            format!("reclaimed bytes: {}", self.reclaimed),
            format!("pending objects: {}", self.pending),
        ];
        if self.impossible {
            lines.push("the byte cap can't be met: protected history alone is larger".to_string());
        }
        if self.broken > 0 {
            lines.push(format!("{} referenced objects are missing or damaged", self.broken));
        }
        lines
    }

    /// 0, or 1 if verification found damage.
    pub fn code(&self) -> u8 {
        if self.broken > 0 { 1 } else { 0 }
    }
}

/// Plans and collects. `pinned` holds objects that open history handles read; they and the refs of
/// unresolved intents stay, whatever retention says.
pub fn run(store: &mut Store, max_bytes: Option<u64>, grace: u64, pinned: &[Digest]) -> Result<Report, i32> {
    let revisions = store.revisions()?;
    let live = store.live_revisions()?;
    let now = store::now_ns();
    let candidates: Vec<retention::Candidate> =
        revisions.iter().map(|it| retention::Candidate { id: it.id, path: it.path.clone(), time_ns: it.time_ns }).collect();
    let keep = retention::plan(&candidates, now, &live);
    let mut dropped: Vec<u64> = revisions.iter().map(|it| it.id).filter(|id| keep.binary_search(id).is_err()).collect();
    let mut impossible = false;
    if let Some(max_bytes) = max_bytes {
        let objects = store.objects()?;
        let holders: Vec<gc::Holder> = revisions
            .iter()
            .filter(|it| keep.binary_search(&it.id).is_ok())
            .filter_map(|it| {
                it.object.map(|digest| gc::Holder {
                    id: it.id,
                    time_ns: it.time_ns,
                    digest,
                    protected: live.contains(&it.id) || pinned.contains(&digest),
                })
            })
            .collect();
        let cap = gc::plan_cap(&holders, &objects, max_bytes);
        dropped.extend_from_slice(&cap.drop);
        impossible = cap.impossible;
    }
    dropped.sort();
    dropped.dedup();

    let mut roots = pinned.to_vec();
    roots.extend(store.intent_objects()?);
    let (queued, reclaimed) = store.drop_and_queue(&dropped, &roots)?;
    let pending = match store.replay_deletions() {
        Ok(_) => 0,
        Err(errno) => {
            eprintln!("amber: some deletions are still queued: {}", crate::describe(errno));
            queued
        }
    };
    let _ = store.remove_temps(grace);
    let reachable = match store.counts() {
        Ok(counts) => counts[2],
        Err(_) => -1,
    };
    let broken = store.verify()?.len() as u64;
    Ok(Report { dropped, reachable, reclaimed, pending, impossible, broken })
}
