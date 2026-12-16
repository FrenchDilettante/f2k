//! smss.exe, the session manager: the first user-mode process, which the kernel starts at the end
//! of its initialisation (with the kernel option `smss`: `kernel/src/process/smss.rs`), as Windows
//! 2000's phase 1 starts `\SystemRoot\System32\smss.exe`. A native program (ntdll alone, on the
//! native runtime).
//!
//! It reports its command line on the debugger's channel, then does its configuration's work
//! (smss.md §2.2, the library's modules), in Windows 2000's order:
//! 1. the Session Manager key read in one pass: `BootExecute`, `ObjectDirectories`,
//!    `PendingFileRenameOperations`, `ExcludeFromKnownDlls`, `KnownDLLs` (its DLLs and its
//!    `DllDirectory`, expanded), `Memory Management\PagingFiles`, `SubSystems` (its `Required` and
//!    `Optional` lists and each listed name's entry) and `Initial Command` into buffers of their
//!    own, and the processors' variables written into `Environment`;
//! 2. `ObjectDirectories`' directories made, then `DOS Devices`' links in `\??` (permanent: smss
//!    runs as LocalSystem, whose token holds SeCreatePermanentPrivilege enabled by default);
//! 3. `BootExecute`'s programs run;
//! 4. `PendingFileRenameOperations` performed, and the value deleted;
//! 5. the known DLLs: `\KnownDlls`, its `KnownDllPath` link, and an image section per known DLL and
//!    per module they import;
//! 6. the paging files of `Memory Management\PagingFiles` created (NtCreatePagingFile: smss runs as
//!    LocalSystem, whose token holds SeCreatePagefilePrivilege enabled by default);
//! 7. NtInitializeRegistry(REG_INIT_BOOT_SM), once;
//! 8. the system environment set from `Environment`;
//! 9. the `Required` subsystems started, each registered as a subsystem before its resume
//!    (`subsys`), then the Initial Command (from step 1) sent through the started session — a
//!    request on the session's LPC port, not a direct child of smss — and the wait for ever on the
//!    subsystems started: the session manager's start ends waiting on the subsystems it started,
//!    and a subsystem's end stops the machine (the kernel's reap, 0xC000021A).
//!
//! A step that fails ends it with the step's status, which the kernel stops the machine for
//! (SESSION5_INITIALIZATION_FAILED; Windows 2000's smss raises 0xC000021A, SM7's).

#![no_std]
#![no_main]

use native::registry::initialize_registry;
use native::{debug, Startup, Status, Wide};
use smss::config::{
    self,
    BOOT_EXECUTE,
    DOS_DEVICES,
    ENVIRONMENT,
    EXCLUDE_FROM_KNOWN_DLLS,
    INITIAL_COMMAND,
    KNOWN_DLLS,
    MEMORY_MANAGEMENT,
    OBJECT_DIRECTORIES,
    OPTIONAL,
    PAGING_FILES,
    PENDING_FILE_RENAME_OPERATIONS,
    REG_EXPAND_SZ,
    REG_MULTI_SZ,
    REG_SZ,
    REQUIRED,
    SUB_SYSTEMS,
};
use smss::knowndll::{self, KnownList};
use smss::{dosdev, environ, execute, paging, rename, subsys};

native::entry!(main);

/// The longest delay one NtDelayExecution asks for, in milliseconds; the wait repeats it.
const FOREVER: u32 = u32::MAX;

/// smss's boot condition for NtInitializeRegistry.
const REG_INIT_BOOT_SM: u16 = 0;

/// The room of each list the configuration's reading keeps, in units.
const LIST: usize = 2048;

fn main(startup: &mut Startup) -> Status {
    debug!("smss: command line: {}\n", Wide(startup.command_line()));
    if let Err(status) = configure(startup) {
        debug!("smss: initialization failed ({:#010x})\n", status);
        return status;
    }
    loop {
        native::delay(FOREVER);
    }
}

/// A REG_MULTI_SZ value of `key` read into `out`: its units, none when absent or of another type
/// (said so).
fn list<'o>(
    key: &native::registry::Key,
    name: &str,
    out: &'o mut [u16],
) -> Result<Option<&'o [u16]>, Status> {
    match config::read(key, name, out)? {
        Some((REG_MULTI_SZ, units)) => Ok(Some(units)),
        Some((kind, _)) => {
            debug!(
                "smss: {}: type {}, not a REG_MULTI_SZ: passed over\n",
                name, kind
            );
            Ok(None)
        }
        None => Ok(None),
    }
}

/// `Memory Management\PagingFiles` read into `out`: none when the key or the value is absent.
fn paging_files<'o>(
    key: &native::registry::Key,
    out: &'o mut [u16],
) -> Result<Option<&'o [u16]>, Status> {
    match config::subkey(key, MEMORY_MANAGEMENT) {
        Ok(memory) => list(&memory, PAGING_FILES, out),
        Err(config::STATUS_OBJECT_NAME_NOT_FOUND) => Ok(None),
        Err(status) => Err(status),
    }
}

/// A string value (a REG_SZ or REG_EXPAND_SZ) of `key` named `name` (units) read into `out`: its
/// type and units, none when absent or of another type (said so).
fn string<'o>(
    key: &native::registry::Key,
    name: &[u16],
    out: &'o mut [u16],
) -> Result<Option<(u32, &'o [u16])>, Status> {
    match config::read_named(key, name, out)? {
        Some((kind @ (REG_SZ | REG_EXPAND_SZ), units)) => Ok(Some((kind, units))),
        Some((kind, _)) => {
            debug!(
                "smss: {}: type {}, not a string: passed over\n",
                native::Wide(name),
                kind
            );
            Ok(None)
        }
        None => Ok(None),
    }
}

/// What the `SubSystems` read gives: the `Required` and `Optional` lists and the entries.
type SubSystems<'o> = (&'o [u16], &'o [u16], &'o [subsys::Entry]);

/// `SubSystems` read into buffers of their own: the `Required` and `Optional` lists, and each
/// name they list as an entry (its image and parameters). None when the key is absent.
fn subsystems<'o>(
    key: &native::registry::Key,
    required: &'o mut [u16],
    optional: &'o mut [u16],
    entries: &'o mut [subsys::Entry],
) -> Result<Option<SubSystems<'o>>, Status> {
    match config::subkey(key, SUB_SYSTEMS) {
        Ok(subsystems) => {
            let required_list = list(&subsystems, REQUIRED, required)?.unwrap_or(&[]);
            let optional_list = list(&subsystems, OPTIONAL, optional)?.unwrap_or(&[]);
            let mut count = 0;
            for name in config::strings(required_list).chain(config::strings(optional_list)) {
                let Some(slot) = entries.get_mut(count) else {
                    break;
                };
                let mut data = [0u16; subsys::ENTRY];
                if let Some((kind, units)) = string(&subsystems, name, &mut data)? {
                    match subsys::Entry::new(name, kind, units) {
                        Ok(entry) => {
                            *slot = entry;
                            count += 1;
                        }
                        Err(_) => debug!(
                            "smss: subsystem {}: name or data too long, passed over\n",
                            native::Wide(name)
                        ),
                    }
                }
            }
            Ok(Some((required_list, optional_list, &entries[..count])))
        }
        Err(config::STATUS_OBJECT_NAME_NOT_FOUND) => Ok(None),
        Err(status) => Err(status),
    }
}

/// The configuration's work, steps 1 to 8 (see the module notes).
fn configure(startup: &mut Startup) -> Result<(), Status> {
    let key = config::open()?;
    let environment = config::subkey(&key, ENVIRONMENT)?;
    let (mut boot_execute, mut directories, mut renames) = ([0; LIST], [0; LIST], [0; LIST]);
    let mut paging_files_list = [0; LIST];
    let boot_execute = list(&key, BOOT_EXECUTE, &mut boot_execute)?.unwrap_or(&[]);
    let directories = list(&key, OBJECT_DIRECTORIES, &mut directories)?.unwrap_or(&[]);
    let renames = list(&key, PENDING_FILE_RENAME_OPERATIONS, &mut renames)?;
    let paging_files = paging_files(&key, &mut paging_files_list)?;
    let mut excluded = [0; LIST];
    let excluded = list(&key, EXCLUDE_FROM_KNOWN_DLLS, &mut excluded)?.unwrap_or(&[]);
    let mut known = KnownList::new();
    let known_path = match config::subkey(&key, KNOWN_DLLS) {
        Ok(dlls) => knowndll::read_known_dlls(&dlls, excluded, startup, &mut known)?,
        Err(config::STATUS_OBJECT_NAME_NOT_FOUND) => None,
        Err(status) => return Err(status),
    };
    // The Initial Command and the SubSystems key, in the same one pass; what they hold is acted on
    // after step 8 (the Initial Command after the subsystems, through the started session).
    let mut initial = [0; LIST];
    let initial_command_name = config::wide::<96>(INITIAL_COMMAND);
    let initial_command = string(&key, initial_command_name.units(), &mut initial)?;
    let mut required = [0; LIST];
    let mut optional = [0; LIST];
    let mut entries = [subsys::Entry::EMPTY; subsys::MAX_ENTRIES];
    let (required, _optional, entries) =
        subsystems(&key, &mut required, &mut optional, &mut entries)?.unwrap_or((&[], &[], &[]));
    environ::write_processor_variables(&environment)?;
    dosdev::create_object_directories(directories)?;
    dosdev::define_dos_devices(&config::subkey(&key, DOS_DEVICES)?)?;
    execute::boot_execute(boot_execute, startup);
    rename::pending_file_renames(&key, renames);
    knowndll::initialize_known_dlls(
        known_path.as_ref().map(|path| path.units()),
        &mut known,
        excluded,
    )?;
    paging::create_paging_files(paging_files);
    let initialized = initialize_registry(REG_INIT_BOOT_SM);
    debug!(
        "smss: NtInitializeRegistry: {:#010x}\n",
        initialized.err().unwrap_or(0)
    );
    initialized?;
    environ::set_system_environment(&environment, startup)?;
    // The subsystems of the Required list, started, registered and waited on (step 9, see the
    // module notes); the Initial Command goes to the started session before the wait — the wait
    // never returns: a subsystem's end stops the machine.
    subsys::start_required(required, entries, initial_command, startup);
    Ok(())
}
