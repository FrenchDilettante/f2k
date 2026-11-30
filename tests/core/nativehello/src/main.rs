//! nativehello.exe: a native program (ntdll alone), started at its own entry point with the PEB
//! as its argument. It prints, on the debugger's channel, whether its argument is its PEB, the
//! PEB's image subsystem and whether kernel32.dll is loaded, then ends with [`EXIT_STATUS`].

#![no_std]
#![no_main]

// What the compiler expects of an MSVC environment without its C runtime.
extern crate compiler_helpers as _;

/// The status the program ends with: a value no failure path gives.
const EXIT_STATUS: u32 = 0x2A;
/// The status a panic ends it with.
const PANIC_STATUS: u32 = 3;
/// NtCurrentProcess.
const CURRENT_PROCESS: isize = -1;
/// NtQueryInformationProcess's ProcessBasicInformation class.
const PROCESS_BASIC_INFORMATION: u32 = 0;
/// The PEB's ImageSubsystem field (NT 5.0, x86).
const PEB_IMAGE_SUBSYSTEM: usize = 0xB4;

/// PROCESS_BASIC_INFORMATION.
#[repr(C)]
#[derive(Default)]
struct BasicInformation {
    exit_status: u32,
    peb_base_address: u32,
    affinity_mask: u32,
    base_priority: i32,
    unique_process_id: u32,
    inherited_from_unique_process_id: u32,
}

/// UNICODE_STRING.
#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *const u16,
}

#[link(name = "ntdll", kind = "raw-dylib", import_name_type = "undecorated")]
unsafe extern "system" {
    /// NtTerminateProcess: the process ends with the status.
    fn NtTerminateProcess(process: isize, status: u32) -> u32;
    /// NtQueryInformationProcess: the class's record into the buffer.
    fn NtQueryInformationProcess(
        process: isize,
        class: u32,
        information: *mut BasicInformation,
        length: u32,
        returned: *mut u32,
    ) -> u32;
    /// LdrGetDllHandle: the module the name names, if the process has it loaded.
    fn LdrGetDllHandle(
        path: *const u16,
        characteristics: *const u32,
        name: *const UnicodeString,
        handle: *mut usize,
    ) -> u32;
}

#[link(name = "ntdll", kind = "raw-dylib", import_name_type = "undecorated")]
unsafe extern "C" {
    /// DbgPrint: the text the format makes, to the debugger.
    fn DbgPrint(format: *const u8, ...) -> u32;
}

/// The program's entry point, as the native image's linker names it: its argument the PEB.
#[unsafe(no_mangle)]
pub extern "C" fn NtProcessStartup(peb: u32) -> ! {
    let named = peb_address();
    print_flag(
        c"nativehello: entry argument is the PEB: %s\n",
        named == Some(peb),
    );
    let subsystem = named.map_or(0, image_subsystem);
    // SAFETY: a format of one %lu, its dword given.
    unsafe {
        DbgPrint(
            c"nativehello: PEB ImageSubsystem: %lu\n".as_ptr().cast(),
            subsystem,
        )
    };
    print_flag(c"nativehello: kernel32 loaded: %s\n", kernel32_loaded());
    terminate(EXIT_STATUS)
}

/// The PEB's address, as NtQueryInformationProcess names it.
fn peb_address() -> Option<u32> {
    let mut information = BasicInformation::default();
    // SAFETY: the record is the class's, of its size, writable.
    let status = unsafe {
        NtQueryInformationProcess(
            CURRENT_PROCESS,
            PROCESS_BASIC_INFORMATION,
            &raw mut information,
            size_of::<BasicInformation>() as u32,
            core::ptr::null_mut(),
        )
    };
    (status == 0).then_some(information.peb_base_address)
}

/// The image subsystem the PEB at `peb` records.
fn image_subsystem(peb: u32) -> u32 {
    let field = (peb as usize + PEB_IMAGE_SUBSYSTEM) as *const u32;
    // SAFETY: the process's own PEB, mapped for its whole life, NtQueryInformationProcess's
    // address.
    unsafe { field.read() }
}

/// Whether kernel32.dll is among the process's modules.
fn kernel32_loaded() -> bool {
    let name: [u16; 12] = {
        let mut units = [0u16; 12];
        for (unit, &byte) in units.iter_mut().zip(b"kernel32.dll") {
            *unit = u16::from(byte);
        }
        units
    };
    let name = UnicodeString {
        length: 24,
        maximum_length: 24,
        buffer: name.as_ptr(),
    };
    let mut handle = 0;
    // SAFETY: the name is a counted string over the array, which outlives the call; the handle's
    // slot is writable.
    let status = unsafe {
        LdrGetDllHandle(
            core::ptr::null(),
            core::ptr::null(),
            &raw const name,
            &raw mut handle,
        )
    };
    status == 0
}

/// One line of `format`, its one %s "yes" or "no".
fn print_flag(format: &core::ffi::CStr, flag: bool) {
    let answer = if flag { c"yes" } else { c"no" };
    // SAFETY: a NUL-terminated format of one %s, its string given, NUL-terminated.
    unsafe { DbgPrint(format.as_ptr().cast(), answer.as_ptr()) };
}

/// End the process with `status` (the call does not return for the current process: the loop
/// only satisfies the type).
fn terminate(status: u32) -> ! {
    loop {
        // SAFETY: the current process's pseudo-handle.
        unsafe { NtTerminateProcess(CURRENT_PROCESS, status) };
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    terminate(PANIC_STATUS)
}
