//! The accelerator services: the NtUser* calls user32's accelerator exports come through, x86's
//! real ones and the host build's stand-ins.

#[cfg(target_arch = "x86")]
mod imp {
    use rtl::accel::Accel;
    use rtl::user::Msg;

    use super::super::{find_command, translate, Failure, Source};
    use crate::nt::call::{Handle, NtCall, NtResult, UserAddr, UserPtr};
    use crate::status::*;
    use crate::win32k::queue::{with_manager, with_session};
    use crate::win32k::winsta::gui_thread;

    /// The entries copied in or out at a time, through a buffer on the stack.
    const CHUNK: usize = 64;

    /// NtUserCreateAcceleratorTable(Entries, Count, Module, Resource, Table): a table of the
    /// `count` ACCEL entries at `entries` into `table`; with a resource (LoadAccelerators's: the
    /// module and the resource data's address), the table the caller's process already loaded from
    /// it, the entries unread. STATUS_INVALID_PARAMETER for no entries; ERROR_NOT_ENOUGH_MEMORY
    /// when the pool has no room for them.
    pub fn create_accelerator_table(
        call: &mut NtCall,
        entries: UserAddr,
        count: u32,
        module: u32,
        resource: u32,
        table: UserPtr<u32>,
    ) -> NtResult {
        let owner = gui_thread(call)?.owner;
        let source = Source { module, resource };
        if let Some(handle) = with_manager(call.passive(), |m| m.accels.load_again(owner, source)) {
            table.write(handle)?;
            return Ok(STATUS_SUCCESS);
        }
        if count == 0 {
            return Err(STATUS_INVALID_PARAMETER);
        }
        let handle = with_manager(call.passive(), |m| {
            m.accels
                .create(&mut m.windows.handles, owner, source, count)
        })
        .map_err(Failure::status)?;
        // The entries, a chunk at a time: read at the passive level, appended under the lock. A
        // fault takes the table back.
        let mut buffer = [Accel::default(); CHUNK];
        let mut done = 0;
        while done < count as usize {
            let n = (count as usize - done).min(CHUNK);
            let mut read = Ok(());
            for (index, slot) in buffer[..n].iter_mut().enumerate() {
                match entries
                    .offset((6 * (done + index)) as u32)
                    .cast::<Accel>()
                    .read()
                {
                    Ok(entry) => *slot = entry,
                    Err(fault) => {
                        read = Err(fault);
                        break;
                    }
                }
            }
            let appended = with_manager(call.passive(), |m| {
                let id = m
                    .accels
                    .table_of(&m.windows.handles, handle)
                    .map_err(Failure::status)?;
                if read.is_err() {
                    m.accels.destroy(&mut m.windows.handles, id);
                    return Err(STATUS_ACCESS_VIOLATION);
                }
                m.accels.append(id, &buffer[..n]).map_err(Failure::status)
            });
            appended?;
            done += n;
        }
        table.write(handle)?;
        Ok(STATUS_SUCCESS)
    }

    /// NtUserCopyAcceleratorTable(Table, Entries, Count, Copied): with no entries' buffer, the
    /// table's entry count; else its first `count` entries (as many as it has, at most) into
    /// `entries`, their number into `copied`.
    pub fn copy_accelerator_table(
        call: &mut NtCall,
        table: Handle,
        entries: UserAddr,
        count: u32,
        copied: UserPtr<u32>,
    ) -> NtResult {
        gui_thread(call)?;
        let total = with_manager(call.passive(), |m| {
            let id = m.accels.table_of(&m.windows.handles, table.raw())?;
            Ok(m.accels.entries(id).len())
        })
        .map_err(Failure::status)?;
        if entries.is_null() {
            copied.write(total as u32)?;
            return Ok(STATUS_SUCCESS);
        }
        let wanted = total.min(count as usize);
        let mut buffer = [Accel::default(); CHUNK];
        let mut done = 0;
        while done < wanted {
            let n = (wanted - done).min(CHUNK);
            with_manager(call.passive(), |m| {
                let id = m.accels.table_of(&m.windows.handles, table.raw())?;
                let source = m.accels.entries(id);
                let n = n.min(source.len().saturating_sub(done));
                buffer[..n].copy_from_slice(&source[done..done + n]);
                Ok(())
            })
            .map_err(Failure::status)?;
            for (index, entry) in buffer[..n].iter().enumerate() {
                entries
                    .offset((6 * (done + index)) as u32)
                    .cast::<Accel>()
                    .write(*entry)?;
            }
            done += n;
        }
        copied.write(wanted as u32)?;
        Ok(STATUS_SUCCESS)
    }

    /// NtUserDestroyAcceleratorTable(Table, Destroyed): the table's load count down, the table
    /// destroyed with its last load; whether it was, into `destroyed`.
    pub fn destroy_accelerator_table(
        call: &mut NtCall,
        table: Handle,
        destroyed: UserPtr<u32>,
    ) -> NtResult {
        gui_thread(call)?;
        let gone = with_manager(call.passive(), |m| {
            let id = m.accels.table_of(&m.windows.handles, table.raw())?;
            Ok(m.accels.destroy(&mut m.windows.handles, id))
        })
        .map_err(Failure::status)?;
        destroyed.write(gone as u32)?;
        Ok(STATUS_SUCCESS)
    }

    /// NtUserTranslateAccelerator(Window, Table, Msg, Translated): the MSG at `msg` translated
    /// for the window through the table ([`translate`]); whether it was an accelerator, into
    /// `translated`. The messages the translation sent are queued for the window's thread.
    pub fn translate_accelerator(
        call: &mut NtCall,
        window: Handle,
        table: Handle,
        msg: UserAddr,
        translated: UserPtr<u32>,
    ) -> NtResult {
        let caller = gui_thread(call)?.thread;
        let msg = msg.cast::<Msg>().read()?;
        let answer = with_session(call.passive(), |s| {
            let found = find_command(
                s.manager(),
                caller,
                window.raw(),
                table.raw(),
                msg.message,
                msg.wparam,
            )?;
            let Some((target, command)) = found else {
                return Ok(false);
            };
            translate(s, target, command);
            Ok(true)
        })
        .map_err(Failure::status)?;
        translated.write(answer as u32)?;
        Ok(STATUS_SUCCESS)
    }
}

// The host builds have no processes and no user memory: the services answer nothing (the host
// tests drive the registry and the translation themselves).
#[cfg(not(target_arch = "x86"))]
mod imp {
    use crate::nt::call::{Handle, NtCall, NtResult, UserAddr, UserPtr};
    use crate::status::STATUS_NOT_IMPLEMENTED;

    pub fn create_accelerator_table(
        _: &mut NtCall,
        _: UserAddr,
        _: u32,
        _: u32,
        _: u32,
        _: UserPtr<u32>,
    ) -> NtResult {
        Err(STATUS_NOT_IMPLEMENTED)
    }

    pub fn copy_accelerator_table(
        _: &mut NtCall,
        _: Handle,
        _: UserAddr,
        _: u32,
        _: UserPtr<u32>,
    ) -> NtResult {
        Err(STATUS_NOT_IMPLEMENTED)
    }

    pub fn destroy_accelerator_table(_: &mut NtCall, _: Handle, _: UserPtr<u32>) -> NtResult {
        Err(STATUS_NOT_IMPLEMENTED)
    }

    pub fn translate_accelerator(
        _: &mut NtCall,
        _: Handle,
        _: Handle,
        _: UserAddr,
        _: UserPtr<u32>,
    ) -> NtResult {
        Err(STATUS_NOT_IMPLEMENTED)
    }
}

pub use imp::{
    copy_accelerator_table,
    create_accelerator_table,
    destroy_accelerator_table,
    translate_accelerator,
};
