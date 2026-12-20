//! The virtual `.amber` tree. In this first implementation it has the four history views as empty,
//! read-only directories: history capture comes with milestone M2, and the views fill in with M3.
//! Every mutation of a node here is refused with `EROFS` before it reaches this module.

use amber_core::{names, nodes};

/// `.amber` itself.
pub const TOP: u64 = nodes::VIRTUAL_BIT;

/// The views under `.amber`, with their IDs, in the order a listing gives them.
pub const VIEWS: [(&[u8], u64); 4] = [
    (b"by-time", nodes::VIRTUAL_BIT + 1),
    (b"by-file", nodes::VIRTUAL_BIT + 2),
    (b"deleted", nodes::VIRTUAL_BIT + 3),
    (b"by-proc", nodes::VIRTUAL_BIT + 4),
];

/// The node that `name` names in the virtual or root directory `parent`, if any. A name that isn't
/// here is missing: it never falls through to the backing tree.
pub fn lookup(parent: u64, name: &[u8]) -> Option<u64> {
    if parent == nodes::ROOT {
        return if name == names::RESERVED { Some(TOP) } else { None };
    }
    if parent == TOP {
        for (view, id) in VIEWS {
            if view == name {
                return Some(id);
            }
        }
    }
    None
}

/// Whether `id` is a node of this tree.
pub fn exists(id: u64) -> bool {
    id == TOP || VIEWS.iter().any(|(_, view)| *view == id)
}

/// The names in the directory `id`, other than `.` and `..`.
pub fn children(id: u64) -> Vec<(Vec<u8>, u64)> {
    let mut out = Vec::new();
    if id == TOP {
        for (name, view) in VIEWS {
            out.push((name.to_vec(), view));
        }
    }
    out
}

/// The parent of a virtual directory.
pub fn parent(id: u64) -> u64 {
    if id == TOP { nodes::ROOT } else { TOP }
}
