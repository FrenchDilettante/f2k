//! The frame database's tests' kit: a small database whose hooks record every firing.

use super::super::phys::Pfn;
use super::{ColorTables, FrameDb, FrameEntry, FrameHooks, FrameState, DEFAULT_COLOR_COUNT};

pub(super) const TABLE: usize = 64;

/// Records every hook firing so tests can assert on side effects.
#[derive(Debug, Default, PartialEq)]
pub(super) struct RecordingHooks {
    pub(super) zeroed: Vec<Pfn>,
    pub(super) stamped: Vec<Pfn>,
    pub(super) restored: Vec<Pfn>,
    pub(super) reclaim: u32,
    pub(super) low: u32,
    pub(super) high: u32,
    pub(super) zeroing: u32,
}

impl FrameHooks for RecordingHooks {
    fn zero_frame(&mut self, frame: Pfn) {
        self.zeroed.push(frame);
    }

    fn stamp_zeroed(&mut self, frame: Pfn) {
        self.stamped.push(frame);
    }

    fn restore_transition(&mut self, frame: Pfn) {
        self.restored.push(frame);
    }

    fn reclaim_frames(&mut self) {
        self.reclaim += 1;
    }

    fn available_low(&mut self) {
        self.low += 1;
    }

    fn available_high(&mut self) {
        self.high += 1;
    }

    fn zeroing_needed(&mut self) {
        self.zeroing += 1;
    }
}

pub(super) fn new_db() -> FrameDb<RecordingHooks> {
    let table: &'static mut [FrameEntry] =
        Box::leak(vec![FrameEntry::new(); TABLE].into_boxed_slice());
    let buckets: &'static mut ColorTables = Box::leak(Box::new(ColorTables::new()));
    FrameDb::new(
        table,
        buckets,
        DEFAULT_COLOR_COUNT,
        RecordingHooks::default(),
    )
}

/// The frames numbered `numbers`.
pub(super) fn pfns(numbers: &[u32]) -> Vec<Pfn> {
    numbers.iter().copied().map(Pfn::new).collect()
}

pub(super) fn release_all(db: &mut FrameDb<RecordingHooks>, state: FrameState, frames: &[u32]) {
    for &f in frames {
        db.release(Pfn::new(f), state);
    }
}

pub(super) fn db_with_colors(colors: usize) -> FrameDb<RecordingHooks> {
    let table: &'static mut [FrameEntry] =
        Box::leak(vec![FrameEntry::new(); TABLE].into_boxed_slice());
    let buckets: &'static mut ColorTables = Box::leak(Box::new(ColorTables::new()));
    FrameDb::new(table, buckets, colors, RecordingHooks::default())
}
