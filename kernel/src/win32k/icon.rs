//! Cursors and icons: the records behind HCURSORs and HICONs, and the services LoadIcon,
//! LoadCursor, CreateIcon, CreateCursor, CopyImage, GetIconInfo, DrawIconEx and DestroyIcon come
//! through. A record holds its size, its hotspot and where it was loaded from, and its image: an
//! icon's or cursor's mask and color image (rtl::icon::image's layout, Windows 2000's hbmMask and
//! hbmColor in one block of the pool), which user32 hands in when it makes the record and reads
//! back to draw it (DrawIconEx) or to make GetIconInfo's bitmaps, and the image the pointer draws
//! of it ([`CursorTable::image`]: its AND and XOR masks and its hotspot, 32 by 32). The pointer
//! draws a stock cursor with the image of its IDC_ id ([`super::pointer::shapes`]) until
//! SetSystemCursor gives it one of its own.
//!
//! A cursor or icon is a record in the table ([`CursorTable`]), named by a generation-tagged id
//! ([`CursorId`]), the object manager's pattern, with a handle into the user handle table
//! ([`super::handle`]). The table is the class registry's ([`super::class::Registry`]): a class
//! holds its icon, small icon and cursor locked, and registering a class validates their handles
//! here. A record made for a process belongs to it and goes at its end; a record the class
//! registry synthesizes (a class's small icon) is the class's, and secret: GetClassInfo hides it.
//!
//! LoadIcon, as Windows 2000's user32 runs it, picks the image of a module's group icon and asks
//! for the icon already loaded from that resource at that size (NtUserFindExistingCursorIcon);
//! failing one, it has an empty record made (NtUserCallNoParam's NO_PARAM_CREATE_EMPTY_CURSOR) and
//! fills it in (NtUserSetCursorIconData), shared (LR_SHARED): the one icon of its resource and
//! size, which LoadIcon answers again.
//!
//! The stock cursors (IDC_*) and icons (IDI_*) are records of the system's, made at the boot
//! ([`CursorTable::make_stock`]), with handles of the table as every other object's: Windows 2000
//! loads them from user32's own resources into shared objects of the system's, which LoadCursor
//! and LoadIcon with no module find (FindExistingCursorIcon on user32's module). The module 0 names
//! the system's, and their resource is the IDC_ or IDI_ id. A stock cursor's image is the
//! pointer's own of its id, which NtUserGetIconInfo hands out as a monochrome image; a stock icon
//! holds none, and user32 draws its own art of its IDI_ id (as every record of the module 0 and an
//! IDI_ id: a copy of one, a class's small icon). No process owns them and none destroys them.
//!
//! The services (F2K's argument lists, see [`crate::win32k`]; Windows 2000's numbers):
//!
//! - NtUserFindExistingCursorIcon (0x116F): the shared icon or cursor of a module's resource at a
//!   size, or a stock one;
//! - NtUserSetCursorIconData (0x11EE): an empty record filled in (rtl::icon's CursorData), and its
//!   image with it (rtl::icon::image's bytes, none for a record without);
//! - NtUserGetIconInfo (0x118C): what a record holds, as rtl::icon's CursorData, and its image's
//!   bytes;
//! - NtUserDestroyCursor (0x1156): DestroyIcon's and DestroyCursor's record destroyed;
//! - NtUserSetSystemCursor (0x1205): a stock cursor given a program's cursor's image, the program's
//!   cursor destroyed.

use rtl::icon::image::{write_image, Image as ImageBytes, ImageHeader};
use rtl::icon::{CursorData, ICON_SIZE, RT_CURSOR, RT_ICON, STOCK_CURSORS, STOCK_ICONS};

use super::class::Owner;
pub use super::clipboard::{allocate, Block};
use super::handle::{Refusal, UserHandles, UserObject};
use super::pointer::Shape;
use crate::slots::{Id, LowestFirst, Record, Slots};
use crate::status::*;

/// A handle naming no cursor or icon: ERROR_INVALID_CURSOR_HANDLE (1402), the Win32 error itself
/// in a FACILITY_NTWIN32 status, which user32 hands to GetLastError as is.
pub const INVALID_CURSOR_HANDLE: NtStatus =
    NtStatus::from_win32(rtl::winerror::ERROR_INVALID_CURSOR_HANDLE);

/// The cursor table's kind of id.
pub enum CursorTag {}

/// A cursor or icon's id: its slot in the table and the slot's uniqueness count, which moves on
/// when the record is destroyed, so a destroyed cursor's id names nothing.
pub type CursorId = Id<CursorTag>;

impl CursorId {
    /// The id of the slot `index`, its first count (the handle table's tests).
    #[cfg(test)]
    pub const fn for_tests(index: u16) -> Self {
        Id::new(index, 1)
    }
}

/// One cursor or icon record.
#[derive(Clone, Copy)]
struct Cursor {
    handle: u32,
    locks: u32,
    /// A system-created copy, which apps never see (hidden as null by GetClassInfo).
    secret: bool,
    is_icon: bool,
    /// The process it was made for; none for a record the class registry made.
    owner: Option<Owner>,
    /// What NtUserSetCursorIconData filled in (all zero for an empty record).
    data: CursorData,
    /// A cursor's own image, when it was given one.
    image: Option<ImageId>,
}

impl Cursor {
    const EMPTY: Self = Cursor {
        handle: 0,
        locks: 0,
        secret: false,
        is_icon: false,
        owner: None,
        data: CursorData {
            is_icon: 0,
            width: 0,
            height: 0,
            hotspot_x: 0,
            hotspot_y: 0,
            bits_per_pixel: 0,
            module: 0,
            resource: 0,
            shared: 0,
        },
        image: None,
    };
}

// SAFETY: `write_fresh` writes a whole record.
unsafe impl Record for Cursor {
    unsafe fn write_fresh(at: *mut Self, _: u32) {
        // SAFETY: the caller's contract.
        unsafe { at.write(Cursor::EMPTY) };
    }
}

/// The image table's kind of id.
pub enum ImageTag {}

/// A cursor's image's id in the image table.
pub type ImageId = Id<ImageTag>;

/// A record's image: its bytes (rtl::icon::image's layout), a block of the pool, and what the
/// pointer draws of it. Its owner takes the block before the slot is freed.
struct Image {
    shape: Shape,
    pixels: Option<Block>,
}

// SAFETY: `write_fresh` writes a whole record.
unsafe impl Record for Image {
    unsafe fn write_fresh(at: *mut Self, _: u32) {
        // SAFETY: the caller's contract.
        unsafe {
            at.write(Image {
                shape: Shape::CLEAR,
                pixels: None,
            })
        };
    }
}

/// The side of a class's small icon, SM_CXSMICON and SM_CYSMICON.
const SMALL_ICON: i32 = 16;

/// The hotspot Windows 2000's GetIconInfo answers for every stock cursor (the icons capture's
/// arrow, I-beam, hourglass and cross), whatever the pointer's own images put theirs at.
const STOCK_HOTSPOT: i32 = 10;

/// Images to a chunk: one page's worth.
const IMAGES_PER_CHUNK: usize = crate::slots::per_page::<Image>();

const _: () = assert!(Slots::<Image, LowestFirst<ImageTag>, IMAGES_PER_CHUNK>::CHUNK_PAGES == 1);

/// Cursor records to a chunk: one page's worth.
const CURSORS_PER_CHUNK: usize = crate::slots::per_page::<Cursor>();

const _: () = assert!(Slots::<Cursor, LowestFirst<CursorTag>, CURSORS_PER_CHUNK>::CHUNK_PAGES == 1);

/// The cursor and icon records, in slots of the slot pool ([`crate::slots`]) grown a page at a
/// time under the window manager's lock, taken lowest free first as the fixed array was; every
/// lookup checked. Their handles are the user handle table's ([`UserHandles`], the window
/// registry's), which the calls that make, find or destroy a record are lent.
pub struct CursorTable {
    slots: Slots<Cursor, LowestFirst<CursorTag>, CURSORS_PER_CHUNK>,
    images: Slots<Image, LowestFirst<ImageTag>, IMAGES_PER_CHUNK>,
}

impl CursorTable {
    /// Write an empty table at `at`.
    pub fn write_empty(at: super::place::Place<'_, CursorTable>) {
        at.write(CursorTable {
            slots: Slots::new(),
            images: Slots::new(),
        });
    }

    /// The record `id` names: a destroyed cursor's reads as the empty record its destroy left,
    /// as it did in the fixed array (a class may still hold the id), never as the slot's next
    /// record.
    fn at(&self, id: CursorId) -> &Cursor {
        self.slots.get(id).unwrap_or(&Cursor::EMPTY)
    }

    /// The live record `id` names, to change. Only for an id just made or validated.
    fn at_mut(&mut self, id: CursorId) -> &mut Cursor {
        self.slots.get_mut(id).expect("a live cursor id")
    }

    /// The lock count of `id`'s record, when it is live: a destroyed record's locks are nobody's.
    fn locks_mut(&mut self, id: CursorId) -> Option<&mut u32> {
        self.slots.get_mut(id).map(|record| &mut record.locks)
    }

    /// A new cursor or icon record of the window manager's own with its handle in `handles`;
    /// none when the handle table is full or no page is left for the record.
    pub fn make(
        &mut self,
        handles: &mut UserHandles,
        is_icon: bool,
        secret: bool,
    ) -> Option<(CursorId, u32)> {
        self.make_for(handles, None, is_icon, secret).ok()
    }

    /// A new cursor or icon record of the process `owner` (none: the window manager's own) with
    /// its handle in `handles`, counted against the process's USER quota: the refusal when the
    /// process is at its quota or the handle table at its ceiling
    /// ([`Refusal::NoMoreUserHandles`]), or no page is left for the record or the handle
    /// ([`Refusal::NoMemory`]).
    fn make_for(
        &mut self,
        handles: &mut UserHandles,
        owner: Option<Owner>,
        is_icon: bool,
        secret: bool,
    ) -> Result<(CursorId, u32), Refusal> {
        let (id, record) = self
            .slots
            .allocate_or_grow(0, super::pages())
            .map_err(|_| Refusal::NoMemory)?;
        let handle = match handles.insert(owner, UserObject::Cursor(id)) {
            Ok(handle) => handle,
            Err(refusal) => {
                self.slots.free(id);
                return Err(refusal);
            }
        };
        *record = Cursor {
            handle,
            secret,
            is_icon,
            owner,
            ..Cursor::EMPTY
        };
        Ok((id, handle))
    }

    /// The cursor or icon `handle` names in `handles`, when the handle is live (its record's
    /// count matches); none otherwise (another kind's handle among them).
    pub fn validate(&self, handles: &UserHandles, handle: u32) -> Option<CursorId> {
        let id = handles.cursor(handle)?;
        self.slots.get(id).map(|_| id)
    }

    /// The same, for an old handle about to be answered: a cursor destroyed meanwhile answers
    /// none.
    pub fn revalidate(&self, handles: &UserHandles, handle: u32) -> Option<CursorId> {
        self.validate(handles, handle)
    }

    /// The handle of `id` (0 for none): the inverse of [`CursorTable::validate`].
    pub fn handle_of(&self, id: Option<CursorId>) -> u32 {
        id.map_or(0, |id| self.at(id).handle)
    }

    /// Lock `id` (its reference count up), for a class holding it.
    pub fn lock(&mut self, id: CursorId) {
        if let Some(locks) = self.locks_mut(id) {
            *locks += 1;
        }
    }

    /// Set `slot` to `id`: the old value is unlocked, the new one locked; the slot's previous
    /// value.
    pub fn lock_slot(
        &mut self,
        slot: &mut Option<CursorId>,
        id: Option<CursorId>,
    ) -> Option<CursorId> {
        let old = *slot;
        *slot = id;
        if let Some(old) = old {
            if let Some(locks) = self.locks_mut(old) {
                *locks = locks.saturating_sub(1);
            }
        }
        if let Some(id) = id {
            self.lock(id);
        }
        old
    }

    /// Unlock `slot` (its reference count down), clearing it.
    pub fn unlock_slot(&mut self, slot: &mut Option<CursorId>) {
        if let Some(id) = *slot {
            if let Some(locks) = self.locks_mut(id) {
                *locks = locks.saturating_sub(1);
            }
        }
        *slot = None;
    }

    /// Destroy `id`: its record goes, its handle with it.
    pub fn destroy(&mut self, handles: &mut UserHandles, id: CursorId) {
        let Some(record) = self.slots.get_mut(id) else {
            return;
        };
        let handle = record.handle;
        let image = record.image.take();
        *record = Cursor::EMPTY;
        handles.close(handle);
        self.slots.free(id);
        if let Some(image) = image {
            self.free_image(image);
        }
    }

    /// Free the image slot `image`, its block given back first.
    fn free_image(&mut self, image: ImageId) {
        if let Some(record) = self.images.get_mut(image) {
            record.pixels = None;
        }
        self.images.free(image);
    }

    /// The image `id`'s cursor was given, when it was.
    pub fn image(&self, id: CursorId) -> Option<&Shape> {
        let image = self.at(id).image?;
        self.images.get(image).map(|image| &image.shape)
    }

    /// The bytes of the image `id`'s record was given, when it was.
    fn pixels(&self, id: CursorId) -> Option<&[u8]> {
        let image = self.at(id).image?;
        self.images.get(image)?.pixels.as_ref().map(|b| b.as_ref())
    }

    /// The bytes of the image `id` hands out ([`CursorTable::write_image_bytes`]): its own, or a
    /// stock cursor's, made of the pointer's image of its id; 0 for a record without (a stock
    /// icon, an empty record).
    pub fn image_len(&self, id: CursorId) -> usize {
        match self.pixels(id) {
            Some(bytes) => bytes.len(),
            None => self.stock_shape(id).map_or(0, |_| {
                let side = super::pointer::SIZE as i32;
                ImageHeader::new(side, side, false).byte_len()
            }),
        }
    }

    /// The image `id` hands out written into `out`, [`CursorTable::image_len`] bytes; nothing for
    /// `out` of another length.
    pub fn write_image_bytes(&self, id: CursorId, out: &mut [u8]) {
        if let Some(bytes) = self.pixels(id) {
            if out.len() == bytes.len() {
                out.copy_from_slice(bytes);
            }
            return;
        }
        if let Some(shape) = self.stock_shape(id) {
            let side = super::pointer::SIZE as i32;
            let _ = write_image(side, side, false, out, |x, y| {
                let bit = 1u32 << (31 - x);
                let xor = shape.xor[y as usize] & bit != 0;
                (
                    shape.and[y as usize] & bit != 0,
                    if xor { 0xFF_FFFF } else { 0 },
                )
            });
        }
    }

    /// The pointer's image of a stock cursor record without one of its own.
    fn stock_shape(&self, id: CursorId) -> Option<&'static Shape> {
        let data = self.at(id).data;
        let stock = data.module == 0 && data.shared != 0 && data.is_icon == 0;
        stock
            .then(|| super::pointer::shapes::stock(data.resource))
            .flatten()
    }

    /// The live record `id`'s image set to the bytes `pixels` (rtl::icon::image's layout, checked
    /// by the caller), the pointer's image of it with them, its hotspot `hotspot`: in the slot it
    /// has, or a new one; none when no page is left for one.
    fn set_image(&mut self, id: CursorId, pixels: Block, hotspot: (i32, i32)) -> Option<()> {
        let bits = ImageBytes::parse(pixels.as_ref())?.pointer_bits();
        let shape = Shape {
            hotspot,
            and: bits.and,
            xor: bits.xor,
        };
        let held = self.at(id).image;
        if let Some(image) = held.and_then(|image| self.images.get_mut(image)) {
            image.shape = shape;
            image.pixels = Some(pixels);
            return Some(());
        }
        let (image, record) = self.images.allocate_or_grow(0, super::pages()).ok()?;
        record.shape = shape;
        record.pixels = Some(pixels);
        self.at_mut(id).image = Some(image);
        Some(())
    }

    /// The image of `id` stretched to `width` by `height` in a new block of the pool; none for a
    /// record without bytes of its own, or no room.
    fn stretched(&self, id: CursorId, width: i32, height: i32) -> Option<Block> {
        let image = ImageBytes::parse(self.pixels(id)?)?;
        let color = image.header.is_color();
        let mut block = allocate(ImageHeader::new(width, height, color).byte_len())?;
        image.stretch_into(width, height, color, block.as_mut())?;
        Some(block)
    }

    /// A copy of `id` as a class's small icon, SM_CXSMICON by SM_CYSMICON: a synthesized record,
    /// hidden from apps, of the source's kind and resource (a stock icon's copy draws the stock
    /// art at that size), not shared, its image the source's stretched; none when the pool is
    /// full (the lock then simply does not land).
    pub fn copy_image(
        &mut self,
        handles: &mut UserHandles,
        id: CursorId,
        as_icon: bool,
    ) -> Option<CursorId> {
        let (copy, _) = self.make(handles, as_icon, true)?;
        let source = self.data(id);
        self.at_mut(copy).data = CursorData {
            width: SMALL_ICON,
            height: SMALL_ICON,
            hotspot_x: SMALL_ICON / 2,
            hotspot_y: SMALL_ICON / 2,
            shared: 0,
            ..source
        };
        if let Some(pixels) = self.stretched(id, SMALL_ICON, SMALL_ICON) {
            let half = SMALL_ICON / 2;
            let _ = self.set_image(copy, pixels, (half, half));
        }
        Some(copy)
    }

    pub fn secret(&self, id: CursorId) -> bool {
        self.at(id).secret
    }

    pub fn is_icon(&self, id: CursorId) -> bool {
        self.at(id).is_icon
    }

    /// How many locks `id` holds (the tests read this).
    #[cfg(test)]
    pub fn locks(&self, id: CursorId) -> u32 {
        self.at(id).locks
    }

    // --- LoadIcon's records

    /// The stock cursors and icons, the system's records, made once at the boot (after the boot's
    /// windows, whose handles come first): one record of each IDC_ and IDI_ id, as large as
    /// LoadCursor and LoadIcon ask for (SM_CXCURSOR and SM_CXICON, 32 by 32), shared. A desktop
    /// booted after the first finds them made. False when the tables were too full.
    pub fn make_stock(&mut self, handles: &mut UserHandles) -> bool {
        let arrow = u32::from(STOCK_CURSORS[0]);
        let cursor = u32::from(RT_CURSOR);
        if self
            .find_existing(0, 0, arrow, ICON_SIZE, ICON_SIZE, cursor)
            .is_some()
        {
            return true;
        }
        let stock = STOCK_CURSORS
            .iter()
            .map(|&id| (false, id))
            .chain(STOCK_ICONS.iter().map(|&id| (true, id)));
        for (is_icon, resource) in stock {
            let Some((id, _)) = self.make(handles, is_icon, false) else {
                return false;
            };
            self.at_mut(id).data = CursorData {
                is_icon: u32::from(is_icon),
                width: ICON_SIZE,
                height: ICON_SIZE,
                hotspot_x: if is_icon {
                    ICON_SIZE / 2
                } else {
                    STOCK_HOTSPOT
                },
                hotspot_y: if is_icon {
                    ICON_SIZE / 2
                } else {
                    STOCK_HOTSPOT
                },
                bits_per_pixel: 0,
                module: 0,
                resource: u32::from(resource),
                shared: 1,
            };
        }
        true
    }

    /// An empty record of the process `owner`, which NtUserSetCursorIconData fills in: its handle;
    /// ERROR_NO_MORE_USER_HANDLES's status ([`super::process::NO_MORE_USER_HANDLES`]) when the
    /// process holds its quota's worth of USER objects or the handle table is at its ceiling,
    /// STATUS_NO_MEMORY when no page is left.
    pub fn create_empty(
        &mut self,
        handles: &mut UserHandles,
        owner: Owner,
    ) -> Result<u32, NtStatus> {
        let (_, handle) = self
            .make_for(handles, Some(owner), false, false)
            .map_err(Refusal::status)?;
        Ok(handle)
    }

    /// Fill in the record `handle` names with `data`, and its image with `pixels`
    /// (rtl::icon::image's bytes, its hotspot the data's): the process's own record, made empty for
    /// it; [`INVALID_CURSOR_HANDLE`] for a handle naming none, STATUS_INVALID_PARAMETER for bytes
    /// that hold no image, STATUS_NO_MEMORY when no page is left for the image.
    pub fn set_data(
        &mut self,
        handles: &UserHandles,
        owner: Owner,
        handle: u32,
        data: &CursorData,
        pixels: Option<Block>,
    ) -> Result<(), NtStatus> {
        let id = self
            .validate(handles, handle)
            .ok_or(INVALID_CURSOR_HANDLE)?;
        if self.at(id).owner != Some(owner) {
            return Err(INVALID_CURSOR_HANDLE);
        }
        if let Some(pixels) = &pixels {
            ImageBytes::parse(pixels.as_ref()).ok_or(STATUS_INVALID_PARAMETER)?;
        }
        let record = self.at_mut(id);
        record.is_icon = data.is_icon != 0;
        record.data = *data;
        if let Some(pixels) = pixels {
            let hotspot = (data.hotspot_x, data.hotspot_y);
            self.set_image(id, pixels, hotspot)
                .ok_or(STATUS_NO_MEMORY)?;
        }
        Ok(())
    }

    /// SetSystemCursor: the stock cursor of the OCR_ id `stock` (an IDC_ id's number) given the
    /// image of the cursor `handle` names, which the process `owner` made, that cursor destroyed;
    /// [`INVALID_CURSOR_HANDLE`] for a handle naming no cursor of the process's own,
    /// STATUS_INVALID_PARAMETER for an id naming no stock cursor, STATUS_NO_MEMORY for no room.
    pub fn set_system_cursor(
        &mut self,
        handles: &mut UserHandles,
        owner: Owner,
        handle: u32,
        stock: u32,
    ) -> Result<(), NtStatus> {
        let id = self
            .validate(handles, handle)
            .filter(|&id| self.at(id).owner == Some(owner))
            .ok_or(INVALID_CURSOR_HANDLE)?;
        let side = ICON_SIZE;
        let target = self
            .find_existing(owner, 0, stock, side, side, u32::from(RT_CURSOR))
            .and_then(|found| self.validate(handles, found))
            .ok_or(STATUS_INVALID_PARAMETER)?;
        let mut block = allocate(self.image_len(id)).ok_or(STATUS_NO_MEMORY)?;
        self.write_image_bytes(id, block.as_mut());
        let data = self.data(id);
        if ImageBytes::parse(block.as_ref()).is_some() {
            self.set_image(target, block, (data.hotspot_x, data.hotspot_y))
                .ok_or(STATUS_NO_MEMORY)?;
        }
        self.destroy(handles, id);
        Ok(())
    }

    /// The shared icon or cursor (`kind` RT_ICON or RT_CURSOR) the process `owner` loaded from the
    /// module's resource at the size `width` by `height`, or with the module 0 the stock one
    /// whose IDC_ or IDI_ id `resource` is: its handle.
    pub fn find_existing(
        &self,
        owner: Owner,
        module: u32,
        resource: u32,
        width: i32,
        height: i32,
        kind: u32,
    ) -> Option<u32> {
        let is_icon = match u16::try_from(kind) {
            Ok(RT_ICON) => 1,
            Ok(RT_CURSOR) => 0,
            _ => return None,
        };
        let holder = if module == 0 { None } else { Some(owner) };
        self.slots
            .iter()
            .map(|(_, record)| record)
            .find(|record| {
                record.owner == holder
                    && !record.secret
                    && record.data.shared != 0
                    && record.data.is_icon == is_icon
                    && record.data.module == module
                    && record.data.resource == resource
                    && record.data.width == width
                    && record.data.height == height
            })
            .map(|record| record.handle)
    }

    /// What the record `id` holds (CopyIcon's source).
    pub fn data(&self, id: CursorId) -> CursorData {
        self.at(id).data
    }

    /// DestroyIcon and DestroyCursor of `id` by the process `owner`: the record destroyed, unless
    /// it is shared (LoadIcon's, LoadCursor's, a stock one), which stays while its module does, or
    /// a class holds it, which leaves it to the process's end; TRUE in every case.
    pub fn destroy_by(&mut self, handles: &mut UserHandles, owner: Owner, id: CursorId) {
        let record = self.at(id);
        if record.data.shared != 0 || record.locks > 0 || record.owner != Some(owner) {
            return;
        }
        self.destroy(handles, id);
    }

    /// Destroy every record of the process `owner`, at its end (its classes, which held some, gone
    /// first).
    pub fn destroy_owner(&mut self, handles: &mut UserHandles, owner: Owner) {
        for index in 0..self.slots.high_water() {
            let Some(id) = self.slots.id_at(index) else {
                continue;
            };
            if self.at(id).owner == Some(owner) {
                self.destroy(handles, id);
            }
        }
    }

    /// How many records processes hold.
    pub fn process_records(&self) -> usize {
        self.slots
            .iter()
            .filter(|(_, record)| record.owner.is_some())
            .count()
    }
}

mod services;

pub use services::{
    destroy_cursor,
    find_existing_cursor_icon,
    get_icon_info,
    set_cursor_icon_data,
    set_system_cursor,
};

/// A 32 by 32 monochrome image of the pointer's bits `bits` (the tests').
#[cfg(test)]
pub fn image_of(bits: &rtl::icon::CursorBits) -> Block {
    let side = super::pointer::SIZE as i32;
    let mut block = allocate(ImageHeader::new(side, side, false).byte_len()).unwrap();
    write_image(side, side, false, block.as_mut(), |x, y| {
        let bit = 1u32 << (31 - x);
        let xor = bits.xor[y as usize] & bit != 0;
        (
            bits.and[y as usize] & bit != 0,
            if xor { 0xFF_FFFF } else { 0 },
        )
    })
    .unwrap();
    block
}

#[cfg(test)]
mod tests;
