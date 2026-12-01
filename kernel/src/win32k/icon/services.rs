//! The cursor and icon services (see the parent module's notes). An image's bytes cross from and to
//! the caller outside the window manager's lock, in a block of the pool.

#[cfg(target_arch = "x86")]
mod target {
    use rtl::icon::image::{ImageHeader, HEADER_BYTES};
    use rtl::icon::CursorData;

    use super::super::{allocate, INVALID_CURSOR_HANDLE};
    use crate::nt::call::{Handle, NtCall, NtResult, UserAddr, UserPtr};
    use crate::status::*;
    use crate::win32k::queue::with_manager;
    use crate::win32k::winsta::gui_thread;

    /// NtUserFindExistingCursorIcon(Module, Resource, Size, Kind, Cursor): the shared icon or
    /// cursor (`kind` RT_ICON or RT_CURSOR) the caller's process loaded from the module's resource
    /// (its data's address) at the size (the width in the low word, the height in the high), or
    /// with the module 0 the stock one of the IDC_ or IDI_ id `resource`, into `cursor`; 0 for
    /// none.
    pub fn find_existing_cursor_icon(
        call: &mut NtCall,
        module: u32,
        resource: u32,
        size: u32,
        kind: u32,
        cursor: UserPtr<u32>,
    ) -> NtResult {
        let owner = gui_thread(call)?.owner;
        let (width, height) = (i32::from(size as u16), i32::from((size >> 16) as u16));
        let found = with_manager(call.passive(), |m| {
            m.classes
                .cursors
                .find_existing(owner, module, resource, width, height, kind)
        });
        cursor.write(found.unwrap_or(0))?;
        Ok(STATUS_SUCCESS)
    }

    /// NtUserSetCursorIconData(Cursor, Data, Image, Length): the empty record filled in from the
    /// CursorData at `data`, and its image from the `length` bytes at `image` (rtl::icon::image's
    /// layout; none for 0). STATUS_INVALID_PARAMETER for bytes that are no image.
    pub fn set_cursor_icon_data(
        call: &mut NtCall,
        cursor: Handle,
        data: UserAddr,
        image: UserAddr,
        length: u32,
    ) -> NtResult {
        let owner = gui_thread(call)?.owner;
        let data = data.cast::<CursorData>().read()?;
        let pixels = match image.is_null() {
            true => None,
            false => {
                let header = image.cast::<ImageHeader>().read()?;
                if !header.valid() || header.byte_len() != length as usize {
                    return Err(STATUS_INVALID_PARAMETER);
                }
                let mut block = allocate(header.byte_len()).ok_or(STATUS_NO_MEMORY)?;
                image.read(block.as_mut())?;
                Some(block)
            }
        };
        with_manager(call.passive(), |m| {
            let cursors = &mut m.classes.cursors;
            cursors.set_data(&m.windows.handles, owner, cursor.raw(), &data, pixels)
        })?;
        Ok(STATUS_SUCCESS)
    }

    /// NtUserGetIconInfo(Cursor, Data, Image, Length, Needed): what the record holds, as a
    /// CursorData, into `data`; its image's size into `needed` (0 for none), and its bytes into the
    /// `length` bytes at `image` when they hold them. [`INVALID_CURSOR_HANDLE`] for a handle naming
    /// no cursor or icon.
    pub fn get_icon_info(
        call: &mut NtCall,
        cursor: Handle,
        data: UserAddr,
        image: UserAddr,
        length: u32,
        needed: UserPtr<u32>,
    ) -> NtResult {
        gui_thread(call)?;
        let (held, bytes, copied) = with_manager(call.passive(), |m| {
            let cursors = &m.classes.cursors;
            let id = cursors.validate(&m.windows.handles, cursor.raw())?;
            let bytes = cursors.image_len(id);
            let copied = (bytes >= HEADER_BYTES && bytes <= length as usize && !image.is_null())
                .then(|| allocate(bytes))
                .flatten()
                .map(|mut block| {
                    cursors.write_image_bytes(id, block.as_mut());
                    block
                });
            Some((cursors.data(id), bytes, copied))
        })
        .ok_or(INVALID_CURSOR_HANDLE)?;
        data.cast::<CursorData>().write(held)?;
        if let Some(block) = copied {
            image.write(block.as_ref())?;
        }
        needed.write(bytes as u32)?;
        Ok(STATUS_SUCCESS)
    }

    /// NtUserDestroyCursor(Cursor): DestroyIcon's and DestroyCursor's record destroyed (a shared
    /// one stays, [`super::super::CursorTable::destroy_by`]); [`INVALID_CURSOR_HANDLE`] for a
    /// handle naming no cursor or icon.
    pub fn destroy_cursor(call: &mut NtCall, cursor: Handle) -> NtResult {
        let owner = gui_thread(call)?.owner;
        with_manager(call.passive(), |m| {
            let handles = &mut m.windows.handles;
            let cursors = &mut m.classes.cursors;
            let id = cursors
                .validate(handles, cursor.raw())
                .ok_or(INVALID_CURSOR_HANDLE)?;
            cursors.destroy_by(handles, owner, id);
            Ok::<(), NtStatus>(())
        })?;
        Ok(STATUS_SUCCESS)
    }

    /// NtUserSetSystemCursor(Cursor, Id): the stock cursor of the OCR_ id given the cursor's image,
    /// the cursor destroyed ([`super::super::CursorTable::set_system_cursor`]).
    pub fn set_system_cursor(call: &mut NtCall, cursor: Handle, id: u32) -> NtResult {
        let owner = gui_thread(call)?.owner;
        with_manager(call.passive(), |m| {
            let handles = &mut m.windows.handles;
            m.classes
                .cursors
                .set_system_cursor(handles, owner, cursor.raw(), id)
        })?;
        Ok(STATUS_SUCCESS)
    }
}

// The host builds have no processes and no user memory: the services answer nothing (the host
// tests drive the table itself).
#[cfg(not(target_arch = "x86"))]
mod target {
    use crate::nt::call::{Handle, NtCall, NtResult, UserAddr, UserPtr};
    use crate::status::*;

    pub fn find_existing_cursor_icon(
        _: &mut NtCall,
        _: u32,
        _: u32,
        _: u32,
        _: u32,
        _: UserPtr<u32>,
    ) -> NtResult {
        Err(STATUS_NOT_IMPLEMENTED)
    }

    pub fn set_cursor_icon_data(
        _: &mut NtCall,
        _: Handle,
        _: UserAddr,
        _: UserAddr,
        _: u32,
    ) -> NtResult {
        Err(STATUS_NOT_IMPLEMENTED)
    }

    pub fn get_icon_info(
        _: &mut NtCall,
        _: Handle,
        _: UserAddr,
        _: UserAddr,
        _: u32,
        _: UserPtr<u32>,
    ) -> NtResult {
        Err(STATUS_NOT_IMPLEMENTED)
    }

    pub fn destroy_cursor(_: &mut NtCall, _: Handle) -> NtResult {
        Err(STATUS_NOT_IMPLEMENTED)
    }

    pub fn set_system_cursor(_: &mut NtCall, _: Handle, _: u32) -> NtResult {
        Err(STATUS_NOT_IMPLEMENTED)
    }
}

pub use target::*;
