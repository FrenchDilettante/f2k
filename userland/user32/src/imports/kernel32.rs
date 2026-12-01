//! kernel32's imports: the last error, the resources, global and local memory, the locale, the
//! file searches and the current directory, and the global atoms.

use core::ptr::NonNull;

use rtl::pod::Pod;

use super::{raw, UserBuffer};

/// SetLastError: the calling thread's last error.
pub fn set_last_error(code: u32) {
    // SAFETY: no pointers; it writes the thread's own TEB.
    unsafe { raw::SetLastError(code) }
}

/// GetLastError: the calling thread's last error.
pub fn last_error() -> u32 {
    // SAFETY: no pointers; it reads the thread's own TEB.
    unsafe { raw::GetLastError() }
}

/// A resource FindResourceExW found: its HRSRC (kernel32's handle, never zero).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hrsrc(usize);

/// FindResourceExW, for a numbered type and name (MAKEINTRESOURCE: no string to read): the
/// resource of type `kind` numbered `name` in `language`, in the module `module` (NULL: the
/// program's); none, with kernel32's last error, when the module has none.
pub fn find_resource(module: usize, kind: u16, name: u16, language: u16) -> Option<Hrsrc> {
    // SAFETY: the type and the name are numbers in a pointer's place (their high word zero),
    // which kernel32 takes as numbers; it dereferences neither.
    let found = unsafe {
        raw::FindResourceExW(
            module,
            kind as usize as *const u16,
            name as usize as *const u16,
            language as u32,
        )
    };
    (found != 0).then_some(Hrsrc(found))
}

/// LoadResource, SizeofResource and LockResource: the data of the resource `resource` of the
/// module `module` (as [`find_resource`] found it there), where it lies in the module's mapped
/// image; none, with kernel32's last error, when it cannot be loaded.
///
/// The `'static` stands for the module's staying loaded: callers hold the slice only for the call
/// that found it, whose caller keeps the module loaded, as the platform's resource calls presume.
pub fn resource_data(module: usize, resource: Hrsrc) -> Option<&'static [u8]> {
    // SAFETY: no pointers; an HRSRC kernel32 answered for this module.
    let data = unsafe { raw::LoadResource(module, resource.0) };
    if data == 0 {
        return None;
    }
    // SAFETY: as above.
    let size = unsafe { raw::SizeofResource(module, resource.0) };
    // SAFETY: LoadResource's handle, which LockResource takes as it is.
    let at = unsafe { raw::LockResource(data) };
    if size == 0 || at == 0 {
        return Some(&[]);
    }
    // SAFETY: kernel32 answers the address and the size of the resource's data in the module's
    // mapped image, which nothing writes and which stays mapped while the module is loaded (see
    // above); bytes need no alignment.
    Some(unsafe { core::slice::from_raw_parts(at as *const u8, size as usize) })
}

/// A resource's name as LoadMenu, LoadAccelerators and LoadIcon take it: a number in a pointer's
/// place (its high word zero), or a NUL-terminated string's address (`"#200"` names number 200:
/// kernel32 reads it so), UTF-16 for the W calls and ANSI for the A calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceName {
    Wide(usize),
    Narrow(usize),
}

impl ResourceName {
    /// The number it names, when it is one.
    pub fn id(self) -> Option<u16> {
        let raw = match self {
            ResourceName::Wide(raw) | ResourceName::Narrow(raw) => raw,
        };
        (raw >> 16 == 0).then_some(raw as u16)
    }
}

/// FindResourceExW, or FindResourceExA for an ANSI name: the resource of type `kind` named `name`,
/// in the module `module` (NULL: the program's), in language 0 (FindResource's search); none, with
/// kernel32's last error, when the module has none.
///
/// # Safety
///
/// A string name is the address of a NUL-terminated string the call may read.
pub unsafe fn find_named_resource(module: usize, kind: u16, name: ResourceName) -> Option<Hrsrc> {
    let found = match name {
        // SAFETY: the type is a number in a pointer's place, which kernel32 takes as a number; the
        // name is a number, or the caller's string (the contract).
        ResourceName::Wide(raw) => unsafe {
            raw::FindResourceExW(module, kind as usize as *const u16, raw as *const u16, 0)
        },
        // SAFETY: as for the wide name.
        ResourceName::Narrow(raw) => unsafe {
            raw::FindResourceExA(module, kind as usize as *const u8, raw as *const u8, 0)
        },
    };
    (found != 0).then_some(Hrsrc(found))
}

/// GlobalAlloc: a global memory block of `bytes` bytes, as the GMEM_ `flags` ask: its handle; none,
/// with kernel32's last error, when there is no room.
pub fn global_alloc(flags: u32, bytes: usize) -> Option<usize> {
    // SAFETY: no pointers.
    let memory = unsafe { raw::GlobalAlloc(flags, bytes) };
    (memory != 0).then_some(memory)
}

/// GlobalSize: the size of the block `memory` names; 0 for a handle naming none.
pub fn global_size(memory: usize) -> usize {
    // SAFETY: kernel32 checks the handle against its table and the heap before it reads anything.
    unsafe { raw::GlobalSize(memory) }
}

/// GlobalFree: the block `memory` names freed (a handle naming none refused by kernel32).
pub fn global_free(memory: usize) {
    // SAFETY: as for `global_size`.
    unsafe { raw::GlobalFree(memory) };
}

/// A global memory block locked while this lives (GlobalLock, then GlobalUnlock when dropped): its
/// data's address and size, handed to a service unread.
pub struct GlobalLocked {
    memory: usize,
    at: NonNull<u8>,
    size: usize,
}

impl GlobalLocked {
    /// The block `memory` names, locked; none for a handle naming no block (or a discarded one).
    pub fn new(memory: usize) -> Option<GlobalLocked> {
        // SAFETY: kernel32 checks the handle before it reads anything; the lock is undone once,
        // when the value is dropped.
        let at = NonNull::new(unsafe { raw::GlobalLock(memory) })?;
        Some(GlobalLocked {
            memory,
            at,
            size: global_size(memory),
        })
    }

    /// The data's address.
    pub fn address(&self) -> usize {
        self.at.as_ptr() as usize
    }

    /// The block's size.
    pub fn size(&self) -> usize {
        self.size
    }

    /// The data as a buffer a service writes.
    pub fn buffer(&mut self) -> UserBuffer<'_> {
        // SAFETY: the block's `size` bytes, kernel32's heap memory, locked for the borrow's life;
        // nothing in this DLL holds a reference into them.
        unsafe { UserBuffer::new(self.at.as_ptr(), self.size as u32) }
    }
}

impl Drop for GlobalLocked {
    fn drop(&mut self) {
        // SAFETY: the handle locked in `new`, unlocked once.
        unsafe { raw::GlobalUnlock(self.memory) };
    }
}

impl GlobalLocked {
    /// The block's bytes as UTF-16 units (an odd last byte left out).
    pub fn units(&self) -> &[u16] {
        // SAFETY: kernel32's blocks are 8-aligned (the heap's granularity); the block holds `size`
        // initialized bytes (GlobalAlloc's are zeroed or written before they are read), locked for
        // the value's life.
        unsafe { core::slice::from_raw_parts(self.at.as_ptr().cast(), self.size / 2) }
    }

    /// The block's bytes as UTF-16 units, to write.
    pub fn units_mut(&mut self) -> &mut [u16] {
        // SAFETY: as for `units`, borrowed mutably once.
        unsafe { core::slice::from_raw_parts_mut(self.at.as_ptr().cast(), self.size / 2) }
    }
}

/// The LMEM_ flags (winbase.h): a fixed block (its handle its address), a movable one, zeroed.
pub const LMEM_FIXED: u32 = 0x0000;
pub const LMEM_MOVEABLE: u32 = 0x0002;
pub const LMEM_ZEROINIT: u32 = 0x0040;

/// LocalAlloc: a local memory block of `bytes` bytes, as the LMEM_ `flags` ask: its handle (a fixed
/// block's address); none, with kernel32's last error, when there is no room.
pub fn local_alloc(flags: u32, bytes: usize) -> Option<usize> {
    // SAFETY: no pointers.
    let memory = unsafe { raw::LocalAlloc(flags, bytes) };
    (memory != 0).then_some(memory)
}

/// LocalReAlloc: the block `memory` names grown or cut to `bytes` bytes, as the LMEM_ `flags`
/// ask (LMEM_MOVEABLE lets a fixed block move; a movable block keeps its handle): its handle;
/// none, with kernel32's last error, when it cannot be.
pub fn local_realloc(memory: usize, bytes: usize, flags: u32) -> Option<usize> {
    // SAFETY: kernel32 checks the handle against its table and the heap before it reads anything.
    let memory = unsafe { raw::LocalReAlloc(memory, bytes, flags) };
    (memory != 0).then_some(memory)
}

/// LocalSize: the size of the block `memory` names; 0 for a handle naming none.
pub fn local_size(memory: usize) -> usize {
    // SAFETY: as for `local_realloc`.
    unsafe { raw::LocalSize(memory) }
}

/// LocalFree: the block `memory` names freed (a handle naming none refused by kernel32).
pub fn local_free(memory: usize) {
    // SAFETY: as for `local_realloc`.
    unsafe { raw::LocalFree(memory) };
}

/// GetThreadLocale: the calling thread's locale.
pub fn thread_locale() -> u32 {
    // SAFETY: no pointers.
    unsafe { raw::GetThreadLocale() }
}

/// CompareStringW over `a` and `b` whole in `locale` with `flags`: 1 (less), 2 (equal) or 3
/// (greater); 0, with kernel32's last error, when it refuses them.
pub fn compare_string(locale: u32, flags: u32, a: &[u16], b: &[u16]) -> i32 {
    // An empty slice's address is dangling but never read (its count is 0).
    // SAFETY: kernel32 reads each slice's count of units, which live for the call.
    unsafe {
        raw::CompareStringW(
            locale,
            flags,
            a.as_ptr(),
            a.len() as i32,
            b.as_ptr(),
            b.len() as i32,
        )
    }
}

/// WIN32_FIND_DATAW (592 bytes): FindFirstFileW's and FindNextFileW's entry.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FindData {
    pub attributes: u32,
    /// The creation, last access and last write times, the size (high, low) and two reserved
    /// words: ten DWORDs the callers here do not read.
    pub times_and_size: [u32; 10],
    pub file_name: [u16; 260],
    pub alternate_file_name: [u16; 14],
}

impl Default for FindData {
    fn default() -> Self {
        FindData {
            attributes: 0,
            times_and_size: [0; 10],
            file_name: [0; 260],
            alternate_file_name: [0; 14],
        }
    }
}

// SAFETY: integers only, with no padding (eleven DWORDs, then 274 units: an even count).
unsafe impl Pod for FindData {}

/// A FindFirstFileW search: its entries one at a time, the handle closed when dropped.
pub struct FileSearch {
    handle: usize,
    first: Option<FindData>,
}

/// INVALID_HANDLE_VALUE: FindFirstFileW's failure.
const INVALID_HANDLE_VALUE: usize = usize::MAX;

impl FileSearch {
    /// The search of the NUL-terminated `pattern`; none, with kernel32's last error (2, 3...), when
    /// it finds nothing.
    pub fn new(pattern: &[u16]) -> Option<FileSearch> {
        debug_assert_eq!(pattern.last(), Some(&0));
        let mut data = FindData::default();
        // SAFETY: kernel32 reads the terminated pattern and writes the local structure.
        let handle = unsafe { raw::FindFirstFileW(pattern.as_ptr(), &raw mut data) };
        // Made only for a search there is: a FileSearch closes its handle when dropped.
        (handle != INVALID_HANDLE_VALUE && handle != 0).then(|| FileSearch {
            handle,
            first: Some(data),
        })
    }
}

impl Iterator for FileSearch {
    type Item = FindData;

    /// The next entry; none once FindNextFileW finds no more (which leaves ERROR_NO_MORE_FILES).
    fn next(&mut self) -> Option<FindData> {
        if let Some(first) = self.first.take() {
            return Some(first);
        }
        let mut data = FindData::default();
        // SAFETY: the search's handle; kernel32 writes the local structure.
        (unsafe { raw::FindNextFileW(self.handle, &raw mut data) } != 0).then_some(data)
    }
}

impl Drop for FileSearch {
    fn drop(&mut self) {
        // SAFETY: the search's handle, closed once.
        unsafe { raw::FindClose(self.handle) };
    }
}

/// GetCurrentDirectoryW into `buffer`: its length in units (0 with kernel32's last error, or the
/// size it needs when the buffer is too short).
pub fn current_directory(buffer: &mut [u16]) -> usize {
    // SAFETY: kernel32 writes at most the buffer's units.
    unsafe { raw::GetCurrentDirectoryW(buffer.len() as u32, buffer.as_mut_ptr()) as usize }
}

/// SetCurrentDirectoryW to the NUL-terminated `path`; false, with kernel32's last error, when it
/// cannot be.
pub fn set_current_directory(path: &[u16]) -> bool {
    debug_assert_eq!(path.last(), Some(&0));
    // SAFETY: kernel32 reads the terminated path.
    unsafe { raw::SetCurrentDirectoryW(path.as_ptr()) != 0 }
}

/// GetFileAttributesW of the NUL-terminated `path`; none, with kernel32's last error, for none.
pub fn file_attributes(path: &[u16]) -> Option<u32> {
    debug_assert_eq!(path.last(), Some(&0));
    // SAFETY: kernel32 reads the terminated path.
    let attributes = unsafe { raw::GetFileAttributesW(path.as_ptr()) };
    (attributes != u32::MAX).then_some(attributes)
}

/// GetLogicalDrives: a bit for each drive there is, A: the lowest.
pub fn logical_drives() -> u32 {
    // SAFETY: no pointers.
    unsafe { raw::GetLogicalDrives() }
}

/// A movable local memory block locked while this lives (LocalLock, then LocalUnlock when dropped,
/// which sets the last error NO_ERROR as the last lock goes): its data, as UTF-16 units.
pub struct LocalLocked {
    memory: usize,
    at: NonNull<u16>,
    units: usize,
}

impl LocalLocked {
    /// The block `memory` names, locked; none for a handle naming no block (or a discarded one).
    pub fn new(memory: usize) -> Option<LocalLocked> {
        // SAFETY: kernel32 checks the handle before it reads anything; the lock is undone once,
        // when the value is dropped.
        let at = NonNull::new(unsafe { raw::LocalLock(memory) })?;
        Some(LocalLocked {
            memory,
            at: at.cast(),
            units: local_size(memory) / 2,
        })
    }

    /// The block's units.
    pub fn units(&self) -> &[u16] {
        // SAFETY: kernel32's blocks are 8-aligned (the heap's granularity); the block holds `units`
        // units of initialized memory (LocalAlloc's are zeroed or written before they are read),
        // locked for the value's life.
        unsafe { core::slice::from_raw_parts(self.at.as_ptr(), self.units) }
    }

    /// The block's units, to write.
    pub fn units_mut(&mut self) -> &mut [u16] {
        // SAFETY: as for `units`, borrowed mutably once.
        unsafe { core::slice::from_raw_parts_mut(self.at.as_ptr(), self.units) }
    }

    /// The block's bytes (as many as its units take), to write.
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: as for `units_mut`.
        unsafe { core::slice::from_raw_parts_mut(self.at.as_ptr().cast(), 2 * self.units) }
    }
}

impl Drop for LocalLocked {
    fn drop(&mut self) {
        // SAFETY: the handle locked in `new`, unlocked once.
        unsafe { raw::LocalUnlock(self.memory) };
    }
}

/// A fixed local memory block seen as values of `T`: as many as its size holds. A fixed block
/// needs no lock (its handle is its address), so reading or writing it leaves the last error as it
/// is.
pub struct LocalFixed<T: Pod> {
    at: NonNull<T>,
    len: usize,
}

impl<T: Pod> LocalFixed<T> {
    /// The fixed block at `block`; none for a null one.
    ///
    /// # Safety
    ///
    /// `block` is null, or the handle LocalAlloc or LocalReAlloc answered for a fixed block (made
    /// LMEM_ZEROINIT, or written whole before it is read) that is not freed while the value lives,
    /// and no other value names it meanwhile.
    pub unsafe fn new(block: usize) -> Option<LocalFixed<T>> {
        let at = NonNull::new(block as *mut T)?;
        Some(LocalFixed {
            at,
            len: local_size(block) / core::mem::size_of::<T>(),
        })
    }

    /// The values.
    pub fn as_slice(&self) -> &[T] {
        // SAFETY: the contract of `new`: a live fixed block of at least `len` values' bytes,
        // initialized, at kernel32's 8-byte alignment; any bytes make a Pod value.
        unsafe { core::slice::from_raw_parts(self.at.as_ptr(), self.len) }
    }

    /// The values, to write.
    pub fn as_mut_slice(&mut self) -> &mut [T] {
        // SAFETY: as for `as_slice`, borrowed mutably once.
        unsafe { core::slice::from_raw_parts_mut(self.at.as_ptr(), self.len) }
    }
}

// --- kernel32: the global atoms, a window property's name

/// GlobalAddAtomW (`wide`) or GlobalAddAtomA: the global atom of the string at `name`, a string
/// atom's reference counted; 0, kernel32's last error set, when it is refused.
pub fn global_add_atom(name: usize, wide: bool) -> u16 {
    let add = if wide {
        raw::GlobalAddAtomW
    } else {
        raw::GlobalAddAtomA
    };
    // SAFETY: kernel32 reads the caller's string as its own export does.
    unsafe { add(name) }
}

/// GlobalFindAtomW (`wide`) or GlobalFindAtomA: the global atom the name at `name` has; 0,
/// kernel32's last error set, when there is none.
pub fn global_find_atom(name: usize, wide: bool) -> u16 {
    let find = if wide {
        raw::GlobalFindAtomW
    } else {
        raw::GlobalFindAtomA
    };
    // SAFETY: as for `global_add_atom`.
    unsafe { find(name) }
}

/// GlobalDeleteAtom: a reference to the atom dropped.
pub fn global_delete_atom(atom: u16) {
    // SAFETY: no pointers.
    unsafe { raw::GlobalDeleteAtom(atom) };
}

/// The whole file at the NUL-terminated path `path`, read into a block of the process heap: the
/// block, or CreateFileW's or ReadFile's last error (ERROR_FILE_NOT_FOUND for a file there is
/// none of; ERROR_NOT_ENOUGH_MEMORY for no room).
pub fn read_whole_file(path: &[u16]) -> Result<super::HeapBlock, u32> {
    const GENERIC_READ: u32 = 0x8000_0000;
    const FILE_SHARE_READ: u32 = 1;
    const OPEN_EXISTING: u32 = 3;
    const INVALID: usize = usize::MAX;
    // SAFETY: the path is NUL-terminated (the caller's contract), read for the call.
    let file = unsafe {
        raw::CreateFileW(
            path.as_ptr(),
            GENERIC_READ,
            FILE_SHARE_READ,
            0,
            OPEN_EXISTING,
            0,
            0,
        )
    };
    if file == INVALID || file == 0 {
        return Err(last_error());
    }
    // SAFETY: no high word asked for.
    let size = unsafe { raw::GetFileSize(file, core::ptr::null_mut()) };
    let read = match super::HeapBlock::new(size as usize) {
        None => Err(8),
        Some(mut block) => {
            let bytes = block.bytes_mut();
            let mut got = 0u32;
            // SAFETY: ReadFile writes at most `size` bytes into the block and the count into the
            // local.
            let done = unsafe { raw::ReadFile(file, bytes.as_mut_ptr(), size, &raw mut got, 0) };
            if done != 0 && got == size {
                Ok(block)
            } else {
                Err(last_error())
            }
        }
    };
    // SAFETY: the handle CreateFileW answered.
    unsafe { raw::CloseHandle(file) };
    read
}
