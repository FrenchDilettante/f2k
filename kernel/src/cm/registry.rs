//! The registry itself: its records' pools and its storage, started with its first chunks and grown
//! between steps (what a step needs, made outside it and supplied).

use super::records::{ByIndex, Key, Node, Nodes, Value, Values, NODES_PER_CHUNK, VALUES_PER_CHUNK};
use super::storage::{allocate, Large, Pages, CHUNK, CHUNKS, LARGE};
use crate::mem::heap::KernelHeap;
use crate::slots::{Chunk, Record, Slots, KERNEL_PAGES};
use crate::status::*;

/// What a step found missing, for its caller to make outside the registry ([`Need::make`]) and
/// hand in ([`Registry::supply`]) before running it again.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Need {
    /// A chunk of the storage ([`CHUNK`] bytes): the quota has room for one.
    Storage,
    /// The key records' next chunk, by its number.
    Keys(u32),
    /// The value records' next chunk, by its number.
    Values(u32),
}

/// What [`Need::make`] made: a chunk of the storage, or a chunk of records with its directory
/// pages.
pub struct Made(pub(super) Supply);

pub(super) enum Supply {
    Storage(Pages),
    Keys(Chunk<Node, NODES_PER_CHUNK>),
    Values(Chunk<Value, VALUES_PER_CHUNK>),
}

impl Need {
    /// Make what is needed, from the pool: outside the registry's steps. None when the pool has
    /// no room.
    pub fn make(self) -> Option<Made> {
        let supply = match self {
            Need::Storage => Supply::Storage(allocate(CHUNK)?),
            Need::Keys(number) => Supply::Keys(Chunk::make(number, &KERNEL_PAGES)?),
            Need::Values(number) => Supply::Values(Chunk::make(number, &KERNEL_PAGES)?),
        };
        Some(Made(supply))
    }
}

impl Made {
    /// What a registry starts with: its first chunk of the storage, and its first chunks of key
    /// and value records. None when the pool has no room (what was made given back).
    pub fn first() -> Option<[Made; 3]> {
        let storage = Need::Storage.make()?;
        let Some(keys) = Need::Keys(0).make() else {
            storage.give_back();
            return None;
        };
        let Some(values) = Need::Values(0).make() else {
            storage.give_back();
            keys.give_back();
            return None;
        };
        Some([storage, keys, values])
    }

    /// Give back what the registry refused ([`Registry::supply`]): outside the registry's steps.
    pub fn give_back(self) {
        match self.0 {
            Supply::Storage(pages) => drop(pages),
            Supply::Keys(chunk) => chunk.give_back(&KERNEL_PAGES),
            Supply::Values(chunk) => chunk.give_back(&KERNEL_PAGES),
        }
    }
}

/// The registry: its keys, its values and their storage.
pub struct Registry {
    pub(super) nodes: Nodes,
    pub(super) values: Values,
    /// The storage's chunks, as they were added.
    pub(super) chunks: [Option<KernelHeap>; CHUNKS],
    /// The large values' data, by slot.
    pub(super) large: [Large; LARGE],
    /// The pages the storage holds: its chunks', and its large data's, let go or not.
    pub(super) pages: usize,
    /// What the last step found missing: room in the chunks while the quota has room for
    /// another, or a chunk of records.
    pub(super) need: Option<Need>,
    /// The next value's place in its key's order.
    pub(super) next_order: u32,
}

// SAFETY: the registry owns what its pointers name: its records' chunks, and through its records
// their blobs, each the only owner of its block of the registry's chunks (whose heaps were handed
// the only reference to their pages). Moving the registry to another thread moves that ownership
// with it; the pointers are just how the blobs and the pools name them.
unsafe impl Send for Registry {}

impl Registry {
    /// A registry with no key and no storage yet: a constant, so the kernel's is built at compile
    /// time, never on a stack ([`Registry::start`] makes it usable).
    pub const fn empty() -> Self {
        Registry {
            nodes: Slots::new(),
            values: Slots::new(),
            chunks: [const { None }; CHUNKS],
            large: [const { Large::NONE }; LARGE],
            pages: 0,
            need: None,
            next_order: 0,
        }
    }

    /// Give the registry its first chunks ([`Made::first`]), and the keys and the values it
    /// starts with (see the module notes).
    ///
    /// # Panics
    ///
    /// It was started already.
    pub fn start(&mut self, first: [Made; 3]) {
        assert!(self.pages == 0, "the registry started twice");
        for made in first {
            if self.supply(made).is_err() {
                unreachable!("an empty registry takes its first chunks");
            }
        }
        self.seed();
    }

    /// Take what a step needed ([`Registry::need`], [`Need::make`]); handed back when no longer
    /// needed (another step took the room meanwhile, or the quota has none), for the caller to give
    /// back outside the step ([`Made::give_back`]).
    pub fn supply(&mut self, made: Made) -> Result<(), Made> {
        match made.0 {
            Supply::Storage(pages) => self
                .add_chunk(pages)
                .map_err(|pages| Made(Supply::Storage(pages))),
            Supply::Keys(chunk) => self
                .nodes
                .adopt(chunk)
                .map_err(|refused| Made(Supply::Keys(refused.chunk))),
            Supply::Values(chunk) => self
                .values
                .adopt(chunk)
                .map_err(|refused| Made(Supply::Values(refused.chunk))),
        }
    }

    /// What the last step found missing, if anything: room in the storage's chunks while the
    /// quota has room for another ([`Registry::add_chunk`]), or a chunk of records. Asking clears
    /// it.
    pub fn need(&mut self) -> Option<Need> {
        self.need.take()
    }

    /// Whether `pool` has a record to hand out without a chunk made first; noting the chunk it
    /// needs ([`Registry::need`]) when it has not, as `need` names it.
    pub(super) fn room<T: Record, const PER: usize>(
        pool: &Slots<T, ByIndex, PER>,
        need: &mut Option<Need>,
        wanted: fn(u32) -> Need,
    ) -> Result<(), NtStatus> {
        if pool.needs_chunk(0) {
            *need = Some(wanted(pool.next_chunk()));
            return Err(STATUS_INSUFFICIENT_RESOURCES);
        }
        Ok(())
    }

    /// `\Registry`, the root key.
    pub fn root(&self) -> Key {
        Key {
            index: 0,
            generation: self.nodes.get(0).map_or(0, |node| node.generation),
        }
    }

    /// The live record `index`.
    ///
    /// # Panics
    ///
    /// No key lives there.
    pub(super) fn node(&self, index: u16) -> &Node {
        self.nodes.get(index.into()).expect("a live key's record")
    }

    /// [`Registry::node`], to change.
    pub(super) fn node_mut(&mut self, index: u16) -> &mut Node {
        self.nodes
            .get_mut(index.into())
            .expect("a live key's record")
    }

    pub(super) fn key(&self, index: u16) -> Key {
        Key {
            index,
            generation: self.node(index).generation,
        }
    }

    /// The record of `key`, while it lives; STATUS_KEY_DELETED once it is gone.
    pub fn check(&self, key: Key) -> Result<u16, NtStatus> {
        match self.nodes.get(key.index.into()) {
            Some(node) if node.generation == key.generation => Ok(key.index),
            _ => Err(STATUS_KEY_DELETED),
        }
    }
}

#[cfg(test)]
mod tests {
    //! The records' pools: a step finding no record names the chunk it needs, and runs again once
    //! it is supplied.

    use rtl::testing::wide;

    use super::super::storage::SMALL_DATA;
    use super::super::testkit::*;
    use super::*;

    /// Keys and values have no cap but their u16 index and memory: a step finding no record left
    /// in its pool's chunks names the chunk it needs, changes nothing, and runs again once the
    /// chunk is handed in, past the 512 keys and 1,024 values the fixed pools held.
    #[test]
    fn keys_and_values_grow_a_chunk_at_a_time() {
        let r = registry();
        let jeb = r.open(r.root(), &wide("USER\\jeb")).unwrap();
        let (many, _) = r.create(jeb, &wide("Many"), &[], false, 0).unwrap();
        // Fill the key records' chunks made so far.
        let mut n = 0;
        while !r.nodes.needs_chunk(0) {
            r.create(many, &wide(&format!("k{n}")), &[], false, 0)
                .unwrap();
            n += 1;
        }
        let pages = r.pages();
        let name = wide(&format!("k{n}"));
        assert_eq!(
            r.create(many, &name, &[], false, 0),
            Err(STATUS_INSUFFICIENT_RESOURCES)
        );
        assert_eq!(r.need(), Some(Need::Keys(r.nodes.next_chunk())));
        assert_eq!(r.open(many, &name), Err(STATUS_OBJECT_NAME_NOT_FOUND));
        assert_eq!(r.pages(), pages, "no name stored");
        // A chunk not the next one goes back whole.
        let stale = Need::Keys(r.nodes.next_chunk() + 1).make().unwrap();
        let refused = r.supply(stale).unwrap_err();
        assert!(refused.is_keys());
        refused.give_back();
        assert!(
            storing(r, |r| r.create(many, &name, &[], false, 0))
                .unwrap()
                .1
        );
        // The values' pool the same way, a large value's pages staying the caller's while its
        // record waits for a chunk.
        while !r.values.needs_chunk(0) {
            n += 1;
            r.set_value(many, &wide(&format!("v{n}")), 3, &mut data(&[1]), 0)
                .unwrap();
        }
        let mut large = data(&[7; SMALL_DATA + 1]);
        assert_eq!(
            r.set_value(many, &wide("large"), 3, &mut large, 0),
            Err(STATUS_INSUFFICIENT_RESOURCES)
        );
        assert!(large.is_some(), "the pages stay the caller's");
        assert_eq!(r.need(), Some(Need::Values(r.values.next_chunk())));
        storing(r, |r| r.set_value(many, &wide("large"), 3, &mut large, 0)).unwrap();
        assert!(large.is_none());
        // Past the old caps, through `storing`.
        for k in 0..600 {
            storing(r, |r| {
                r.create(many, &wide(&format!("x{k}")), &[], false, 0)
            })
            .unwrap();
        }
        for v in 0..1100 {
            let name = wide(&format!("y{v}"));
            storing(r, |r| {
                r.set_value(many, &name, 4, &mut data(&[1, 0, 0, 0]), 0)
            })
            .unwrap();
        }
        assert!(r.nodes.live() > 600 && r.values.live() > 1100);
        let info = r.info(many).unwrap();
        assert!(info.subkeys > 600 && info.values > 1100);
        assert_eq!(
            r.query_value(many, &wide("LARGE")).unwrap().data,
            &[7; SMALL_DATA + 1][..]
        );
        // Deleting the subkeys and the key frees their records for the next.
        let live = r.nodes.live();
        for k in 0..600 {
            let key = r.open(many, &wide(&format!("x{k}"))).unwrap();
            r.delete(key, 0).unwrap();
        }
        assert_eq!(r.nodes.live(), live - 600);
        assert!(r.audit());
    }
}
