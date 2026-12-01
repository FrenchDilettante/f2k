//! The host tests' store: a RAM disk standing in for the boot volume's file.

use std::vec::Vec;

use super::{Page, PageStore, StoreError, PAGE_BYTES};

/// A RAM disk as the store: a byte buffer that grows on `set_len` (zero-filling), refuses
/// every operation while `fail` is set, caps its length at `max`, and records the offsets
/// read and written.
pub struct RamDisk {
    pub data: Vec<u8>,
    pub max: u64,
    pub fail: bool,
    pub reads: Vec<u64>,
    pub writes: Vec<u64>,
    /// The lengths `set_len` was asked for, in order.
    pub lens: Vec<u64>,
}

impl RamDisk {
    pub fn new(max: u64) -> RamDisk {
        RamDisk {
            data: Vec::new(),
            max,
            fail: false,
            reads: Vec::new(),
            writes: Vec::new(),
            lens: Vec::new(),
        }
    }

    /// A disk holding an earlier boot's file: `pages` pages of `byte`.
    pub fn holding(pages: u64, byte: u8) -> RamDisk {
        let mut disk = RamDisk::new(u64::MAX);
        disk.data = vec![byte; pages as usize * PAGE_BYTES];
        disk
    }
}

impl PageStore for RamDisk {
    fn read_at(&mut self, offset: u64, page: &mut Page) -> Result<(), StoreError> {
        if self.fail {
            return Err(StoreError::Io);
        }
        let start = offset as usize;
        let end = start + PAGE_BYTES;
        if end > self.data.len() {
            return Err(StoreError::Io);
        }
        self.reads.push(offset);
        page.copy_from_slice(&self.data[start..end]);
        Ok(())
    }

    fn write_at(&mut self, offset: u64, page: &Page) -> Result<(), StoreError> {
        if self.fail {
            return Err(StoreError::Io);
        }
        let start = offset as usize;
        let end = start + PAGE_BYTES;
        if end > self.data.len() {
            return Err(StoreError::Io);
        }
        self.writes.push(offset);
        self.data[start..end].copy_from_slice(page);
        Ok(())
    }

    fn set_len(&mut self, len: u64) -> Result<(), StoreError> {
        if self.fail {
            return Err(StoreError::Io);
        }
        if len > self.max {
            return Err(StoreError::NoSpace);
        }
        self.lens.push(len);
        self.data.resize(len as usize, 0);
        Ok(())
    }
}

/// A page filled with `byte`.
pub fn page(byte: u8) -> Page {
    [byte; PAGE_BYTES]
}
