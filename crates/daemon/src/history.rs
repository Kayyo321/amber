//! The virtual `.amber` tree, over the committed revisions. The views themselves are the pure
//! functions of `amber_core::views`; this module gives their nodes FUSE IDs from the virtual range.
//! An ID is allocated for a logical node, its path under `.amber`, never for a hash of it, and it
//! stays the same for the life of the mount.

use std::collections::HashMap;

use amber_core::views::{self, Event, EventKind, Lookup};
use amber_core::{names, nodes};

use crate::store::{Digest, Revision};

pub const TOP: u64 = nodes::VIRTUAL_BIT;

pub struct History {
    events: Vec<Event>,
    objects: HashMap<u64, Digest>,
    sizes: HashMap<u64, u64>,
    times: HashMap<u64, i64>,
    ids: HashMap<Vec<Vec<u8>>, u64>,
    paths: HashMap<u64, Vec<Vec<u8>>>,
    next: u64,
}

impl History {
    pub fn new() -> History {
        let mut history = History {
            events: Vec::new(),
            objects: HashMap::new(),
            sizes: HashMap::new(),
            times: HashMap::new(),
            ids: HashMap::new(),
            paths: HashMap::new(),
            next: 1,
        };
        history.ids.insert(Vec::new(), TOP);
        history.paths.insert(TOP, Vec::new());
        history
    }

    /// Adds committed revisions. Only those with retained bytes appear in the views.
    pub fn add(&mut self, revisions: &[Revision], size_of: impl Fn(&Digest) -> Option<u64>) {
        for revision in revisions {
            let digest = match revision.object {
                Some(digest) => digest,
                None => continue,
            };
            self.objects.insert(revision.id, digest);
            self.sizes.insert(revision.id, size_of(&digest).unwrap_or(0));
            self.times.insert(revision.id, revision.time_ns);
            self.events.push(Event {
                id: revision.id,
                time_ns: revision.time_ns,
                path: revision.path.split(|byte| *byte == b'/').map(|part| part.to_vec()).collect(),
                kind: if revision.kind.is_deletion() { EventKind::Deletion } else { EventKind::Content },
                comm: revision.comm.clone(),
            });
        }
    }

    /// Takes dropped revisions out of the views. Their nodes keep their IDs, which now resolve to
    /// nothing, so the kernel's cached IDs never come to mean another node.
    pub fn remove(&mut self, dropped: &[u64]) {
        if dropped.is_empty() {
            return;
        }
        self.events.retain(|event| dropped.binary_search(&event.id).is_err());
        for id in dropped {
            self.objects.remove(id);
            self.sizes.remove(id);
            self.times.remove(id);
        }
    }

    fn id_for(&mut self, path: Vec<Vec<u8>>) -> Option<u64> {
        if let Some(id) = self.ids.get(&path) {
            return Some(*id);
        }
        let id = nodes::virtual_id(self.next)?;
        self.next += 1;
        self.ids.insert(path.clone(), id);
        self.paths.insert(id, path);
        Some(id)
    }

    /// The child `name` of the node `parent`, which is the root or a virtual node.
    pub fn lookup(&mut self, parent: u64, name: &[u8]) -> Option<(u64, Lookup)> {
        if parent == nodes::ROOT {
            return if name == names::RESERVED { Some((TOP, Lookup::Dir)) } else { None };
        }
        let mut path = self.paths.get(&parent)?.clone();
        path.push(name.to_vec());
        match views::resolve(&self.events, &path) {
            Lookup::Missing => None,
            found => Some((self.id_for(path)?, found)),
        }
    }

    pub fn resolve(&self, id: u64) -> Lookup {
        match self.paths.get(&id) {
            Some(path) => views::resolve(&self.events, path),
            None => Lookup::Missing,
        }
    }

    /// The names in a virtual directory, each with its ID and whether it is a directory.
    pub fn list(&mut self, id: u64) -> Vec<(Vec<u8>, u64, bool)> {
        let path = match self.paths.get(&id) {
            Some(path) => path.clone(),
            None => return Vec::new(),
        };
        let mut out = Vec::new();
        for (name, is_dir) in views::list(&self.events, &path) {
            let mut child = path.clone();
            child.push(name.clone());
            if let Some(child_id) = self.id_for(child) {
                out.push((name, child_id, is_dir));
            }
        }
        out
    }

    pub fn parent(&self, id: u64) -> u64 {
        match self.paths.get(&id) {
            Some(path) if path.len() > 0 => {
                let parent = path[..path.len() - 1].to_vec();
                self.ids.get(&parent).copied().unwrap_or(TOP)
            }
            _ => nodes::ROOT,
        }
    }

    pub fn object(&self, revision: u64) -> Option<Digest> {
        self.objects.get(&revision).copied()
    }

    pub fn size(&self, revision: u64) -> u64 {
        self.sizes.get(&revision).copied().unwrap_or(0)
    }

    pub fn time(&self, revision: u64) -> i64 {
        self.times.get(&revision).copied().unwrap_or(0)
    }
}
