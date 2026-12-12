// Not yet wired into a caller; consumed as the slices land.
#![allow(dead_code)]
//! A frame's entry (Windows 2000's MMPFN): its state, flags, list links, holders and its
//! back-link to an image segment's frame table.

use super::super::phys::{Pfn, PhysWord};
use super::PRIMARY_COLOR;

/// A frame's lifecycle state: one of the six lists, or off-list ([`FrameState::Active`],
/// [`FrameState::Transition`]). The groupings below are policy: "available" states satisfy
/// allocations (zeroed/free/standby), "colored" ones keep per-color chains (zeroed/free),
/// "transition" ones count in the transition tallies (standby/modified/modified-no-write).
///
/// `Active` is discriminant 0 on purpose: a fresh [`FrameEntry`] is then all-zero, so zeroed memory
/// is a valid fresh entry and the boot makes the database by zeroing its frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameState {
    /// In use; not on any list. Discriminant 0.
    Active,
    /// Ready for use, contents already zeroed.
    Zeroed,
    /// Ready for use, contents undefined.
    Free,
    /// Removed from a working set, contents intact on backing store.
    Standby,
    /// Dirty, waiting to be written out.
    Modified,
    /// Dirty, but write-back is suppressed.
    ModifiedNoWrite,
    /// Failed hardware; never allocated.
    Bad,
    /// Between working set and standby; not on any list.
    Transition,
}

impl FrameState {
    /// Frames in these states satisfy allocations and count as available.
    pub const fn counts_as_available(self) -> bool {
        matches!(
            self,
            FrameState::Zeroed | FrameState::Free | FrameState::Standby
        )
    }

    /// Frames in these states are threaded onto per-color chains.
    pub const fn has_color_chain(self) -> bool {
        matches!(self, FrameState::Zeroed | FrameState::Free)
    }

    /// Frames in these states count towards the transition tallies.
    pub const fn is_transition(self) -> bool {
        matches!(
            self,
            FrameState::Standby | FrameState::Modified | FrameState::ModifiedNoWrite
        )
    }

    /// Frames in these states currently sit on a list.
    pub const fn is_list_state(self) -> bool {
        !matches!(self, FrameState::Active | FrameState::Transition)
    }
}

/// Per-frame flags. Cleared by allocation paths that pop a list head; left untouched when a
/// specific frame is taken, so the caller can finish its own state transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FrameFlags(u16);

impl FrameFlags {
    /// The frame contents are invalid after an I/O error.
    pub const IN_PAGE_ERROR: Self = Self(1 << 4);
    /// Page contents were modified while in use.
    pub const MODIFIED: Self = Self(1 << 0);
    /// The frame backs a prototype PTE (shared transition accounting): it is an image segment's,
    /// and its entry's [`FrameEntry::prototype`] names the frame-table slot naming it.
    pub const PROTOTYPE_PTE: Self = Self(1 << 3);
    /// A read is in flight for this frame.
    pub const READ_IN_PROGRESS: Self = Self(1 << 1);
    /// The frame is scheduled for removal: divert it to the Bad list instead of any available list
    /// on release.
    pub const REMOVAL_REQUESTED: Self = Self(1 << 5);
    /// A write is in flight for this frame.
    pub const WRITE_IN_PROGRESS: Self = Self(1 << 2);

    pub const fn empty() -> Self {
        Self(0)
    }

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    pub fn remove(&mut self, other: Self) {
        self.0 &= !other.0;
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// A list link: the next or previous frame on a list or a color chain, or none. Frame 0 is
/// reserved and never on a list, so it stands for "none" and a link takes one word.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Link(PhysWord);

impl Link {
    /// No frame.
    pub(super) const NONE: Link = Link(0);

    /// The frame linked to, if any.
    pub(super) const fn get(self) -> Option<Pfn> {
        if self.0 == 0 {
            None
        } else {
            Some(Pfn::new(self.0))
        }
    }
}

impl From<Option<Pfn>> for Link {
    fn from(frame: Option<Pfn>) -> Link {
        match frame {
            Some(frame) => {
                debug_assert!(frame != Pfn::ZERO, "frame 0 is never linked");
                Link(frame.get())
            }
            None => Link::NONE,
        }
    }
}

impl PartialEq<Option<Pfn>> for Link {
    fn eq(&self, other: &Option<Pfn>) -> bool {
        self.get() == *other
    }
}

impl core::fmt::Debug for Link {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.get().fmt(f)
    }
}

/// A frame's entry (Windows 2000's MMPFN); the links mean something only while it is on a list.
///
/// Kept compact ([`FRAME_ENTRY_BYTES`]): the database holds one per physical frame, a million of
/// them for 4 GiB, so every field takes the width it needs and no more (Windows 2000's MMPFN takes
/// 24 bytes). An all-zero entry is a fresh one ([`FrameEntry::new`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameEntry {
    pub(super) next: Link,
    pub(super) prev: Link,
    pub(super) next_color: Link,
    /// The in-use frame's holders beyond its first ([`FrameDb::share`]): the views of a section
    /// mapping its frame, besides the section, or the transition entry naming a standby frame.
    /// Zero for a frame with one holder, and for every frame on a list no entry names.
    pub share_count: u32,
    /// The image segment's frame-table slot naming the frame ([`Self::prototype`]): the table's
    /// frame (0: none) and the slot's index there, kept apart so the entry packs.
    prototype_table: PhysWord,
    prototype_slot: u16,
    /// State flags; see [`FrameFlags`].
    pub flags: FrameFlags,
    /// Outstanding references (I/O or mapping).
    pub refcount: u16,
    /// Current lifecycle state of the frame.
    pub state: FrameState,
    /// Primary cache color (always [`PRIMARY_COLOR`] on this platform).
    pub color: u8,
}

/// The bytes one [`FrameEntry`] takes in the database: the database's size is this times the
/// frames it describes.
pub const FRAME_ENTRY_BYTES: usize = 28;

const _: () = assert!(core::mem::size_of::<FrameEntry>() == FRAME_ENTRY_BYTES);

/// A frame's back-link to the slot of an image segment's frame table naming it: the table's frame
/// and the slot's index there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prototype {
    pub table: core::num::NonZeroU32,
    pub slot: u16,
}

impl Prototype {
    /// The slot `slot` of the frame table in frame `table` (never frame 0, which is reserved).
    pub fn new(table: Pfn, slot: u32) -> Prototype {
        Prototype {
            table: core::num::NonZeroU32::new(table.get()).expect("a frame table is never frame 0"),
            slot: u16::try_from(slot).expect("a frame table's slot"),
        }
    }
}

impl FrameEntry {
    /// A fresh frame: off-list, no flags, no references. All zero bits.
    pub const fn new() -> Self {
        FrameEntry {
            next: Link::NONE,
            prev: Link::NONE,
            next_color: Link::NONE,
            share_count: 0,
            prototype_table: 0,
            prototype_slot: 0,
            flags: FrameFlags::empty(),
            refcount: 0,
            state: FrameState::Active,
            color: PRIMARY_COLOR as u8,
        }
    }

    /// The image segment's frame-table slot naming the frame (NT's PteAddress back to the
    /// prototype PTE), while [`FrameFlags::PROTOTYPE_PTE`] is set: kept while the frame is in use
    /// and while it waits on Standby for its segment's revival; gone once the frame leaves for any
    /// other list or is handed out again (the slot then names a frame that is no longer its own).
    pub fn prototype(&self) -> Option<Prototype> {
        let table = core::num::NonZeroU32::new(self.prototype_table)?;
        Some(Prototype {
            table,
            slot: self.prototype_slot,
        })
    }

    /// Set or clear the back-link ([`Self::prototype`]).
    pub(super) fn set_prototype(&mut self, prototype: Option<Prototype>) {
        (self.prototype_table, self.prototype_slot) =
            prototype.map_or((0, 0), |prototype| (prototype.table.get(), prototype.slot));
    }
}

impl Default for FrameEntry {
    fn default() -> Self {
        Self::new()
    }
}
