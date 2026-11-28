//! The object manager's shared security-descriptor cache: one copy of each distinct descriptor,
//! reference-counted, that every object carrying it shares.
//!
//! An object's record no longer holds a descriptor's bytes inline: it holds an [`SdRef`], a handle
//! to a cache entry, and the entry is pool-allocated with the descriptor's bytes at whatever
//! length they take — a descriptor past any fixed bound is stored as it is. Two objects whose
//! descriptors are equal, the per-type defaults above all, share one entry; an entry goes back to
//! the pool when its last reference goes.
//!
//! The cache is a fixed table of buckets, hashed over the descriptor's bytes: a bucket holds a
//! chain of entries, and the chain is walked comparing the full hash first and the bytes themselves
//! on a hash match, so two descriptors that hash alike but differ still get entries of their own.
//!
//! The table's state lives in a dispatch-level cell (see [`crate::level`]): reached with the
//! dispatch token, which no execution holds twice on its processor, under the cell's spin lock,
//! which excludes the other processors (raise + lock, KeAcquireSpinLock's shape), so the table
//! needs no lock beside the cell's — the same discipline the dispatcher database's state uses, and
//! the one shape that is reachable both from the object directory's lock (whose holder lends the
//! APC token to raise further) and from plain passive-level code through the level bridge. A
//! handle's clone and drop take the cell briefly too, for the count alone. An entry's bytes are
//! read outside the cell: they are written once, before the insert chains the entry under the lock,
//! and never after; a handle is made only under the lock and handed on only through other locks
//! (the directory's, a record's), so whoever holds one sees the bytes the insert wrote.

use core::fmt;
use core::marker::PhantomData;
use core::ops::Deref;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicPtr, AtomicU32, Ordering::Relaxed};

use crate::cm;
#[cfg(target_arch = "x86")]
use crate::level::{Dispatch, LevelCell};
use crate::slots::{Pages, PAGE};

/// The buckets' count: a power of two, so a hash masks to its bucket.
const BUCKETS: usize = 256;

/// One cached descriptor: the chain link, its reference count, its full hash and length, then
/// its bytes (self-relative) at whatever length they take. The link and the count change only
/// with the cache reached; they are atomics (read and written relaxed, the cell's lock ordering
/// them) so that a handle's view of the header, taken outside the cell, never overlaps a plain
/// write. The hash and length are written once, before the insert chains the entry.
#[repr(C)]
struct Entry {
    next: AtomicPtr<Entry>,
    refs: AtomicU32,
    hash: u32,
    len: u32,
}

impl Entry {
    /// The next entry in the chain.
    fn next(&self) -> Option<NonNull<Entry>> {
        NonNull::new(self.next.load(Relaxed))
    }

    /// Make `next` the next entry in the chain: with the cache reached.
    fn set_next(&self, next: Option<NonNull<Entry>>) {
        self.next.store(link(next), Relaxed);
    }

    /// The reference count.
    fn refs(&self) -> u32 {
        self.refs.load(Relaxed)
    }

    /// Set the reference count: with the cache reached.
    fn set_refs(&self, refs: u32) {
        self.refs.store(refs, Relaxed);
    }
}

/// A chain link as its field holds it: null for the chain's end.
fn link(next: Option<NonNull<Entry>>) -> *mut Entry {
    next.map_or(core::ptr::null_mut(), NonNull::as_ptr)
}

/// Where the descriptor bytes of the entry at `at` start: at the header's end.
fn bytes_at(at: NonNull<Entry>) -> *mut u8 {
    at.as_ptr()
        .cast::<u8>()
        .wrapping_add(core::mem::size_of::<Entry>())
}

/// A live entry, for `'a`: made once from its address, then read safely.
#[derive(Clone, Copy)]
struct Live<'a>(NonNull<Entry>, PhantomData<&'a Entry>);

impl<'a> Live<'a> {
    /// # Safety
    ///
    /// `at` names a written entry that stays live (not given back to the pages) for `'a`: the
    /// chain holds live entries only, which the cache reached keeps so, and a handle's reference
    /// keeps its entry alive for the handle's life.
    unsafe fn new(at: NonNull<Entry>) -> Live<'a> {
        Live(at, PhantomData)
    }

    /// The entry's header.
    fn header(self) -> &'a Entry {
        // SAFETY: `new`'s contract: the entry is written and live for `'a`, and after its insert
        // wrote the header it changes only through the header's atomics.
        unsafe { self.0.as_ref() }
    }

    /// The entry's descriptor bytes.
    fn bytes(self) -> &'a [u8] {
        let len = self.header().len as usize;
        // SAFETY: the entry's allocation holds `len` bytes past its header (`alloc_entry`),
        // written before the insert chained the entry and never after, and live for `'a`
        // (`new`'s contract).
        unsafe { core::slice::from_raw_parts(bytes_at(self.0), len) }
    }
}

/// Whether an entry's descriptor bytes `entry` equal `bytes`: the lengths, word for word, then
/// the tail.
fn same_bytes(entry: &[u8], bytes: &[u8]) -> bool {
    let (words, tail) = bytes.as_chunks::<8>();
    let (theirs, their_tail) = entry.as_chunks::<8>();
    entry.len() == bytes.len()
        && words
            .iter()
            .zip(theirs)
            .all(|(word, their)| u64::from_le_bytes(*word) == u64::from_le_bytes(*their))
        && tail == their_tail
}

/// The cache's table: the buckets' chains, and how many entries they hold.
struct Cache {
    buckets: [Option<NonNull<Entry>>; BUCKETS],
    entries: usize,
}

// SAFETY: the cell hands its `&mut Cache` to the one execution holding the dispatch token and the
// cell's spin lock, as every level cell does, so one processor at a time; the entries it names are
// pool pages, mapped in every address space and read by any thread, and their bytes are never
// rewritten after the insert, which the lock's release publishes with the chain.
unsafe impl Send for Cache {}

impl Cache {
    /// An empty table.
    const fn empty() -> Cache {
        Cache {
            buckets: [None; BUCKETS],
            entries: 0,
        }
    }

    /// Log `bytes` into the table: the entry holding them, a new reference on it, or a fresh entry
    /// chained at its bucket's head. None when the pages have no room for a new entry.
    fn log(&mut self, bytes: &[u8]) -> Option<SdRef> {
        let full = hash(bytes);
        let bucket = (full as usize) & (BUCKETS - 1);
        let mut at = self.buckets[bucket];
        while let Some(chained) = at {
            // SAFETY: the chain holds live entries only, and the table is reached for the walk,
            // so none is unlinked or freed meanwhile.
            let entry = unsafe { Live::new(chained) };
            let header = entry.header();
            if header.hash == full && same_bytes(entry.bytes(), bytes) {
                header.set_refs(header.refs() + 1);
                return Some(SdRef(Some(chained)));
            }
            at = header.next();
        }
        let entry = alloc_entry(bytes)?;
        let header = Entry {
            next: AtomicPtr::new(link(self.buckets[bucket])),
            refs: AtomicU32::new(1),
            hash: full,
            len: bytes.len() as u32,
        };
        // SAFETY: the new entry's pages are ours alone until it is chained, and hold its header.
        unsafe { entry.write(header) };
        // SAFETY: as above, and they hold `bytes.len()` more bytes past it, which `bytes` (the
        // caller's) does not overlap.
        unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), bytes_at(entry), bytes.len()) };
        self.buckets[bucket] = Some(entry);
        self.entries += 1;
        Some(SdRef(Some(entry)))
    }

    /// Take `entry` out of its bucket.
    ///
    /// # Panics
    ///
    /// `entry` is not chained in the table.
    fn unlink(&mut self, entry: Live<'_>) {
        let header = entry.header();
        let bucket = (header.hash as usize) & (BUCKETS - 1);
        let mut before = self.buckets[bucket].expect("the entry is chained");
        if before == entry.0 {
            self.buckets[bucket] = header.next();
        } else {
            loop {
                // SAFETY: the chain holds live entries only, and the table is reached for the
                // walk, so none is unlinked or freed meanwhile.
                let link = unsafe { Live::new(before) }.header();
                let next = link.next().expect("the entry is chained");
                if next == entry.0 {
                    link.set_next(header.next());
                    break;
                }
                before = next;
            }
        }
        self.entries -= 1;
    }
}

/// The kernel's cache, at the dispatch level: reached with the dispatch token under the cell's spin
/// lock (see the module notes).
#[cfg(target_arch = "x86")]
static CACHE: LevelCell<Dispatch, Cache> = LevelCell::new(Cache::empty());

/// Run `f` on the cache. On the target, through the bridge to the dispatch level, the cell's lock
/// held for `f`; on the host, on the calling thread's own cache (each host test thread keeps its
/// own, so tests counting entries do not see each other's: the host stands in for the cell's
/// exclusion, not for sharing).
#[cfg(target_arch = "x86")]
fn with<R>(f: impl FnOnce(&mut Cache) -> R) -> R {
    crate::level::raised::<Dispatch, _>(|dispatch| f(&mut CACHE.get(dispatch)))
}

/// As the target's [`with`], on the host.
#[cfg(not(target_arch = "x86"))]
fn with<R>(f: impl FnOnce(&mut Cache) -> R) -> R {
    std::thread_local! {
        static CACHE: core::cell::RefCell<Cache> =
            const { core::cell::RefCell::new(Cache::empty()) };
    }
    CACHE.with(|cache| f(&mut cache.borrow_mut()))
}

/// Where the cache's entries and buffers come from: the kernel's pages.
#[cfg(not(test))]
fn pages() -> &'static impl Pages {
    &crate::slots::KERNEL_PAGES
}

/// As [`pages`], in the host tests: the test thread's own, so a test can spend them and count what
/// they hold.
#[cfg(test)]
fn pages() -> &'static crate::slots::HostPages {
    tests::pages()
}

/// The full hash of a descriptor's bytes: the sum of its dwords read unaligned, the tail bytes
/// zero-padded. Two descriptors that differ only in the order of their dwords hash alike — which
/// is what the bucket walk's byte compare is for.
fn hash(bytes: &[u8]) -> u32 {
    let mut sum = 0u32;
    let (dwords, tail) = bytes.as_chunks::<4>();
    for dword in dwords {
        sum = sum.wrapping_add(u32::from_le_bytes(*dword));
    }
    if !tail.is_empty() {
        let mut dword = [0u8; 4];
        dword[..tail.len()].copy_from_slice(tail);
        sum = sum.wrapping_add(u32::from_le_bytes(dword));
    }
    sum
}

/// An entry's whole size for `len` descriptor bytes, and the pages it takes.
fn entry_size(len: usize) -> usize {
    core::mem::size_of::<Entry>() + len
}

/// Allocate an entry for `bytes`, its pages zeroed; none when the pages have no room.
fn alloc_entry(bytes: &[u8]) -> Option<NonNull<Entry>> {
    let size = entry_size(bytes.len());
    let at = pages().take(size.div_ceil(PAGE).max(1))?;
    Some(at.cast())
}

/// Free the entry at `at`, of `len` descriptor bytes, back to the pages.
///
/// # Safety
///
/// `at` came from one `alloc_entry` of those bytes, is not given back since, and nothing refers to
/// the entry any more: its refcount reached zero, and it is unlinked.
unsafe fn free_entry(at: NonNull<Entry>) {
    // SAFETY: the caller's contract: the entry lives until the give below.
    let len = unsafe { Live::new(at) }.header().len as usize;
    let size = entry_size(len);
    // SAFETY: the caller's contract.
    unsafe { pages().give(at.cast(), size.div_ceil(PAGE).max(1)) };
}

/// A shared security descriptor: a handle to a cache entry, reference-counted. Cloning takes a
/// reference, dropping releases one, and the last release frees the entry back to the pages — so
/// a handle copied out of the object directory keeps its entry alive for as long as it lives.
pub struct SdRef(Option<NonNull<Entry>>);

impl SdRef {
    /// No descriptor at all: an empty slice, which the access check reads as a denial in user
    /// mode (only a dead record and the pending slot's empty state hold it).
    pub const NONE: SdRef = SdRef(None);

    /// Whether it names no descriptor.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_none(&self) -> bool {
        self.0.is_none()
    }

    /// Whether it and `other` name the same entry.
    pub fn same(&self, other: &SdRef) -> bool {
        self.0 == other.0
    }

    /// The descriptor's bytes (self-relative), read through `f`: they are copied out of the
    /// entry into a fresh pool buffer first, so `f` gets a plain slice, and the copy needs no
    /// reach of the cache — the handle holds a reference, so the entry lives as long as the
    /// handle does. None when the pool has no room for the copy.
    pub fn with_bytes<R>(&self, f: impl FnOnce(&[u8]) -> R) -> Option<R> {
        match self.0 {
            None => Some(f(&[])),
            Some(at) => {
                // SAFETY: the handle's reference keeps the entry alive for the copy.
                let bytes = unsafe { Live::new(at) }.bytes();
                let mut buffer = PoolBuf::take(bytes.len())?;
                buffer.as_mut_slice().copy_from_slice(bytes);
                Some(f(buffer.as_slice()))
            }
        }
    }
}

impl PartialEq for SdRef {
    fn eq(&self, other: &Self) -> bool {
        self.same(other)
    }
}

impl Eq for SdRef {}

impl Clone for SdRef {
    fn clone(&self) -> Self {
        match self.0 {
            None => SdRef::NONE,
            Some(at) => {
                with(|_| {
                    // SAFETY: the handle's reference keeps the entry alive.
                    let header = unsafe { Live::new(at) }.header();
                    header.set_refs(header.refs() + 1);
                });
                SdRef(Some(at))
            }
        }
    }
}

impl Drop for SdRef {
    fn drop(&mut self) {
        if let Some(at) = self.0.take() {
            with(|cache| {
                // SAFETY: the handle's reference, one of the entry's, keeps it alive until it is
                // released here.
                let entry = unsafe { Live::new(at) };
                let refs = entry.header().refs() - 1;
                if refs == 0 {
                    cache.unlink(entry);
                    // SAFETY: the count reached zero with the cache reached, so no handle names
                    // the entry, and it is unlinked: nothing refers to it any more.
                    unsafe { free_entry(at) };
                } else {
                    entry.header().set_refs(refs);
                }
            });
        }
    }
}

impl fmt::Debug for SdRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let len = self.with_bytes(|bytes| bytes.len()).unwrap_or(0);
        f.debug_tuple("SdRef").field(&len).finish()
    }
}

/// Log `bytes` into the cache: the entry holding them, with a new reference on it (inserting a
/// fresh entry when none holds them), as a handle. None when the pages have no room for a new
/// entry.
pub fn log(bytes: &[u8]) -> Option<SdRef> {
    with(|cache| cache.log(bytes))
}

/// Take another reference on `handle`'s entry, as a new handle to it: the clone of the handle.
#[cfg_attr(not(test), allow(dead_code))]
pub fn reference(handle: SdRef) -> SdRef {
    handle.clone()
}

/// Release `handle`'s reference, freeing the entry when it was the last: the drop of the handle.
#[cfg_attr(not(test), allow(dead_code))]
pub fn dereference(handle: SdRef) {
    drop(handle)
}

/// How many entries the cache holds (the host tests' own).
#[cfg(test)]
pub fn entries() -> usize {
    with(|cache| cache.entries)
}

/// The reference count of the entry `handle` names (the host tests' own).
#[cfg(test)]
pub fn refs(handle: &SdRef) -> u32 {
    with(|_| match handle.0 {
        None => 0,
        // SAFETY: the handle's reference keeps the entry alive.
        Some(at) => unsafe { Live::new(at) }.header().refs(),
    })
}

/// A buffer of `len` bytes from the pool (the nonpaged pool on target, the host allocator in
/// host builds), zeroed, given back when dropped: the scratch a capture, a query's answer or a
/// merge's result is built in, at whatever length it takes.
pub struct PoolBuf {
    block: cm::Pages,
}

impl PoolBuf {
    /// A zeroed buffer of `len` bytes; none when the pool has no room.
    pub fn take(len: usize) -> Option<PoolBuf> {
        Some(PoolBuf {
            block: cm::allocate(len)?,
        })
    }

    /// The buffer's bytes.
    pub fn as_slice(&self) -> &[u8] {
        AsRef::as_ref(&self.block)
    }

    /// The buffer's bytes, to write.
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        AsMut::as_mut(&mut self.block)
    }
}

impl Deref for PoolBuf {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl PartialEq for PoolBuf {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl fmt::Debug for PoolBuf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PoolBuf")
            .field("len", &self.as_slice().len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    //! The cache's host tests, on the test thread's own pages: a hit shares the entry, a miss makes
    //! one, a hash collision is settled by the bytes, the count goes up and down and frees at zero,
    //! and a descriptor past any fixed bound is stored whole.

    use super::*;

    thread_local! {
        /// The pages this test thread's cache takes from.
        static PAGES: core::cell::Cell<&'static crate::slots::HostPages> =
            core::cell::Cell::new(&crate::slots::KERNEL_PAGES);
    }

    /// The pages the cache takes from, on this test thread.
    pub(super) fn pages() -> &'static crate::slots::HostPages {
        PAGES.with(core::cell::Cell::get)
    }

    /// From now on, this thread's cache takes from `count` pages only.
    fn budget(count: usize) {
        pages().set_budget(count);
    }

    /// A descriptor's bytes of `len`, all `fill`: distinct lengths give distinct descriptors.
    fn sd(len: usize, fill: u8) -> Vec<u8> {
        vec![fill; len]
    }

    /// A handle's descriptor bytes, copied out of its entry.
    fn bytes(handle: &SdRef) -> Vec<u8> {
        handle.with_bytes(|bytes| bytes.to_vec()).unwrap()
    }

    /// A fresh cache and fresh pages of this thread's own, for a test that counts entries or held
    /// pages: every take and give of the test then goes to the one pages instance.
    fn rig() {
        PAGES.with(|cell| {
            cell.set(Box::leak(Box::new(crate::slots::HostPages::with_budget(
                usize::MAX,
            ))))
        });
        fresh();
    }

    /// Empty the cache: every entry unlinked and its pages given back.
    fn fresh() {
        loop {
            let head = with(|cache| cache.buckets.iter().copied().find_map(|head| head));
            let Some(at) = head else { break };
            with(|cache| {
                // SAFETY: the entry is chained, so live while the cache is reached.
                cache.unlink(unsafe { Live::new(at) });
                // SAFETY: the entry is unlinked, and the test drops no handle to it after.
                unsafe { free_entry(at) };
            });
        }
        assert_eq!(entries(), 0);
    }

    /// Logging the same bytes twice names one entry, with the count up: a hit shares, a miss makes.
    #[test]
    fn a_hit_shares_one_entry_and_a_miss_makes_one() {
        rig();
        let a = log(&sd(20, 1)).unwrap();
        assert_eq!(entries(), 1);
        assert_eq!(refs(&a), 1);
        let b = log(&sd(20, 1)).unwrap();
        assert_eq!(entries(), 1, "the same bytes log to the same entry");
        assert!(a.same(&b));
        assert_eq!(refs(&a), 2);
        assert_eq!(bytes(&a), sd(20, 1));

        let c = log(&sd(20, 2)).unwrap();
        assert_eq!(entries(), 2, "different bytes get their own entry");
        assert!(!a.same(&c));
        assert_eq!(refs(&c), 1);

        // A handle cloned out of the table takes a reference, and dropping it releases one.
        let d = a.clone();
        assert_eq!(refs(&a), 3);
        drop(d);
        assert_eq!(refs(&a), 2);
        drop(b);
        assert_eq!(refs(&a), 1);
        assert_eq!(entries(), 2, "the entry lives while a reference does");
        drop(a);
        drop(c);
        assert_eq!(entries(), 0);
    }

    /// Two descriptors that hash alike — their dwords in the other order — still get entries of
    /// their own: the full hash matches and the byte compare refuses.
    #[test]
    fn a_hash_collision_is_settled_by_the_bytes() {
        rig();
        // 0x01010101 + 0x02020202 and 0x02020202 + 0x01010101: the same sum, different bytes.
        let one = [1u8, 1, 1, 1, 2, 2, 2, 2];
        let other = [2u8, 2, 2, 2, 1, 1, 1, 1];
        assert_eq!(hash(&one), hash(&other), "the dword sum collides");
        assert_ne!(one, other);

        let a = log(&one).unwrap();
        let b = log(&other).unwrap();
        assert_eq!(entries(), 2, "the byte compare keeps them apart");
        assert!(!a.same(&b));
        assert_eq!(bytes(&a), one);
        assert_eq!(bytes(&b), other);
        // The same two again: still two entries, one hit each.
        assert!(log(&one).unwrap().same(&a));
        assert!(log(&other).unwrap().same(&b));
        assert_eq!(entries(), 2);
        drop(a);
        drop(b);
    }

    /// A descriptor that hashes alike because it only adds zero bytes is still its own: the
    /// lengths differ, so the byte compare refuses whichever is logged first.
    #[test]
    fn a_zero_padded_descriptor_is_not_its_prefix() {
        rig();
        let short = [1u8, 2, 3, 4];
        let long = [1u8, 2, 3, 4, 0, 0, 0, 0];
        assert_eq!(hash(&short), hash(&long), "zero dwords add nothing");
        let a = log(&short).unwrap();
        let b = log(&long).unwrap();
        assert!(!a.same(&b), "the longer one is not the shorter's entry");
        assert_eq!(bytes(&b), long);
        let c = log(&short).unwrap();
        assert!(c.same(&a) && !c.same(&b), "nor the shorter the longer's");
        assert_eq!(entries(), 2);
    }

    /// The last reference frees the entry back to the pages: the count reaches zero, the entry
    /// leaves the table, and its pages go back.
    #[test]
    fn the_last_reference_frees_the_entry_to_the_pages() {
        rig();
        let held_before = pages().held();
        let a = log(&sd(64, 7)).unwrap();
        let b = a.clone();
        let c = reference(a.clone());
        assert_eq!(refs(&a), 3);
        assert_eq!(entries(), 1);

        dereference(b);
        assert_eq!(refs(&a), 2);
        assert_eq!(entries(), 1, "not the last");
        let held = pages().held();
        assert!(held > held_before, "the entry holds pages");

        drop(c);
        assert_eq!(refs(&a), 1);
        dereference(a);
        assert_eq!(entries(), 0, "freed at zero");
        assert_eq!(pages().held(), held_before, "its pages went back");
    }

    /// A descriptor past any fixed bound is stored whole: a 300-byte one, and a 5 KiB one, both
    /// read back byte for byte.
    #[test]
    fn a_descriptor_past_256_bytes_is_stored_whole() {
        rig();
        for len in [257usize, 300, 5 * 1024 + 8] {
            let bytes_vec = sd(len, 0xAB);
            let a = log(&bytes_vec).unwrap();
            assert_eq!(bytes(&a), bytes_vec, "{len} bytes");
            assert_eq!(refs(&a), 1);
            // And it shares on a hit, at that length too.
            let b = log(&bytes_vec).unwrap();
            assert!(a.same(&b));
            assert_eq!(bytes(&a).len(), len);
            drop(a);
            drop(b);
        }
        assert_eq!(entries(), 0);
    }

    /// No room in the pages for a new entry: `log` gives none, and what is already cached still
    /// answers. An empty descriptor logs as an entry of its own (one byte).
    #[test]
    fn a_spent_pool_refuses_a_new_entry_only() {
        rig();
        let a = log(&sd(20, 3)).unwrap();
        budget(0);
        assert!(log(&sd(20, 4)).is_none(), "no pages for a new entry");
        let hit = log(&sd(20, 3)).unwrap();
        assert!(hit.same(&a), "a hit needs no pages");
        assert_eq!(entries(), 1);
        assert_eq!(refs(&a), 2, "the hit took a reference");
        drop(hit);
        budget(usize::MAX);
        drop(a);
        assert_eq!(entries(), 0);
    }

    /// The scratch buffer: zeroed at its length, writable through its slice, compared and
    /// debugged by its bytes, at whatever length it takes.
    #[test]
    fn a_pool_buffer_holds_its_bytes() {
        rig();
        let mut buf = PoolBuf::take(5000).unwrap();
        assert_eq!(buf.len(), 5000);
        assert!(buf.as_slice().iter().all(|&b| b == 0), "zeroed");
        buf.as_mut_slice()[4999] = 9;
        assert_eq!(buf[4999], 9);
        assert!(buf.as_slice()[..4].iter().all(|&b| b == 0));
        assert_eq!(format!("{:?}", buf), "PoolBuf { len: 5000 }");
        let same = PoolBuf::take(5000).unwrap();
        assert_ne!(buf, same, "one byte written apart");
        buf.as_mut_slice()[4999] = 0;
        assert_eq!(buf, same);
        assert!(PoolBuf::take(0).is_some(), "an empty buffer takes a block");
    }

    /// The empty handle names nothing, clones and drops as nothing, and reads as an empty slice.
    #[test]
    fn the_none_handle_is_inert() {
        rig();
        assert!(SdRef::NONE.is_none());
        assert_eq!(bytes(&SdRef::NONE), Vec::<u8>::new());
        assert_eq!(refs(&SdRef::NONE), 0);
        let clone = SdRef::NONE.clone();
        assert!(clone.is_none());
        assert!(SdRef::NONE.same(&clone));
        drop(clone);
        drop(SdRef::NONE);
        assert_eq!(entries(), 0);
        assert_eq!(format!("{:?}", SdRef::NONE), "SdRef(0)");
    }
}
