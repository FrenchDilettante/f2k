//! mapshare.exe: the views of one file share its pages, as Windows 2000's views of a file share its
//! one data control area — through one mapping, through two mappings, and from another process —
//! while a copy view's writes stay its own; WriteFile's bytes show in the views at once; and each
//! write view's unmap (or its process's end) writes back the pages it wrote.
//!
//! It makes a 16-page file, maps it, and prints one line per check on the standard output. The
//! child it starts (`mapshare child`) opens the mapping by name, checks the parent's writes,
//! writes a page of its own and ends without unmapping: its exit code says what it saw (0: all of
//! it). The kernel's own lines say how many pages each write view's unmap wrote.

#![no_std]
#![no_main]

exe::entry!(main);

/// The page size, and how many pages the file holds.
const PAGE: usize = 0x1000;
const PAGES: usize = 16;

/// The file, and the mapping's name.
const PATH: &[u8] = b"\\MAPSHARE.TMP\0";
const NAME: &[u8] = b"F2KMapShare\0";

// CreateFileA's access, sharing, disposition and attributes; the protections and view accesses;
// SetFilePointer's origin.
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const FILE_SHARE_READ: u32 = 1;
const FILE_SHARE_WRITE: u32 = 2;
const CREATE_ALWAYS: u32 = 2;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
const INVALID_HANDLE_VALUE: usize = usize::MAX;
const PAGE_READONLY: u32 = 2;
const PAGE_READWRITE: u32 = 4;
const FILE_MAP_COPY: u32 = 1;
const FILE_MAP_WRITE: u32 = 2;
const FILE_MAP_READ: u32 = 4;
const FILE_BEGIN: u32 = 0;
const INFINITE: u32 = u32::MAX;

/// The calls mapshare makes, as kernel32 exports them: the shared ones, and its own.
mod ffi {
    pub use common::ffi::{CloseHandle, WaitForSingleObject};

    /// STARTUPINFOA (68 bytes), zeroed but for its size.
    #[repr(C)]
    pub struct StartupInfo {
        pub size: u32,
        pub rest: [u32; 16],
    }

    /// PROCESS_INFORMATION.
    #[repr(C)]
    #[derive(Default)]
    pub struct ProcessInformation {
        pub process: usize,
        pub thread: usize,
        pub process_id: u32,
        pub thread_id: u32,
    }

    // GetCommandLineA takes nothing; SetFilePointer and GetExitCodeProcess a handle, numbers and
    // their own out places (see common::ffi); the others strings, buffers or views.
    #[link(
        name = "kernel32",
        kind = "raw-dylib",
        import_name_type = "undecorated"
    )]
    unsafe extern "system" {
        pub safe fn GetCommandLineA() -> *const u8;
        pub fn GetModuleFileNameA(module: usize, name: *mut u8, size: u32) -> u32;
        pub fn CreateFileA(
            name: *const u8,
            access: u32,
            share: u32,
            security: usize,
            disposition: u32,
            attributes: u32,
            template: usize,
        ) -> usize;
        pub fn WriteFile(
            file: usize,
            buffer: *const u8,
            length: u32,
            written: *mut u32,
            overlapped: usize,
        ) -> i32;
        pub fn ReadFile(
            file: usize,
            buffer: *mut u8,
            length: u32,
            read: *mut u32,
            overlapped: usize,
        ) -> i32;
        pub safe fn SetFilePointer(
            file: usize,
            distance: i32,
            high: Option<&mut i32>,
            method: u32,
        ) -> u32;
        pub fn CreateFileMappingA(
            file: usize,
            security: usize,
            protect: u32,
            size_high: u32,
            size_low: u32,
            name: *const u8,
        ) -> usize;
        pub fn OpenFileMappingA(access: u32, inherit: i32, name: *const u8) -> usize;
        pub fn MapViewOfFile(
            mapping: usize,
            access: u32,
            high: u32,
            low: u32,
            bytes: usize,
        ) -> *mut u8;
        pub fn UnmapViewOfFile(base: *const u8) -> i32;
        pub fn CreateProcessA(
            application: *const u8,
            command_line: *mut u8,
            process_security: usize,
            thread_security: usize,
            inherit: i32,
            flags: u32,
            environment: usize,
            directory: *const u8,
            startup: *const StartupInfo,
            information: *mut ProcessInformation,
        ) -> i32;
        pub safe fn GetExitCodeProcess(process: usize, code: &mut u32) -> i32;
        pub fn DeleteFileA(name: *const u8) -> i32;
    }
}

/// One line on the standard output.
fn say(line: core::fmt::Arguments<'_>) {
    let _ = exe::stdout().print(format_args!("{line}\r\n"));
}

fn yes(holds: bool) -> &'static str {
    if holds {
        "yes"
    } else {
        "no"
    }
}

/// A view of the whole file, mapped with `access` from `mapping`, unmapped when dropped.
struct View(*mut u8);

impl View {
    /// The whole file mapped from `mapping` with `access`; None when the call fails.
    ///
    /// # Safety
    ///
    /// `mapping` maps a file of at least [`PAGES`] pages, which `get` and `set` reach into.
    unsafe fn map(mapping: usize, access: u32) -> Option<View> {
        // SAFETY: a mapping handle (or none, which the call refuses); the whole file, from its
        // start.
        let base = unsafe { ffi::MapViewOfFile(mapping, access, 0, 0, 0) };
        (!base.is_null()).then_some(View(base))
    }

    /// The byte at `at` (inside the file's 16 pages).
    fn get(&self, at: usize) -> u8 {
        assert!(at < PAGES * PAGE);
        let at = self.0.wrapping_add(at);
        // SAFETY: the view maps the file's 16 pages (`map`'s contract), `at` inside them, until it
        // drops.
        unsafe { at.read_volatile() }
    }

    /// Write `byte` at `at` (inside the file's 16 pages; the view's access must allow it).
    fn set(&self, at: usize, byte: u8) {
        assert!(at < PAGES * PAGE);
        let at = self.0.wrapping_add(at);
        // SAFETY: as `get`; a view that may not write faults, which ends the test as it should.
        unsafe { at.write_volatile(byte) }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        // SAFETY: the view's base, mapped by `map`.
        unsafe { ffi::UnmapViewOfFile(self.0) };
    }
}

/// A handle closed when dropped.
struct Handle(usize);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: a handle of the program's own.
        unsafe { ffi::CloseHandle(self.0) };
    }
}

/// Write `bytes` at `offset` of `file`.
fn write_at(file: usize, offset: usize, bytes: &[u8]) -> bool {
    let mut done = 0;
    ffi::SetFilePointer(file, offset as i32, None, FILE_BEGIN);
    // SAFETY: the file's handle, a buffer of the caller's of the length given and a count of this
    // frame's, for the call.
    let wrote =
        unsafe { ffi::WriteFile(file, bytes.as_ptr(), bytes.len() as u32, &raw mut done, 0) };
    wrote != 0 && done as usize == bytes.len()
}

/// The byte at `offset` of `file`, as ReadFile reads it.
fn read_at(file: usize, offset: usize) -> Option<u8> {
    let mut byte = 0;
    let mut done = 0;
    ffi::SetFilePointer(file, offset as i32, None, FILE_BEGIN);
    // SAFETY: the file's handle, and a byte and a count of this frame's for the call.
    let read = unsafe { ffi::ReadFile(file, &raw mut byte, 1, &raw mut done, 0) } != 0;
    (read && done == 1).then_some(byte)
}

/// Whether the command line asks for the child's part.
fn is_child() -> bool {
    let line = ffi::GetCommandLineA();
    // SAFETY: the process's command line, NUL-terminated, for the process's life.
    let line = unsafe { core::ffi::CStr::from_ptr(line.cast()) };
    line.to_bytes().ends_with(b" child")
}

fn main() -> u32 {
    if is_child() {
        child()
    } else {
        parent()
    }
}

/// The child: the parent's mapping, opened by name, shows the parent's writes; it writes page 2
/// and ends with its view still mapped (its process's end writes the page back).
fn child() -> u32 {
    // SAFETY: the mapping's name, NUL-terminated.
    let mapping = unsafe { ffi::OpenFileMappingA(FILE_MAP_WRITE, 0, NAME.as_ptr()) };
    if mapping == 0 {
        return 1;
    }
    // SAFETY: the parent's mapping of its 16-page file.
    let Some(view) = (unsafe { View::map(mapping, FILE_MAP_WRITE) }) else {
        return 2;
    };
    if view.get(0) != b'X' || view.get(PAGE + 1) != b'Y' {
        return 3;
    }
    view.set(2 * PAGE, b'Z');
    // Ended with the view mapped: the process's end unmaps it.
    core::mem::forget(view);
    0
}

/// Start the child (this program, `child` on its command line) and wait for its end: its exit
/// code.
fn run_child() -> Option<u32> {
    let mut path = [0u8; 260];
    // SAFETY: the buffer is this frame's, its size given.
    let length = unsafe { ffi::GetModuleFileNameA(0, path.as_mut_ptr(), path.len() as u32) };
    let mut line = *b"mapshare child\0";
    let startup = ffi::StartupInfo {
        size: 68,
        rest: [0; 16],
    };
    let mut information = ffi::ProcessInformation::default();
    // SAFETY: the program's path and a writable command line, NUL-terminated; the structures are
    // this frame's.
    let made = length != 0
        && unsafe {
            ffi::CreateProcessA(
                path.as_ptr(),
                line.as_mut_ptr(),
                0,
                0,
                0,
                0,
                0,
                core::ptr::null(),
                &raw const startup,
                &raw mut information,
            )
        } != 0;
    if !made {
        return None;
    }
    let mut code = 0;
    ffi::WaitForSingleObject(information.process, INFINITE);
    ffi::GetExitCodeProcess(information.process, &mut code);
    // SAFETY: the child's handles, the program's own, used no more.
    unsafe { ffi::CloseHandle(information.thread) };
    // SAFETY: as above.
    unsafe { ffi::CloseHandle(information.process) };
    Some(code)
}

fn parent() -> u32 {
    // SAFETY: the file's name, NUL-terminated.
    let file = unsafe {
        ffi::CreateFileA(
            PATH.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            0,
            CREATE_ALWAYS,
            FILE_ATTRIBUTE_NORMAL,
            0,
        )
    };
    if file == INVALID_HANDLE_VALUE {
        say(format_args!("the file made: no"));
        return 1;
    }
    let file = Handle(file);
    // Page `n` holds 'a' + n.
    let written = (0..PAGES).all(|page| write_at(file.0, page * PAGE, &[b'a' + page as u8; PAGE]));
    say(format_args!(
        "the file made, 16 pages written: {}",
        yes(written)
    ));

    // SAFETY: the file's handle and the mapping's name, NUL-terminated.
    let mapping =
        unsafe { ffi::CreateFileMappingA(file.0, 0, PAGE_READWRITE, 0, 0, NAME.as_ptr()) };
    if mapping == 0 {
        say(format_args!("the mapping made: no"));
        return 1;
    }
    let mapping = Handle(mapping);
    // SAFETY: the mapping of the 16-page file.
    let views =
        unsafe { [FILE_MAP_WRITE, FILE_MAP_WRITE].map(|access| View::map(mapping.0, access)) };
    let [Some(one), Some(two)] = views else {
        say(format_args!("two write views mapped: no"));
        return 1;
    };
    let reads = (0..PAGES).all(|page| one.get(page * PAGE) == b'a' + page as u8);
    say(format_args!(
        "the first view reads the file's pages: {}",
        yes(reads)
    ));
    one.set(0, b'X');
    say(format_args!(
        "the second view sees the first's write: {}",
        yes(two.get(0) == b'X')
    ));
    two.set(PAGE + 1, b'Y');
    say(format_args!(
        "the first view sees the second's write: {}",
        yes(one.get(PAGE + 1) == b'Y')
    ));

    // A second mapping object of the same file maps the same pages.
    // SAFETY: the file's handle; no name.
    let other = Handle(unsafe {
        ffi::CreateFileMappingA(file.0, 0, PAGE_READONLY, 0, 0, core::ptr::null())
    });
    // SAFETY: as above.
    let Some(three) = (unsafe { View::map(other.0, FILE_MAP_READ) }) else {
        say(format_args!("a second mapping's view: no"));
        return 1;
    };
    say(format_args!(
        "a second mapping of the file sees both writes: {}",
        yes(three.get(0) == b'X' && three.get(PAGE + 1) == b'Y')
    ));
    // SAFETY: as above.
    let copy = unsafe { View::map(mapping.0, FILE_MAP_COPY) };
    if let Some(copy) = &copy {
        copy.set(0, b'C');
    }
    say(format_args!(
        "a copy view's write stays its own: {}",
        yes(copy.as_ref().is_some_and(|copy| copy.get(0) == b'C')
            && one.get(0) == b'X'
            && three.get(0) == b'X')
    ));
    drop(copy);

    // WriteFile's bytes show in every view at once.
    let wrote = write_at(file.0, 3 * PAGE, &[b'W'; 16]);
    say(format_args!(
        "WriteFile shows in the views at once: {}",
        yes(wrote && one.get(3 * PAGE) == b'W' && three.get(3 * PAGE + 15) == b'W')
    ));

    // Another process: its view sees the writes, and its write shows here.
    match run_child() {
        Some(code) => say(format_args!("the child saw both writes: exit code {code}")),
        None => say(format_args!("the child started: no")),
    }
    say(format_args!(
        "the child's write shows in the views: {}",
        yes(one.get(2 * PAGE) == b'Z' && three.get(2 * PAGE) == b'Z')
    ));
    say(format_args!(
        "the child's end wrote its page to the file: {}",
        yes(read_at(file.0, 2 * PAGE) == Some(b'Z'))
    ));

    // Each write view's unmap writes the page it wrote.
    drop(three);
    drop(other);
    drop(two);
    say(format_args!(
        "the second view's unmap wrote its page: {}",
        yes(read_at(file.0, PAGE + 1) == Some(b'Y'))
    ));
    drop(one);
    say(format_args!(
        "the first view's unmap wrote its page: {}",
        yes(read_at(file.0, 0) == Some(b'X'))
    ));
    drop(mapping);

    // A mapping made again, every view and mapping gone: the file's bytes, from its cached pages.
    // SAFETY: the file's handle; no name.
    let again = Handle(unsafe {
        ffi::CreateFileMappingA(file.0, 0, PAGE_READONLY, 0, 0, core::ptr::null())
    });
    // SAFETY: as above.
    let seen = unsafe { View::map(again.0, FILE_MAP_READ) }.is_some_and(|view| {
        view.get(0) == b'X'
            && view.get(PAGE + 1) == b'Y'
            && view.get(2 * PAGE) == b'Z'
            && view.get(3 * PAGE) == b'W'
            && view.get(15 * PAGE) == b'p'
    });
    say(format_args!(
        "a mapping made again sees the file: {}",
        yes(seen)
    ));
    drop(again);
    drop(file);
    // SAFETY: the file's name, NUL-terminated.
    let deleted = unsafe { ffi::DeleteFileA(PATH.as_ptr()) } != 0;
    say(format_args!("the file deleted: {}", yes(deleted)));
    0
}
