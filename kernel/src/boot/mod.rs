//! Boot entry: the image's entry point, `_start`, and the boot's subsystems `kmain` starts.
//!
//! A Multiboot loader starts the boot loader (`kernel/loader`) that carries this image: QEMU's
//! `-kernel` and GRUB by Multiboot 1, Limine by Multiboot 2 (`protocol: multiboot2`, under BIOS and
//! UEFI). The boot loader maps the image at its base, or where the memory map has room and
//! relocates it, maps the kernel image window over physical `[0, 16 MiB)` with the low 16 MiB
//! identity-mapped beside it, turns paging on, and jumps to `_start` with EAX = the Multiboot magic
//! and EBX = the physical address of the information (under Multiboot 2, the loader's copy of it
//! in the low 16 MiB). It provides no stack, so `_start` sets one up before calling into Rust. The
//! memory subsystem's start reads the hand-off into the boot record ([`handoff`]).

/// The kernel command line and the user command line it carries.
pub mod cmdline;

/// The boot's driver load and the general volume's mount through the loaded driver.
mod devices;

/// The boot record: the boot loader's hand-off, whatever its protocol.
pub mod handoff;

/// The Multiboot 1 hand-off, read into the boot record.
pub mod multiboot1;

/// The Multiboot 2 hand-off, read into the boot record.
pub mod multiboot2;

/// The diagnostic boots the test hooks select, each run at its place in the boot sequence.
pub mod diagnostics;

/// The test hooks: the diagnostic boots a test kernel runs when the kernel command line names one.
#[cfg(any(test, feature = "test-hooks"))]
pub mod testhook;

/// The subsystem table: each subsystem's descriptor, and the started flags.
pub mod subsys;

// --- The boot's subsystems --------------------------------------------------
//
// `kmain` starts the subsystem table's subsystems ([`subsys::SUBSYSTEMS`]) in its order, phase by
// phase, as Windows 2000's initialization runs its Phase 0 (the processor, memory, the executive's
// tables) and its Phase 1 (interrupts, the scheduler, the drivers) before its first process; each
// phase's diagnostic boot runs at its end. [`init`] is each subsystem's start.

/// The Multiboot loader's hand-off, as `kmain` received it: EAX (the magic) and EBX (the
/// information's physical address), for the memory subsystem's start.
#[cfg(target_arch = "x86")]
static HANDOFF: [core::sync::atomic::AtomicU32; 2] = [
    core::sync::atomic::AtomicU32::new(0),
    core::sync::atomic::AtomicU32::new(0),
];

/// Start the boot's subsystems, phase by phase, each phase's diagnostic boot at its end: the boot
/// up to its first process. Every Boot row starts; the System and Auto rows when the selection
/// holds them ([`selection`]: all of them unless the kernel command line says `subsys=`); the
/// selected Demand rows wait for their first use ([`start_on_demand`]). The started set, and the
/// set left for later, are reported on COM1 at the end. `magic` and `multiboot_info` are the
/// Multiboot loader's EAX and EBX.
#[cfg(target_arch = "x86")]
pub fn start_subsystems(magic: u32, multiboot_info: u32) {
    use core::sync::atomic::Ordering;
    HANDOFF[0].store(magic, Ordering::Relaxed);
    HANDOFF[1].store(multiboot_info, Ordering::Relaxed);
    // The selection is read once the command line is captured (the memory row's work): every row
    // up to it is a Boot row, which starts whatever the selection (a host test holds the table to
    // that).
    let mut selected = None;
    let mut select = || {
        let set = selection();
        subsys::STATE.select(set);
        subsys::boot_starts(&subsys::SUBSYSTEMS, set)
    };
    for phase in subsys::Phase::ALL {
        for descriptor in subsys::SUBSYSTEMS.iter().filter(|d| d.phase == phase) {
            if descriptor.start != subsys::StartType::Boot
                && *selected.get_or_insert_with(&mut select) & descriptor.id.bit() == 0
            {
                continue;
            }
            subsys::STATE.start(&subsys::SUBSYSTEMS, descriptor.id, &mut init);
        }
        diagnostics::after(phase);
    }
    DEMAND_LOCK.init();
    report_subsystems(
        subsys::STATE.started_set(),
        subsys::STATE.selected_set() & !subsys::STATE.started_set(),
    );
    diagnostics::stop_test();
}

/// The lock a start on demand holds ([`start_on_demand`]): one start at a time, held across its
/// disk reads (the fonts'), which a short lock may not be.
#[cfg(target_arch = "x86")]
static DEMAND_LOCK: crate::block::lock::DeviceLock = crate::block::lock::DeviceLock::new(());

/// Start the subsystems of `needs` that are not started yet, at their first use (the selected
/// Demand rows: win32k's window station and fonts, at the first win32k service), as Windows 2000's
/// service controller starts a SERVICE_DEMAND_START service when it is first asked for. Once
/// started, a subsystem stays started: the check is one load of the started flags. Two threads
/// making their first use at once start each subsystem once, under [`DEMAND_LOCK`]; the other
/// waits for the start to be done, and returns with the subsystems started. A start is reported on
/// COM1.
///
/// # Errors
///
/// `needs`' subsystems the boot's `subsys=` left out, which never start: nothing is started.
#[cfg(target_arch = "x86")]
pub fn start_on_demand(needs: u32) -> Result<(), u32> {
    let state = &subsys::STATE;
    if state.started_set() & needs == needs {
        return Ok(());
    }
    // Left out stays left out: refused without the lock.
    let left_out = needs & !state.selected_set();
    if left_out != 0 {
        return Err(left_out);
    }
    let started = crate::process::threads::critical_region(|| {
        DEMAND_LOCK
            .with(|()| state.start_on_demand(&subsys::SUBSYSTEMS, needs, &mut init_on_demand))
    })?;
    if started != 0 {
        crate::klog!(
            File,
            "boot",
            "subsystems started on demand: {} ({} of {})",
            subsys::Names(&subsys::SUBSYSTEMS, started),
            state.started_set().count_ones(),
            subsys::Subsystem::COUNT
        );
    }
    Ok(())
}

/// The subsystems the boot starts: with `subsys=a,b` on the kernel command line, the base profile
/// (every Boot row), the rows it names, the rows the armed diagnostic needs
/// ([`diagnostics::needs`]), and everything those depend on; without it, the whole table.
///
/// # Panics
///
/// `subsys=` names something no row or alias is: the boot stops on the spot rather than run a
/// different set than asked for.
#[cfg(target_arch = "x86")]
fn selection() -> u32 {
    let line = cmdline::kernel_command_line();
    let Some(value) = cmdline::kernel_option_value(line, b"subsys") else {
        return subsys::listed(&subsys::SUBSYSTEMS);
    };
    let named = subsys::parse(&subsys::SUBSYSTEMS, value).unwrap_or_else(|word| {
        panic!(
            "subsys=: no subsystem is named {:?}",
            core::str::from_utf8(word).unwrap_or("(not UTF-8)")
        )
    });
    subsys::selection(&subsys::SUBSYSTEMS, named | diagnostics::needs())
}

/// Report the started subsystems on COM1, one line: their names in the boot's order, and how many
/// of the table's they are; then, when there are any, the selected subsystems left for their first
/// use (`, on demand: winsta,fonts`).
#[cfg(target_arch = "x86")]
fn report_subsystems(started: u32, on_demand: u32) {
    let names = subsys::Names(&subsys::SUBSYSTEMS, started);
    let (count, of) = (started.count_ones(), subsys::Subsystem::COUNT);
    if on_demand == 0 {
        crate::klog!(File, "boot", sos, "subsystems: {names} ({count} of {of})");
    } else {
        let later = subsys::Names(&subsys::SUBSYSTEMS, on_demand);
        crate::klog!(
            File,
            "boot",
            sos,
            "subsystems: {names} ({count} of {of}), on demand: {later}"
        );
    }
}

/// Start one Demand row at its first use ([`start_on_demand`]): its own start, as [`init`]'s arm
/// for it, and nothing else. It runs on the calling thread's kernel stack, which [`init`]'s frame
/// would not fit: [`init`] holds every boot row's start, its callees inlined into it (about
/// 32 KiB under the release profile, a kernel stack's whole size), so this path never reaches
/// it, whatever the optimizer inlines. Only a Demand row reaches here: the boot started every
/// other selected row, a selection holds what its rows depend on, and no row the boot starts
/// depends on a Demand row (the table's host tests pin the Demand rows to these two).
#[cfg(target_arch = "x86")]
#[inline(never)]
fn init_on_demand(id: subsys::Subsystem) {
    use subsys::Subsystem as S;
    match id {
        // The interactive window station, WinSta0, and its Default desktop: win32k's objects,
        // which every process connects to at its first win32k service. Made under the object
        // directory's lock, whose raise enables interrupts, so it waits for the interrupt
        // subsystem too.
        S::WinSta => crate::win32k::winsta::init(),
        // The fonts the system loads at its start (win32k's built-in list standing in for the
        // registry's), from the boot volume: silent when it carries none.
        S::Fonts => crate::win32k::fonts::load_boot_fonts(),
        other => panic!("subsystem {other:?}: not a Demand row, yet started on demand"),
    }
}

/// Start one subsystem: the descriptor's init. [`subsys::State::start`] calls it once, its
/// dependencies started. The boot's own, on the boot stack: a start on demand goes through
/// [`init_on_demand`] instead.
#[cfg(target_arch = "x86")]
fn init(id: subsys::Subsystem) {
    use subsys::Subsystem as S;
    // Under `sos`, a line per subsystem as it starts, as Windows' `/SOS` lists each driver it
    // loads: a machine that hangs shows where.
    let name = subsys::descriptor(&subsys::SUBSYSTEMS, id).map_or("?", |row| row.name);
    crate::klog!(Debug, "boot", sos, "starting {name}");
    match id {
        S::Com1 => com1(),
        S::Cpu => cpu(),
        S::Memory => {
            use core::sync::atomic::Ordering;
            memory(
                HANDOFF[0].load(Ordering::Relaxed),
                HANDOFF[1].load(Ordering::Relaxed),
            )
        }
        // The text screen: the boot console's, cleared of whatever the firmware and loader left
        // on it if no line has cleared it yet, until the first program's console takes it.
        S::Console => crate::bootcon::start(),
        // The registry: its arena, and the keys Windows 2000 has from its boot on.
        S::Registry => crate::cm::init(),
        // The scheduler's quantum table, by the registry's priority separation (PspInitPhase0's
        // PsChangeQuantumTable): before the first process.
        S::Quantum => {
            crate::process::foreground::set_priority_separation(crate::cm::priority_separation())
        }
        // The I/O manager for the drivers NtLoadDriver loads: its arena, its load lock, and the
        // System process's stand-in PsInitialSystemProcess names.
        S::Io => {
            crate::dev::io::init();
            crate::dev::ntoskrnl::init();
        }
        S::Interrupts => interrupts(),
        // The scheduler's resting state: the idle thread (nothing is schedulable yet; its loop is
        // the kernel's resting state once no thread remains). Its install raises to the
        // dispatcher's level, which enables interrupts, so it waits for the interrupt subsystem: an
        // interrupt taken before the controllers are remapped would land on an exception's vector.
        S::Scheduler => crate::sched::idle::boot(),
        // win32k's Demand rows: their own start (the boot leaves them for their first use).
        S::WinSta | S::Fonts => init_on_demand(id),
        // The PCI bus: enumerate every reachable function through the config address/data ports,
        // keep the device table and the PIRQ routes for the driver slices that claim these nodes,
        // and report the enumeration on COM1. The scan needs no interrupts, so it comes first.
        S::Pci => crate::hw::pci::init(),
        S::DevTree => device_tree(),
        // The RAM disk: the disk image a boot loader loaded as the `f2k-disk` module, if it loaded
        // one (the test boots' disk), over the frames the boot memory plan withheld for it.
        S::RamDisk => crate::block::ramdisk::init(),
        // The IDE disk: detect the primary master, connect its interrupt, and IDENTIFY it. It needs
        // the interrupt core (its reads complete through IRQ 14); the first user process comes
        // after.
        S::Ide => crate::hw::ide::disk::init(),
        // The i8042's PS/2 keyboard and mouse: reset them, connect IRQ 1 and IRQ 12, and feed the
        // keyboard's bytes to the console's input buffer (or win32k), the mouse's records to the
        // mouse class. Its bring-up waits read the tick, so it comes after the interrupt core too.
        S::Keyboard => crate::hw::i8042::init(),
        // The block devices: the RAM disk, the IDE disk (when it was started), and the USB
        // mass-storage LUNs the device tree found, in that order, and a view per primary
        // partition on each.
        S::Block => crate::block::registry::boot_scan(
            crate::block::ramdisk::block_device()
                .into_iter()
                .chain(
                    subsys::started(S::Ide)
                        .then(crate::hw::ide::disk::block_device)
                        .flatten(),
                )
                // The USB mass-storage LUNs the device tree's enumeration found, after the
                // RAM and IDE disks.
                .chain(crate::hw::usb::msc::block_devices()),
        ),
        // The boot volume: the first registered partition (the RAM disk's, when there is one),
        // mounted as FAT32 by the bootstrap reader, then the driver load and the general
        // volume's mount through the loaded driver (each step on COM1; any returned failure
        // leaves the bootstrap reader serving — an image panic reports and halts). Silent — a
        // boot without a volume is normal, and a refused volume is left unmounted. Under
        // `bootlog` the log file opens on it, before the paging file's line.
        S::BootVolume => {
            crate::fs::fat32::volume::mount_boot_volume();
            devices::devices();
            crate::log::file::open();
        }
        // The paging file — after the devices' diagnostics, whose disk smoke counts the disk's
        // interrupts from the mount on: its machinery, and, on a boot without smss, the boot
        // volume's own file, kept from the last boot (made when there is none), with the system's
        // commit limit set to physical memory plus the file's size. On an `smss` boot smss makes
        // it (NtCreatePagingFile), as on Windows 2000.
        S::PagingFile => crate::mem::pagingfile::boot_start(),
        // ntdll's pages: the kernel's for the boot's life, every process one more holder of them —
        // made before the teardown audit's baseline, as the boot's other permanent pages are.
        S::SystemDlls => crate::exec::loader::prepare_system_dlls(),
    }
}

/// COM1, after the POST code.
#[cfg(target_arch = "x86")]
fn com1() {
    // Signal that we've started by writing to port 0x80 (POST code port)
    // SAFETY: ring 0; port 0x80 is the POST diagnostic port, which no device claims, so the write
    // has no effect beyond the code a debug card would display.
    unsafe {
        core::arch::asm!("out 0x80, al", in("al") 0xFEu8, options(nomem, nostack, preserves_flags));
    }

    // The debug port first, in a build with one (crate::log).
    crate::log::init();
}

/// The CPU tables (so faults print diagnostics on COM1 instead of triple-faulting) and the
/// floating-point unit.
#[cfg(target_arch = "x86")]
fn cpu() {
    // SAFETY: boot CPU, ring 0, interrupts disabled, before any code that might fault.
    unsafe { crate::cpu::init() };
    // The boot processor counts itself among the started ones (KiInitializeKernel's part).
    crate::processors::start(0);
    // Every thread's floating-point state is saved with `fxsave`: enabled before the first switch.
    // SAFETY: boot CPU, ring 0, before any thread exists.
    unsafe { crate::cpu::fpu::init() };
}

/// The loader's hand-off and physical memory: the boot banner, the hand-off read into the boot
/// record (a kernel started by neither Multiboot protocol stops), every usable frame handed to the
/// frame database, and paging moved onto the kernel's own tables, in frames of their own.
#[cfg(target_arch = "x86")]
fn memory(magic: u32, multiboot_info: u32) {
    if magic != handoff::MULTIBOOT1_MAGIC && magic != handoff::MULTIBOOT2_MAGIC {
        crate::stop!(
            PHASE0_INITIALIZATION_FAILED,
            [magic, 0, 0, 0],
            "boot",
            "not started by a Multiboot loader (EAX = {:#010x})",
            magic
        );
    }

    crate::klog!(Screen, "boot", raw, "F2K Booted Successfully");
    crate::klog!(
        Screen,
        "boot",
        raw,
        "Fenêtre 2000 - Windows 2000 compatible OS in Rust"
    );
    // The hand-off first: it lives in loader memory the frame allocator reclaims next.
    handoff::capture(magic, multiboot_info);
    if let Some(line) = cmdline::user_command_line(cmdline::kernel_command_line()) {
        crate::klog!(
            Debug,
            "boot",
            "command line: {}",
            core::str::from_utf8(line).unwrap_or("(not ASCII)")
        );
    }

    // Size the frame database from the memory map and hand every usable frame (minus the kernel
    // image's, the database's own and, for now, the boot loader's) to the frame allocator.
    crate::mem::bootmem::boot_init(handoff::record());
    crate::mem::bootmem::with_frame_db(|db| {
        let pages = crate::mem::bootmem::physical_pages();
        crate::klog!(
            Debug,
            "mm",
            sos,
            "frame database: {} frames for {} physical pages ({} MiB)",
            db.frame_count(),
            pages,
            pages / 256
        );
        // The audit runs with or without the debug port: a corrupt list stops the machine.
        let audit = db.audit();
        crate::klog!(
            Debug,
            "mm",
            "frame database audit: {}",
            if audit.is_ok() { "ok" } else { "FAILED" }
        );
        crate::bugcheck::frames_hold(audit);
    });

    // Paging moves off the boot loader's tables onto the boot directory and tables, built in frames
    // of the kernel's own with the same picture: the processor never walks the loader's again, and
    // the loader's memory goes back to the frame database.
    crate::mem::paging::install_boot_directory();
    crate::mem::bootmem::release_loader_memory();
    // The memory map is consumed: remove the low identity window. Nothing below KERNEL_BASE is
    // mapped from here on.
    crate::mem::paging::teardown_low_identity();
    // Install the runtime table access (self-map, scratch table).
    crate::mem::paging::init_table_access();
    // The kernel stack region's and the nonpaged pool's tables are made on demand, as stacks and
    // blocks first reach each window, and installed in every directory then (`mem::ktables`).
    // The framebuffer region's tables, shared alike: the display's linear framebuffer is mapped
    // into them when the graphics mode is set.
    crate::mem::paging::init_framebuffer_tables();
    // The MMIO region's tables, shared alike: device register ranges map into them (MmMapIoSpace).
    crate::mem::paging::init_mmio_tables();
    // The modules region's tables, shared alike: loaded driver images map into them (the .sys
    // loader).
    crate::mem::paging::init_module_tables();
}

/// The ACPI tables, then the interrupt core.
#[cfg(target_arch = "x86")]
fn interrupts() {
    // The ACPI tables first, as halmacpi reads them before it programs an interrupt controller:
    // reported on COM1 and kept.
    crate::hal::acpi::init();
    // The HAL personality (`hal=`): the standard PC's 8259 pair, or the ACPI PC's APICs, opened
    // and their lines handed vectors here, before the interrupt core installs the levels.
    crate::hal::choose();
    // The interrupt subsystem: the remapped controller behind the claim seam, the interval timer at
    // the captured platform rate, the interval clock connected to its vector — and interrupts fly
    // from here on (the idle path and ring 3 both run with them enabled; the gates mask on entry).
    // SAFETY: boot CPU, ring 0, interrupts disabled, sole access to the controllers; the IDT gates
    // (exception, syscall, hardware vectors) are installed.
    unsafe { crate::interrupt::init() };
}

/// The device tree, reported on COM1.
#[cfg(target_arch = "x86")]
fn device_tree() {
    // The device tree: the scan's functions as nodes, each interrupt pin routed through the PIRQ
    // table to its ISA line and its vector in the HAL's band. Reported on COM1, one line per
    // routed pin; the firmware routing table's override seam stays with the ACPI slice.
    let nodes = crate::dev::init_nodes_from_pci();
    crate::klog!(Debug, "dev", "dev: {} nodes", nodes.len());
    for node in nodes.iter() {
        if let Some(interrupt) = node.interrupt {
            crate::klog!(
                Debug,
                "dev",
                "dev: {:02x}:{:02x}.{} pin {} irq {} vector {:#04x}",
                node.address.bus,
                node.address.dev,
                node.address.func,
                interrupt.pin,
                interrupt.isa_line,
                interrupt.vector
            );
        }
    }
}

#[cfg(target_arch = "x86")]
core::arch::global_asm!(
    // 64 KiB boot stack. Generously sized: early boot code keeps whole subsystem structures (frame
    // database, formatting state) as stack locals, and overflowing the stack corrupts adjacent
    // statics. The top is exported: the multi-process runner's context switch lands here between
    // processes (the kernel image window is mapped in every address space).
    ".section .bss.boot_stack, \"aw\", @nobits",
    ".align 16",
    "boot_stack_bottom:",
    ".skip 65536",
    ".global boot_stack_top",
    "boot_stack_top:",
    // The image's entry point. The boot loader jumps here with paging on, the image mapped at its
    // linked addresses, interrupts off, EAX the Multiboot magic and EBX the Multiboot
    // information's physical address; it leaves no stack to run on.
    ".section .text._start, \"ax\"",
    ".global _start",
    "_start:",
    "    cld",
    "    mov esp, offset boot_stack_top",
    // kmain's entry alignment: the ABI wants ESP + 4 a multiple of 16 at entry (the stack slot
    // just above the return address), which makes the return address land 12 mod 16. Two argument
    // words and the return address below the 16-aligned stack top reach only 4 mod 16, so 8 bytes
    // of padding go between the stack top and the first argument.
    "    sub esp, 8",
    "    push ebx", // kmain arg 2: Multiboot info physical address
    "    push eax", // kmain arg 1: Multiboot magic
    "    call kmain",
    "2:  cli",
    "    hlt",
    "    jmp 2b",
);
