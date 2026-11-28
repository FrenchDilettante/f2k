//! The tests' fake of [`Pages`]: page tables as a map, frames numbered from 1 MiB, every call on
//! a frame recorded. The memory manager's tests and the sections' share it; a test that wants no
//! frames at all sets a `budget` of none, one that only reads entries plants them.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::mem::phys::{PhysAddr, PhysWord};
use crate::mem::pte::EntryWord;
use crate::mem::vm::{AddressSpace, Kind, Maximum, Pages, GRANULARITY, PAGE, PAGE_READWRITE};

/// Page tables as a map, frames numbered from 1 MiB: their extra holders, their words and their
/// contents (a frame's first word stands for its contents), the frames given back, the backing
/// slots released, the frames activated off a list, how many more frames there are to give (none:
/// no end), and the grants a test hands out on top of the budget (a relief's frames, shared with
/// the test through the `Rc`).
#[derive(Default)]
pub struct FakePages {
    pub entries: HashMap<u32, EntryWord>,
    pub next: u32,
    pub freed: Vec<PhysAddr>,
    pub discarded: Vec<u32>,
    pub activated: Vec<PhysAddr>,
    pub holders: HashMap<PhysAddr, u32>,
    pub words: HashMap<(PhysAddr, u32), PhysWord>,
    pub budget: Option<u32>,
    pub grants: Rc<Cell<u32>>,
}

impl Pages for FakePages {
    fn entry(&self, va: u32) -> EntryWord {
        *self.entries.get(&va).unwrap_or(&0)
    }

    fn set_entry(&mut self, va: u32, entry: EntryWord) {
        self.entries.insert(va, entry);
    }

    fn zeroed_frame(&mut self) -> Option<PhysAddr> {
        if self.grants.get() > 0 {
            self.grants.set(self.grants.get() - 1);
        } else if let Some(budget) = &mut self.budget {
            *budget = budget.checked_sub(1)?;
        }
        self.next += 1;
        Some(PhysAddr::new(0x0010_0000 + self.next * PAGE))
    }

    fn free_frame(&mut self, frame: PhysAddr) {
        match self.holders.get_mut(&frame) {
            Some(extra) if *extra > 0 => *extra -= 1,
            _ => self.freed.push(frame),
        }
    }

    fn share_frame(&mut self, frame: PhysAddr) {
        *self.holders.entry(frame).or_default() += 1;
    }

    fn frame_shared(&self, frame: PhysAddr) -> bool {
        self.holders.get(&frame).is_some_and(|&extra| extra > 0)
    }

    fn copy_frame(&mut self, from: PhysAddr, to: PhysAddr) {
        let word = self.frame_word(from, 0);
        self.set_frame_word(to, 0, word);
    }

    fn frame_word(&self, frame: PhysAddr, index: u32) -> PhysWord {
        *self.words.get(&(frame, index)).unwrap_or(&0)
    }

    fn set_frame_word(&mut self, frame: PhysAddr, index: u32, value: PhysWord) {
        self.words.insert((frame, index), value);
    }

    fn activate_frame(&mut self, frame: PhysAddr) {
        self.activated.push(frame);
        // The transition entry's hold on the frame drops with the re-fault.
        if let Some(extra) = self.holders.get_mut(&frame).filter(|extra| **extra > 0) {
            *extra -= 1;
        }
    }

    fn discard_backing(&mut self, slot: u32) {
        self.discarded.push(slot);
    }
}

/// A data section's mapping, numbered.
pub fn section(index: u16) -> crate::ob::Mapping {
    crate::ob::Mapping::Section(crate::ob::ObjectId {
        kind: crate::ob::ObjectType::Section,
        index,
        generation: 0,
    })
}

/// Reserve a view's region at `base`, a granule.
pub fn view_region(space: &mut AddressSpace, base: u32) {
    space
        .reserve(
            Some(base),
            GRANULARITY,
            PAGE_READWRITE,
            Kind::Mapped(Maximum::Write),
        )
        .unwrap();
}

/// An empty space on the heap.
pub fn space() -> Box<AddressSpace> {
    Box::new(AddressSpace::new())
}
