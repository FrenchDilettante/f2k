//! The registry's records: a key's (its parent, its name and class, its last write) and a value's
//! (its key, its order, its type, its name and data), in slot pools that grow a chunk at a time.

use super::storage::Blob;
use crate::slots::{per_page, Codec, Match, Record, Reuse, Slots};

/// A key: its record and the record's generation, 32 bits, so a stale key names its record's new
/// key only after some four billion deletes of that record (16 bits took 65,536).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Key {
    pub(super) index: u16,
    pub(super) generation: u32,
}

/// A key object's body: the key its open named (none in a pool's fresh record). The key may go
/// before the object's handles do (a delete through another handle); the services find out through
/// [`Registry::check`](super::Registry::check).
#[derive(Clone, Copy, Debug)]
pub struct KeyBody {
    pub key: Option<Key>,
}

impl KeyBody {
    /// A record naming no key yet (a pool's fresh record).
    pub const fn none() -> Self {
        KeyBody { key: None }
    }

    /// The body of an open of `key`.
    pub const fn of(key: Key) -> Self {
        KeyBody { key: Some(key) }
    }
}

/// The registry's records' ids: a slot's index alone, matching whatever lives there. A key carries
/// its own 32-bit generation ([`Key`]); a value is found by its key and name, and no id of one
/// outlives a step.
pub(super) enum ByIndex {}

impl Codec for ByIndex {
    type Id = u32;

    const LANES: usize = 1;
    /// The u16 record index of [`Key`] and [`Value::key`]: 65,535 records of each kind, far more
    /// than the storage's quota names.
    const MAX_INDEX: u32 = 0xFFFE;
    const MAX_UNIQ: u16 = 0xFFFE;
    const RESERVED_LOW: u32 = 0;
    const REUSE: Reuse = Reuse::Fifo;

    fn encode(index: u32, _: u16) -> u32 {
        index
    }

    fn decode(id: u32) -> Option<(u32, Match)> {
        Some((id, Match::Any))
    }
}

/// One key's record. Its pool's slot says whether it lives; the generation stays across the
/// record's reuses. It owns its blobs: they are taken out before the record is freed.
pub(super) struct Node {
    pub(super) generation: u32,
    /// The parent key's record (the root's is its own).
    pub(super) parent: u16,
    /// A hive's root: never deleted.
    pub(super) permanent: bool,
    /// Made with REG_OPTION_VOLATILE: its subkeys must be too.
    pub(super) volatile: bool,
    pub(super) name: Blob,
    pub(super) class: Blob,
    /// When the key, its values or its list of subkeys last changed (a FILETIME).
    pub(super) last_write: u64,
}

impl Node {
    pub(super) const FRESH: Node = Node {
        generation: 0,
        parent: 0,
        permanent: false,
        volatile: false,
        name: Blob::EMPTY,
        class: Blob::EMPTY,
        last_write: 0,
    };
}

// SAFETY: `write_fresh` writes a whole record.
unsafe impl Record for Node {
    unsafe fn write_fresh(at: *mut Self, _: u32) {
        // SAFETY: the caller's contract.
        unsafe { at.write(Self::FRESH) };
    }
}

/// One value's record, owning its blobs as a key's does.
pub(super) struct Value {
    /// Its key's record.
    pub(super) key: u16,
    /// When it was first set, among every value (the key lists its values in that order).
    pub(super) order: u32,
    pub(super) kind: u32,
    pub(super) name: Blob,
    pub(super) data: Blob,
}

impl Value {
    pub(super) const FRESH: Value = Value {
        key: 0,
        order: 0,
        kind: 0,
        name: Blob::EMPTY,
        data: Blob::EMPTY,
    };
}

// SAFETY: `write_fresh` writes a whole record.
unsafe impl Record for Value {
    unsafe fn write_fresh(at: *mut Self, _: u32) {
        // SAFETY: the caller's contract.
        unsafe { at.write(Self::FRESH) };
    }
}

/// Keys to a chunk, and values: one page's worth each.
pub(super) const NODES_PER_CHUNK: usize = per_page::<Node>();

pub(super) const VALUES_PER_CHUNK: usize = per_page::<Value>();

pub(super) type Nodes = Slots<Node, ByIndex, NODES_PER_CHUNK>;

pub(super) type Values = Slots<Value, ByIndex, VALUES_PER_CHUNK>;

// Measured: 40-byte keys and 36-byte values on target, 85 and 93 to a page (the host's pointer is
// 8 bytes, its counts not pinned).
#[cfg(target_arch = "x86")]
const _: () = assert!(NODES_PER_CHUNK == 85 && VALUES_PER_CHUNK == 93);

const _: () = assert!(Nodes::CHUNK_PAGES == 1 && Values::CHUNK_PAGES == 1);
