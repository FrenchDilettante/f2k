"""kernel - the kernel's own boots: fault stubs, the Limine disk path, the program smokes, the
multi-process suite, its concurrent runs, the RAM disk, and the interrupt and IDE diagnostics.

These boots carry no sectioned capture to compare against: each case takes the suite's one build
(its fault and smoke diagnostics are test hooks, each armed by the kernel option `testhook=<name>`:
kernel/src/boot/testhook.rs), boots the kernel ELF through QEMU's Multiboot loader (`image="kernel"`), its disk in memory for the kernel's RAM disk or, where the
case declares `storage="ide"` or the run asks for it (F2K_STORAGE=ide; see `f2kboot.STORAGES`),
attached to the IDE controller, or the disk itself through Limine (`image="disk"`, always on the
IDE disk), and passes once its expected strings have appeared on COM1 by its rules (see
`f2kboot.Expectation`): each a substring of some line, in any order, or in order with `ordered`;
`contiguous` strings must match consecutive lines, `forbids` strings fail the case on sight, and
"KERNEL PANIC" fails every case. `cmdline` is the user program's command line: QEMU's `-append`
on a kernel boot, the Limine entry's `cmdline` on a disk boot; without one the kernel runs exit0.
`kernel_options` are the kernel's own options, the text before the command line's "--" (the
kernel's option `screens`, for instance), on either path.

The program smokes (ret0, hello) run the root directory's single-path fixtures, selected by the
command line (tests/core/test_limine.py names the sectioned blocks that succeeded the retired ones).

    uv run pytest tests/core/kernel              # every case
    uv run pytest tests/core/kernel -m kernel    # the Multiboot cases (-m disk: the Limine ones)
    uv run pytest tests/core/kernel -k fault-ud  # one case
"""
from __future__ import annotations

from dataclasses import dataclass

import zlib

import pytest

import f2kboot

# The disk build copies tests/core/hello/hello.exe into the volume as HELLO.EXE (cluster 3), so the
# disk-smoke checksums below are this file's offline CRC-32s, computed here: every rebuild of the
# fixture (a common/f2kt.h change stamps into it) moves them, and the test follows the file.
HELLO_EXE = f2kboot.fixture_directory("hello") / "hello.exe"
HELLO_BYTES = HELLO_EXE.read_bytes()
HELLO_SIZE = len(HELLO_BYTES)
HELLO_CRC = f"0x{zlib.crc32(HELLO_BYTES):08X}"
HELLO_LBA_CRC = f"0x{zlib.crc32(HELLO_BYTES[:512]):08X}"       # one sector
HELLO_LBA8_CRC = f"0x{zlib.crc32(HELLO_BYTES[:4096]):08X}"      # eight sectors

# Output no case may produce: a kernel panic is never an expected outcome, nor an object that
# outlived its process (the object audit, in every teardown).
DEFAULT_FORBIDS = ("KERNEL PANIC", "F2K: object audit FAILED")
DEFAULT_TIMEOUT = 10.0

# The base profile: the subsystem table's Boot rows, which every boot starts (kernel/src/boot/subsys.rs).
BASE_PROFILE = (
    "com1", "cpu", "memory", "console", "registry", "quantum", "io", "interrupts", "scheduler",
    "ramdisk", "block", "bootvol", "pagingfile", "ntdll",
)
# Every subsystem, as a boot without `subsys=` selects them, and reports them: all but win32k's
# window station and fonts started by the boot, those two left for the first win32k service (the
# Demand rows).
ALL_SUBSYSTEMS = (
    "F2K: subsystems: com1,cpu,memory,console,registry,quantum,io,interrupts,scheduler,pci,"
    "devtree,ramdisk,ide,keyboard,block,bootvol,pagingfile,ntdll (18 of 20), on demand: winsta,fonts"
)

# Every full boot's own checks, before any program runs.
BOOTED = (
    "F2K Booted Successfully",
    "F2K: frame database audit: ok",
)

# The PCI enumeration's lines, in order (both boot paths): the development machine's five
# functions as the boot's `hw::pci` scan reports them, the one interrupt pin in use routed
# through the ISA bridge's PIRQB to ISA IRQ 10.
PCI_ENUMERATION = (
    "F2K: pci: 5 devices",
    "F2K: pci: 00:00.0 8086:1237 class 060000 rev 02 pin 0 irq -",
    "F2K: pci: 00:01.0 8086:7000 class 060100 rev 00 pin 0 irq -",
    "F2K: pci: 00:01.1 8086:7010 class 010180 rev 00 pin 0 irq -",
    "F2K: pci: 00:01.3 8086:7113 class 068000 rev 03 pin 1 irq 10",
    "F2K: pci: 00:02.0 1234:1111 class 030000 rev 02 pin 0 irq -",
)
# The same scan on a boot that reads its disk by "usb" (F2K_STORAGE=usb): the image is attached
# through a piix3-usb-uhci controller, which the scan reports as a sixth function, its pin routed
# to ISA IRQ 11. A Limine boot always reads the IDE disk, so it sees the five whatever the run asks.
PCI_ENUMERATION_USB = (
    "F2K: pci: 6 devices",
    *PCI_ENUMERATION[1:],
    "F2K: pci: 00:03.0 8086:7020 class 0c0300 rev 01 pin 4 irq 11",
)
# The same scan on a boot that reads its disk by "xhci" (F2K_STORAGE=xhci): the image attached
# through a qemu-xhci controller instead, its pin routed to ISA IRQ 11.
PCI_ENUMERATION_XHCI = (
    "F2K: pci: 6 devices",
    *PCI_ENUMERATION[1:],
    "F2K: pci: 00:03.0 1b36:000d class 0c0330 rev 01 pin 1 irq 11",
)

# The ACPI tables of QEMU's `pc` under SeaBIOS, as the HAL's boot walk reports them
# (kernel/src/hal/acpi/): one processor, one I/O APIC, the ISA overrides (IRQ 0 on GSI 2), ACPI
# 1.0's FADT with its PM timer and no reset register, the HPET, no MCFG (that is q35's). The 8259
# pair still delivers the interrupts: the boot runs on to its program's exit.
ACPI_PC = (
    "F2K: acpi: madt: local apic at 0xfee00000, 8259 pair present",
    "F2K: acpi: madt: processor uid 0 apic id 0 enabled",
    "F2K: acpi: madt: io apic id 0 at 0xfec00000, gsi base 0",
    "F2K: acpi: madt: override bus 0 irq 0 -> gsi 2, polarity bus, trigger bus",
    "F2K: acpi: madt: 1 processors (1 enabled), 1 io apics, 5 overrides, 0 nmi sources, "
    "1 local apic nmis, 0 other entries, 0 dropped",
    "F2K: acpi: fadt: revision 1, 116 bytes, sci irq 9, smi command 0xb2, acpi enable 0xf1 (not written)",
    "F2K: acpi: fadt: pm timer io 0x608, 24-bit",
    "F2K: acpi: fadt: boot arch none (acpi 1.0 table), 8042 yes",
    "F2K: acpi: hpet: number 0 at memory 0xfed00000, 3 comparators, 64-bit counter, "
    "legacy replacement yes, vendor 0x8086, minimum tick 0",
    "F2K: acpi: mcfg none",
)
# A table the walk refused, a missing pointer: never on QEMU.
ACPI_FORBIDS = (", skipped", "F2K: acpi: rsdp none", "F2K: acpi: rsdp refused", "F2K: acpi: madt none")

# The irq-smoke boot's lines, in order (both boot paths). The PIT runs in mode 2, the rate generator.
IRQ_SMOKE = (
    *BOOTED,
    "F2K: irq-smoke: PIC remapped (master 0x30, slave 0x38, IRQ0 unmasked)",
    "F2K: irq-smoke: PIC line masks: master 0xfe, slave 0xff",
    "F2K: irq-smoke: PIT programmed (mode 2, divisor 11949, 10.0144 ms tick)",
    "F2K: irq-smoke: PIT channel 0 read-back: mode 2, lobyte/hibyte, binary",
    "F2K: irq-smoke: timer live (>= 5 ticks observed)",
    "F2K: irq-smoke: clock DPC fired",
    "F2K: irq-smoke: interrupt audit: ok",
    "F2K: image loaded",
    "F2K: entering ring 3",
    "F2K: user process exited normally (exit code=0)",
)

# The multi-process suite's lines: exit0, ret0, bare, bare, bare null-write, exit0 in one
# boot (the command line lists them, ` ;; ` between two), each process torn down to the post-boot
# baseline before the next starts. COM1 protocol (the kernel's runner implements it; the shapes
# parallel the single-process lines with the per-process index and name added):
#   start:       F2K: process <i> of <n>: <its command line>
#   normal exit: F2K: process <i> (<name>) exited normally (exit code=N)
#   fault:       F2K: process <i> (<name>) ended by fault (vector N, exit code=X)
#   teardown:    F2K: process <i> teardown audit: frame database ok
#   summary:     F2K: process suite complete: 6 run, 0 faulted, 0 leaks
# The teardown line prints after every process (all six), so every index is asserted
# independently. bare null-write writes through the unmapped NULL page, which raises #PF (vector
# 14): the access violation reaches kernel32's BaseProcessStart frame, whose
# UnhandledExceptionFilter verdict calls ExitProcess with STATUS_ACCESS_VIOLATION — an exit, not a
# kernel-ended fault (F2K's own expectation, as Windows 2000 builds the start frame; the fixture's
# exit code is the same either way). bare's default run (its image checks, 256 KiB of stack grown
# on demand) is legs 3 and 4.
PROCESS_SUITE_PROGRAMS = (
    "exit0", "ret0", "CORPUS\\bare.exe", "CORPUS\\bare.exe", "CORPUS\\bare.exe null-write", "exit0",
)
PROCESS_SUITE = (
    *BOOTED,
    *(f"F2K: process {index} of 6: {program}" for index, program in enumerate(PROCESS_SUITE_PROGRAMS, start=1)),
    "F2K: process 1 (exit0) exited normally (exit code=0)",
    "F2K: process 1 teardown audit: frame database ok",
    "F2K: process 2 (ret0) exited normally (exit code=0)",
    "F2K: process 2 teardown audit: frame database ok",
    "F2K: process 3 (bare) exited normally (exit code=0)",
    "F2K: process 3 teardown audit: frame database ok",
    "F2K: process 4 (bare) exited normally (exit code=0)",
    "F2K: process 4 teardown audit: frame database ok",
    "F2K: process 5 (bare) exited normally (exit code=3221225477)",
    "F2K: process 5 teardown audit: frame database ok",
    "F2K: process 6 (exit0) exited normally (exit code=0)",
    "F2K: process 6 teardown audit: frame database ok",
    "F2K: process suite complete: 6 run, 0 faulted, 0 leaks",
)

# The concurrent runs (the kernel option `concurrent`): every leg loaded, its start line printed as
# it is, before any runs; then all run side by side on the scheduler. Their output interleaves on
# COM1, so the whole log is judged, in order. Each leg's end line prints at its end, the audit lines
# together once no process is left (in reap order), then the summary.
#
# A long leg and a short one: sched's sleep section sleeps and waits for over half a second in all
# (200 ms, then shorter sleeps and timed waits); hello runs and ends meanwhile. Which prints first
# varies (each loads its DLLs on its own main thread, through disk reads that let the other run);
# leg 2's end before leg 1's does not, and a runner of one leg at a time can never print it.
PROCESS_CONCURRENT = (
    *BOOTED,
    "F2K: process 1 of 2: CORPUS\\sched.exe sleep",
    "F2K: process 2 of 2: hello",
    "Hello, world!",
    "F2K: process 2 (hello) exited normally (exit code=0)",
    "sched: done",
    "F2K: process 1 (sched) exited normally (exit code=0)",
    "F2K: process 2 teardown audit: frame database ok",
    "F2K: process 1 teardown audit: frame database ok",
    "F2K: process suite complete: 2 run, 0 faulted, 0 leaks",
)
# F2K's own ps.exe beside a sleeping program: sched's sleep section is still asleep when ps lists
# the processes (kernel32's ToolHelp over NtQuerySystemInformation's listing), so its lines show
# the idle process, the System process (PID 8, its two threads the console's control thread and
# win32k's raw input thread), sched
# and ps itself, sorted by id, each a boot's program (no creator) at the normal class's base
# priority; ps ends first, then sched, both torn down clean.
PROCESS_PS = (
    *BOOTED,
    "F2K: process 1 of 2: CORPUS\\sched.exe sleep",
    "F2K: process 2 of 2: WINNT\\system32\\ps.exe",
    "  PID  PPID  THR  PRI  NAME",
    "    0     0    1    0  [System Process]",
    "    8     0    2    8  System",
    r"re:^ +\d+     0 +\d+    8  sched\.exe$",
    r"re:^ +\d+     0    1    8  ps\.exe$",
    "F2K: process 2 (ps) exited normally (exit code=0)",
    "sched: done",
    "F2K: process 1 (sched) exited normally (exit code=0)",
    "F2K: process 2 teardown audit: frame database ok",
    "F2K: process 1 teardown audit: frame database ok",
    "F2K: process suite complete: 2 run, 0 faulted, 0 leaks",
)
# The same image twice, alive together at the same image base and the same TEB addresses, each in
# its own address space: both print their section's header before either ends, so the scheduler
# ran one while the other slept; both run to their own end, in either order.
PROCESS_CONCURRENT_SAME_IMAGE = (
    *BOOTED,
    "F2K: process 1 of 2: CORPUS\\sched.exe sleep",
    "F2K: process 2 of 2: CORPUS\\sched.exe sleep",
    "== sleep",
    "== sleep",
    "re:^F2K: process [12] \\(sched\\) exited normally \\(exit code=0\\)$",
    "re:^F2K: process [12] \\(sched\\) exited normally \\(exit code=0\\)$",
    "re:^F2K: process [12] teardown audit: frame database ok$",
    "re:^F2K: process [12] teardown audit: frame database ok$",
    "F2K: process suite complete: 2 run, 0 faulted, 0 leaks",
)

# Sixteen C-runtime (/MD) programs alive at once (once the process pool's whole capacity): hellomd first,
# then fifteen of spawn's companion program sleeping two seconds (it prints nothing), so all sixteen
# hold their DLLs' views together. Each maps kernel32 and msvcrt from the volume: every process
# maps the same two image segments, its sections closed once mapped, so the section pool does not
# grow with the processes. hellomd prints and ends while the others sleep; then they end, in any
# order, and every process is torn down clean.
PROCESS_CONCURRENT_MD_PROGRAMS = ("CORPUS\\hellomd.exe", *("CORPUS\\spawnkid.exe sleep 2000",) * 15)
PROCESS_CONCURRENT_MD = (
    *BOOTED,
    *(f"F2K: process {index} of 16: {program}" for index, program in enumerate(PROCESS_CONCURRENT_MD_PROGRAMS, start=1)),
    "Hello, world!",
    "F2K: process 1 (hellomd) exited normally (exit code=0)",
    *("re:^F2K: process ([2-9]|1[0-6]) \\(spawnkid\\) exited normally \\(exit code=0\\)$",) * 15,
    *("re:^F2K: process ([1-9]|1[0-6]) teardown audit: frame database ok$",) * 16,
    "F2K: process suite complete: 16 run, 0 faulted, 0 leaks",
)

# A hundred exit0 legs side by side, past the 64 processes F2K's fixed pool once held: the processes
# have no cap but memory (slot-pool slice 19), so every leg loads, runs and is torn down clean, and
# every audit line waits in the ledger made for the boot's legs until the last reap.
PROCESS_CONCURRENT_MANY = (
    *BOOTED,
    *(f"F2K: process {index} of 100: exit0" for index in range(1, 101)),
    "F2K: process suite complete: 100 run, 0 faulted, 0 leaks",
)

# The session's end (kernel/src/session.rs), driven by the kernel option `end-session=<flags>`: no
# program of the corpus asks for a session's end the real machine would grant (it would shut the
# capture machine down), so the option takes the boot's first generated control event for
# ExitWindowsEx(<flags>) from the program that generates it. The ctrl fixture generates its first
# event into its child's group once the child's handlers are in place, so the session ends at a
# known point: ctrl.exe the caller (asked last), its child ctrlkid, and beside them spawnkid
# sleeping a minute with no handler (a leg of its own, connected to the console before the child).
# `session-wait=200` seeds the registry's WaitToKillAppTimeout (HKCU\Control Panel\Desktop) with
# 200 ms instead of Windows 2000's 20 s: the wait each process has to end once asked. A process
# the session's end ends exits with 0xC000013A (STATUS_CONTROL_C_EXIT, 3221225786), as its default
# handler would.
SESSION_KID = "re:^F2K: child process \\d+ \\(CTRLKID\\) exited normally \\(exit code={}\\)$"
SESSION_ENDED_AFTER_WAIT = "re:^F2K: session: process \\d+ \\({}\\) still running after 200 ms: ended$"
SESSION_LEGS = ("CORPUS\\ctrl.exe {}", "CORPUS\\spawnkid.exe sleep 60000")
# The machine's end once the session has ended: NtShutdownSystem's steps with its action (the ctrl
# fixture writes no file, so the volume is the one the boot mounted; the disk's write cache flushed
# all the same), then the halt's closing line or the restart's.
SESSION_MACHINE_END = (
    "F2K: shutdown: {}",
    "F2K: shutdown: volume unchanged since its mount",
    "F2K: shutdown: disk cache flushed",
    "F2K: shutdown: registry flushed (no hive on disk)",
    "F2K: shutdown complete",
)
# The shutdown's disk-cache line, by the boot volume's disk: a RAM or IDE disk flushes its cache
# (DISK_CACHE_FLUSHED, above); a USB key's mass-storage LUN takes no cache flush, and the shutdown
# reports that instead (swapped in by storage_aware_expectations for a "usb" or "xhci" boot).
DISK_CACHE_FLUSHED = "F2K: shutdown: disk cache flushed"
USB_NO_CACHE_FLUSH = "F2K: shutdown: the disk takes no cache flush"
# The runner's summary once every leg is torn down. The session's end waits for every ended
# process's teardown before the machine's end, so the summary (which follows every leg's audit
# line, at the last reap) and the machine's end are consecutive lines.
SESSION_SUMMARY = "F2K: process suite complete: 2 run, 0 faulted, 0 leaks"


def session_end(action: str, last: str) -> tuple[str, ...]:
    """The summary, then the machine's end with `action`, then its `last` line, consecutive."""
    return (SESSION_SUMMARY, *(line.format(action) for line in SESSION_MACHINE_END), last)


# A shutdown: CTRL_SHUTDOWN_EVENT (6) to each process. spawnkid's default handler ends it; the
# child's handlers run, the last registered first, and the one answering TRUE lets its main thread
# end it with 0; ctrl.exe's own handler answers TRUE and keeps it running, so it is ended after the
# wait. The child ctrl.exe started meanwhile (the next case of its section, its Ctrl+Break held
# while the session ends) is reached after it. The last process's reap reports the runner's
# summary, every process torn down clean; then the machine's end, right after it.
SESSION_SHUTDOWN = (
    *BOOTED,
    "kid: registered [TFF]: every call ret=1 yes",
    "F2K: process 2 (spawnkid) exited normally (exit code=3221225786)",
    "kid: handler 3: event 6, on the main thread no, on the first handler's thread yes, answers FALSE",
    "kid: handler 2: event 6, on the main thread no, on the first handler's thread yes, answers FALSE",
    "kid: handler 1: event 6, on the main thread no, on the first handler's thread yes, answers TRUE",
    "kid: a handler answered TRUE: the main thread runs on",
    SESSION_KID.format(0),
    SESSION_ENDED_AFTER_WAIT.format("ctrl"),
    "F2K: process 1 (ctrl) exited normally (exit code=3221225786)",
    "kid: handler 2: event 6, on the main thread no, on the first handler's thread yes, answers TRUE",
    SESSION_KID.format(0),
    *session_end("ShutdownNoReboot", "It is now safe to turn off your computer."),
)
# A logoff: CTRL_LOGOFF_EVENT (5) to each process. The child (ctrlkid listen) records the event
# and answers TRUE, then waits five seconds for a Ctrl+Break that is held while the session ends:
# it is ended after the wait, which ctrl.exe sees as its child's end. ctrl.exe and the child it
# starts next are ended after the wait too. No machine's end follows a logoff: the runner sees its
# programs end, as on any boot.
SESSION_LOGOFF = (
    *BOOTED,
    "F2K: process 2 (spawnkid) exited normally (exit code=3221225786)",
    SESSION_ENDED_AFTER_WAIT.format("CTRLKID"),
    SESSION_KID.format(3221225786),
    "the child's end: WAIT_OBJECT_0, exit code 0xC000013A",
    SESSION_ENDED_AFTER_WAIT.format("ctrl"),
    "F2K: process 1 (ctrl) exited normally (exit code=3221225786)",
    SESSION_ENDED_AFTER_WAIT.format("CTRLKID"),
    SESSION_KID.format(3221225786),
    SESSION_SUMMARY,
)
# A forced restart (EWX_REBOOT | EWX_FORCE): each process ended without an event or a wait, the
# caller last, then, once every process is torn down, the machine's end with ShutdownReboot (1).
SESSION_FORCED = (
    *BOOTED,
    "kid: registered [TFF]: every call ret=1 yes",
    "F2K: process 2 (spawnkid) exited normally (exit code=3221225786)",
    SESSION_KID.format(3221225786),
    "F2K: process 1 (ctrl) exited normally (exit code=3221225786)",
    *session_end("ShutdownReboot", f2kboot.RESTARTING),
)

# The session's end through a program's windows: the endsess fixture's companion, endkid.exe, the
# boot's one program, makes a hidden window answering WM_QUERYENDSESSION as told, then asks for a
# shutdown itself (ExitWindowsEx(EWX_SHUTDOWN), which Windows 2000 refuses without the privilege
# and F2K, checking none, takes), and pumps its messages. The caller is asked last, and here alone:
# WM_QUERYENDSESSION with lParam 0, then WM_ENDSESSION with the outcome. The program is built
# beside the endsess fixture on the real machine.
ENDKID = "CORPUS\\endkid.exe {} shutdown"
ENDKID_ASKED = (
    *BOOTED,
    "endkid: window made; it answers WM_QUERYENDSESSION {0}",
    "endkid: ExitWindowsEx(EWX_SHUTDOWN): ret=1 err=-",
    "endkid: WM_QUERYENDSESSION wParam=0 lParam=0x00000000: answers {0}",
)
# It answers TRUE: told the session ends, it is ended (its windows go with it), torn down, and the
# machine's end follows.
SESSION_WINDOWS_AGREE = (
    *(line.format("TRUE") for line in ENDKID_ASKED),
    "endkid: WM_ENDSESSION wParam=1 lParam=0x00000000",
    "F2K: user process exited normally (exit code=3221225786)",
)
# It answers FALSE: told the session goes on, it ends itself with 0; the session's end is
# cancelled, with no machine's end.
SESSION_WINDOWS_REFUSE = (
    *(line.format("FALSE") for line in ENDKID_ASKED),
    "endkid: WM_ENDSESSION wParam=0 lParam=0x00000000",
    "re:^F2K: session: process \\d+ \\(endkid\\) refused to end: the session's end is cancelled$",
    "F2K: user process exited normally (exit code=0)",
)

# What a one-process boot reports once its program has run and its process is gone.
EXITED_CLEAN = (
    "F2K: user process exited normally (exit code=0)",
    "F2K: teardown audit: frame database ok",
)

# S8's boot wiring (additive; this slice's own block — another agent edits this file too): the
# loaded-driver chain every boot reports once the fastfat.sys image is obtainable, from the mapping
# on. The line above the chain names the image's source — the fastfat.sys module when the loader
# carried it, /fastfat.sys read from the boot volume when it did not — and is pinned per case. The
# addresses vary with the build, so those lines are patterns.
SYS_LOAD_CHAIN = (
    r"re:^F2K: sys-load: image mapped at 0xc6800000 \(\d+ bytes\), \d+ imports resolved$",
    "F2K: sys-load: DriverEntry returned 0x0",
    r"re:^F2K: sys-load: driver registered \(object at 0x[0-9a-f]+\)$",
    r"re:^F2K: sys-load: boot volume device 0x[0-9a-f]+ and the boot partition handed over$",
    r"re:^F2K: sys-load: mount through the loaded driver claimed by 0x[0-9a-f]+$",
    r"re:^F2K: sys-load: general volume served by the loaded driver \(volume at 0x[0-9a-f]+\)$",
    f"F2K: sys-load: general volume reads HELLO.EXE ({HELLO_SIZE} bytes)",
)


# The large-memory boots' programs: the memory fixture's sysinfo block (GlobalMemoryStatus) and
# vmdemand's (the performance class against GlobalMemoryStatus), one after the other.
MEMORY_PROGRAMS = ("CORPUS\\memory.exe sysinfo", "CORPUS\\vmdemand.exe sysinfo")
MEMORY_SYSINFO = (
    "GlobalMemoryStatus: length 32, total virtual 0x7FFE0000, physical at least 16 MiB yes",
    "F2K: process 1 teardown audit: frame database ok",
    "commit: limit pages == dwTotalPageFile/pages: yes, avail == (limit-committed): yes",
    " <= 100: yes",
    "F2K: process 2 teardown audit: frame database ok",
    "F2K: process suite complete: 2 run, 0 faulted, 0 leaks",
)


@dataclass(frozen=True)
class Case:
    name: str
    description: str
    image: str
    expects: tuple[str, ...]
    features: tuple[str, ...] = ()
    cmdline: str | None = None
    ordered: bool = False
    contiguous: tuple[str, ...] = ()
    forbids: tuple[str, ...] = ()
    # A COM1 line on which the harness presses a key (QEMU's monitor `sendkey`), once.
    press_on: str | None = None
    # The kernel's own options, before the kernel command line's "--" (none: the defaults).
    kernel_options: str = ""
    # The boot's seconds before the case fails as timed out (a boot loading many programs needs room
    # under a parallel run's load).
    timeout: float = DEFAULT_TIMEOUT
    # Where a kernel-path boot reads its disk (`f2kboot.STORAGES`): "ide", the IDE disk (a case of
    # the IDE path: the disk's interrupts, a read that blocks), "ram", the image as a Multiboot
    # module the kernel's RAM disk reads, or "usb"/"xhci", the key attached through a UHCI/xHCI
    # controller the kernel's own USB stack enumerates; None, by default, the run's (F2K_STORAGE,
    # "ram" unless set). A Limine boot always reads the IDE disk.
    storage: str | None = None
    # The guest memory, QEMU's -m ("512M"; None: the boot's default). A RAM-disk boot always has
    # f2kboot.RAM_MEMORY, so a case declaring memory boots the IDE disk.
    memory: str | None = None
    # The kernel subsystems the boot starts beside the base profile (`f2kboot.OPTIONAL_SUBSYSTEMS`,
    # the alias "gui"); None, by default, what the command line's programs import
    # (`f2kboot.command_needs`). The IDE disk's "ide" and a `press_on` case's "keyboard" come
    # with the boot. A case whose kernel_options say `subsys=` chooses for itself.
    needs: tuple[str, ...] | None = None

    def __post_init__(self) -> None:
        assert self.image in ("kernel", "disk"), f"{self.name}: image is kernel or disk"
        assert self.expects and all(self.expects), f"{self.name}: expects is non-empty"
        assert self.storage in (None, *f2kboot.STORAGES), f"{self.name}: storage is one of {f2kboot.STORAGES}"
        assert self.image == "kernel" or self.storage != "ram", f"{self.name}: a Limine boot reads the IDE disk"
        assert self.memory is None or self.storage == "ide", f"{self.name}: memory needs the IDE disk"


def both_paths(name: str, description: str, **fields) -> tuple[Case, Case]:
    """A case on the kernel path (QEMU's Multiboot loader) and its `-disk` twin (Limine)."""
    return (
        Case(name=name, description=f"{description} (kernel path)", image="kernel", **fields),
        Case(name=f"{name}-disk", description=f"{description} (Limine disk path)", image="disk",
             **fields),
    )


def program_smoke(program: str, description: str, expects: tuple[str, ...], **fields) -> tuple[Case, Case]:
    """A root-directory program run by its command line, on both boot paths: the boot's checks,
    the command line the kernel took, the program's own lines, its clean exit and teardown."""
    return both_paths(
        f"{program}-smoke",
        description,
        cmdline=f"{program}.exe",
        expects=(
            # The command line is reported first thing, before the boot's own checks.
            "F2K Booted Successfully",
            f"F2K: command line: {program}.exe",
            *BOOTED[1:],
            "F2K: image loaded",
            "F2K: entering ring 3",
            *expects,
            *EXITED_CLEAN,
        ),
        **fields,
    )


CASES = (
    Case(
        name="fault-ud",
        description="#UD right after init: exception dump without a CPU error code, then the stop: an illegal instruction nothing handled",
        image="kernel",
        kernel_options="testhook=fault-test-ud",
        expects=(
            "F2K: GDT after load: 0x00cf9b000000ffff 0x00cf93000000ffff",
            "CPU EXCEPTION: vector 6",
            "error code 0x00000000",
            r"re:^STOP: 0x0000001E \(0xC000001D, 0x8[0-9A-F]{7}, 0x00000000, 0x00000000\) KMODE_EXCEPTION_NOT_HANDLED$",
        ),
        ordered=True,
    ),
    Case(
        name="fault-gp",
        description="#GP right after init: exception dump with the CPU error code, then the stop: an access violation nothing handled",
        image="kernel",
        kernel_options="testhook=fault-test-gp",
        expects=(
            "CPU EXCEPTION: vector 13",
            "error code 0x00000038",
            r"re:^STOP: 0x0000001E \(0xC0000005, 0x8[0-9A-F]{7}, 0x00000000, 0x00000000\) KMODE_EXCEPTION_NOT_HANDLED$",
        ),
        ordered=True,
    ),
    Case(
        name="fault-badargs",
        description="a bad user argument pointer ends the process inside the kernel's argument copy, with the access violation as its exit code",
        image="kernel",
        kernel_options="testhook=fault-test-badargs",
        expects=(
            "F2K: entering ring 3",
            "CPU EXCEPTION: vector 14",
            "F2K: user process ended by fault (bad user argument pointer, exit code=3221225477); halting",
        ),
    ),
    Case(
        name="fault-segments",
        description="ring 3 loads the TEB selector into DS/ES and keeps running across ticks and a syscall; the kernel's entry stubs load their own data segments",
        image="kernel",
        kernel_options="testhook=fault-test-segments",
        expects=(
            "F2K: entering ring 3",
            "F2K: user process exited normally (exit code=7)",
        ),
    ),
    Case(
        name="nt-close",
        description="NtClose by Windows 2000's service number (0x18) on a handle naming nothing answers STATUS_INVALID_HANDLE through the NT service table",
        image="kernel",
        kernel_options="testhook=fault-test-ntclose",
        expects=(
            "F2K: entering ring 3",
            "F2K: user process exited normally (exit code=3221225480)",
        ),
    ),
    Case(
        name="fault-threadexit",
        description="NtTerminateThread on the main thread ends it, and with it the process, with the thread's status (as returning from the entry point does)",
        image="kernel",
        kernel_options="testhook=fault-test-threadexit",
        expects=(
            "F2K: entering ring 3",
            "F2K: user process exited normally (exit code=0)",
        ),
    ),
    # Exit during a disk read: a stub process opens HELLO.EXE and starts a time-critical child that
    # seeks and reads a sector in a loop (NtCreateThread on a stack it allocated, raised through
    # NtSetInformationThread); the main thread runs again only while the child waits on the drive,
    # and calls NtTerminateProcess there. The child must finish its read — releasing the volume
    # and the drive — before it ends, so the process's end is reported by the child, and the idle
    # thread's lookup after the teardown finds the volume usable. The IDE disk: a RAM disk's read
    # never blocks, so the exit would never land inside one.
    Case(
        name="fault-exitio",
        description="ExitProcess while another thread is blocked inside a disk read leaves the volume usable after the teardown",
        image="kernel",
        storage="ide",
        kernel_options="testhook=fault-test-exitio",
        ordered=True,
        expects=(
            "F2K: entering ring 3",
            "F2K: user process exited normally (exit code=0)",
            f"F2K: exit-during-read: volume usable after teardown (HELLO.EXE, {HELLO_SIZE} bytes)",
        ),
    ),
    # User-mode callbacks: winsta's first win32k service (user32's attach has set the callback
    # table) issues the callback-smoke sequence on its way out, through user32's smoke slot. The
    # room check's depth depends on the build's frames, so only its status is pinned. The last
    # callback ends the process two levels deep: its exit code is the smoke's, and the teardown
    # audit finds nothing left of the levels it gave up.
    Case(
        name="callback-smoke",
        description="KeUserModeCallback from a system call: simple, nested 3 deep, a fault handled inside, an exception escaping a nested callback (its issuer gets STATUS_CALLBACK_POP_STACK), a user APC at a nested return, the room check, NtCallbackReturn with none outstanding, and the process's end 2 deep",
        image="kernel",
        kernel_options="testhook=callback-smoke",
        cmdline="CORPUS\\winsta.exe handles",
        ordered=True,
        expects=(
            "F2K: entering ring 3",
            "F2K: callback-smoke: simple: status 0x00000000, answer 0x00001235",
            "F2K: callback-smoke: nested 3 deep: status 0x00000000, answer 123",
            "F2K: callback-smoke: fault handled inside the callback: status 0x00000000, readable 0",
            "F2K: callback-smoke: escape: status 0x00000000, inner issuer got 0xc0000423, outer caught 0xc0000005",
            "F2K: callback-smoke: user APC at a nested return: status 0x00000000, context 0x00a9c000",
            "F2K: callback-smoke: room check: status 0xc00000fd, refused ",
            "F2K: callback-smoke: NtCallbackReturn with no callback: 0xc0000258",
            "F2K: callback-smoke: back at the thread's own level after each: yes",
            "F2K: callback-smoke: ending the process 2 deep",
            "F2K: user process exited normally (exit code=203)",
            "F2K: teardown audit: frame database ok",
        ),
        forbids=("F2K: callback-smoke: FAILED",),
    ),
    # The ACPI tables on both BIOS boot paths: QEMU's Multiboot 1 loader passes no RSDP, so the
    # kernel searches the BIOS area for it; Limine's Multiboot 2 hand-off carries it.
    Case(
        name="acpi-tables",
        description="the ACPI tables found by the BIOS search, walked and reported (kernel path)",
        image="kernel",
        ordered=True,
        expects=(
            r're:^F2K: acpi: rsdp revision 0 oem "BOCHS " from the bios search at 0xf[0-9a-f]{4}$',
            "re:^F2K: acpi: root table rsdt at 0x",
            *ACPI_PC,
            *EXITED_CLEAN,
        ),
        forbids=ACPI_FORBIDS,
    ),
    Case(
        name="acpi-tables-disk",
        description="the ACPI tables from the loader's hand-off, walked and reported (Limine disk path)",
        image="disk",
        ordered=True,
        expects=(
            'F2K: acpi: rsdp revision 0 oem "BOCHS " from the hand-off',
            "re:^F2K: acpi: root table rsdt at 0x",
            *ACPI_PC,
            *EXITED_CLEAN,
        ),
        forbids=ACPI_FORBIDS,
    ),
    # No command line on either path: the kernel runs exit0.
    *both_paths(
        "boot-smoke",
        "full boot through the first PE image (exit0) to its exit syscall, no command line",
        ordered=True,
        expects=(*BOOTED, ALL_SUBSYSTEMS, "F2K: image loaded", "F2K: entering ring 3", *EXITED_CLEAN),
        forbids=("F2K: command line:",),
        # The line naming every subsystem: all of them started but the Demand rows, which a
        # console program never asks for.
        needs=f2kboot.OPTIONAL_SUBSYSTEMS,
    ),
    *program_smoke(
        "ret0",
        "the CRT startup fixture runs to main and exits 0 through the 35-import surface",
        expects=(),
    ),
    # The console-observable corpus: hello runs the ret0 CRT startup, printf writes "Hello, world!"
    # to stdout through WriteFile, then it exits 0 — the program's own output on COM1 (no F2K:
    # prefix), before the exit line.
    *program_smoke(
        "hello",
        "the console fixture prints \"Hello, world!\" as its own COM1 output and exits 0",
        expects=("Hello, world!",),
        ordered=True,
    ),
    # S8's boot wiring (additive; this slice's own block — another agent edits this file too): the
    # fastfat.sys image loaded at boot through the .sys loader and the general volume mounted
    # through the loaded driver. The kernel path carries no fastfat.sys module (QEMU's -initrd carries
    # only the disk image), so the boot reads /fastfat.sys from the boot volume; a loader that carries
    # the module takes the same chain from the mapping on.
    Case(
        name="sys-load",
        description="the fastfat.sys image read from the boot volume and loaded through the .sys loader — mapped at the modules region, its imports resolved, DriverEntry called, the driver registered — the boot partition handed over, the mount through the loaded driver, and the general volume served by it, hello.exe read through it (kernel path)",
        image="kernel",
        cmdline="hello.exe",
        ordered=True,
        expects=(
            "F2K: sys-load: no fastfat.sys module; reading /fastfat.sys from the boot volume",
            *SYS_LOAD_CHAIN,
            "F2K: image loaded",
            "F2K: entering ring 3",
            "Hello, world!",
            *EXITED_CLEAN,
        ),
    ),
    Case(
        name="sys-load-disk",
        description="the same loaded-driver chain on the Limine disk path, whose source line names the fastfat.sys module the loader carries (boot/limine.conf) — or the volume's /fastfat.sys on a boot that carries no module",
        image="disk",
        cmdline="hello.exe",
        ordered=True,
        expects=(
            r"re:^F2K: sys-load: (no fastfat\.sys module; reading /fastfat\.sys from the boot volume|fastfat\.sys module found \(\d+ bytes at 0x[0-9a-f]+\))$",
            *SYS_LOAD_CHAIN,
            "F2K: image loaded",
            "F2K: entering ring 3",
            "Hello, world!",
            *EXITED_CLEAN,
        ),
    ),
    # The disk from memory: the image loaded as the `f2k-disk` Multiboot module, no disk attached.
    # The kernel withholds the module's frames, registers the RAM disk over them ahead of the IDE
    # controller (whose channel is empty), mounts its first partition as the boot volume, and runs a
    # program from it whose DLLs (kernel32, msvcrt) are mapped from it too.
    Case(
        name="ramdisk-smoke",
        description="the disk image as a Multiboot module: the RAM disk is registered, its first partition is the boot volume, and a C-runtime program and its DLLs load from it and run",
        image="kernel",
        storage="ram",
        cmdline="CORPUS\\hellomd.exe",
        # The IDE probe's report of the empty primary master.
        needs=("ide",),
        ordered=True,
        expects=(
            *BOOTED,
            "F2K: ram disk: 131072 sectors from the boot module at",
            "F2K: ide: no disk on the primary master",
            "F2K: image loaded",
            "F2K: entering ring 3",
            "Hello, world!",
            *EXITED_CLEAN,
        ),
    ),
    *both_paths(
        "pci-enumeration",
        "the boot enumerates the PCI bus through the config ports and reports the development machine's functions on COM1 (five, or six with the USB controller a usb or xhci run attaches), the PM function's pin routed to IRQ 10, then a program loads and runs clean",
        cmdline="CORPUS\\hellomd.exe",
        contiguous=PCI_ENUMERATION,
        needs=("pci",),
        expects=(
            *BOOTED,
            *PCI_ENUMERATION,
            "F2K: image loaded",
            "F2K: entering ring 3",
            "Hello, world!",
            *EXITED_CLEAN,
        ),
    ),
    # The storage-variant boot checks, in the standard suite: each USB variant's whole chain —
    # the controller claimed, the key's mass-storage LUN enumerated over it and registered as a
    # block device, the boot volume mounted from the key's partition — pinned by one cheap boot
    # each, so a regression in a variant fails make test without a separate F2K_STORAGE run. Each
    # case declares its storage, so it boots its variant whatever the run asks (a Limine boot
    # always reads the IDE disk, so these are kernel-path cases). The controller lines tell the
    # variants apart: the UHCI function and its BAR4, the xHCI function and its driver's running
    # report; the block lines are the chain's own evidence, the same either way.
    Case(
        name="usb-storage-boot",
        description="the usb variant end to end: the UHCI controller claimed, the key's LUN enumerated over it and registered, the boot volume mounted from the key, and a program run from it",
        image="kernel",
        storage="usb",
        cmdline="CORPUS\\hellomd.exe",
        ordered=True,
        expects=(
            *BOOTED,
            "F2K: pci: 00:03.0 8086:7020 class 0c0300 rev 01 pin 4 irq 11",
            "F2K: usb: 00:03.0 BAR4 0xc000: interrupts enabled 0x000f",
            "F2K: usb: 1 host controller(s) claimed",
            "F2K: block: disk DeviceId(2) bus Usb removable true: Partitions(1)",
            "F2K: block: boot volume on bus Usb, removable true, 129024 sectors",
            "F2K: image loaded",
            "F2K: entering ring 3",
            "Hello, world!",
            *EXITED_CLEAN,
        ),
    ),
    Case(
        name="xhci-storage-boot",
        description="the xhci variant end to end: the xHCI controller claimed, the key's LUN enumerated over it and registered, the boot volume mounted from the key, and a program run from it",
        image="kernel",
        storage="xhci",
        cmdline="CORPUS\\hellomd.exe",
        ordered=True,
        expects=(
            *BOOTED,
            "F2K: pci: 00:03.0 1b36:000d class 0c0330 rev 01 pin 1 irq 11",
            "F2K: usb: 00:03.0 xhci running, 8 ports, polled",
            "F2K: usb: 1 host controller(s) claimed",
            "F2K: block: disk DeviceId(2) bus Usb removable true: Partitions(1)",
            "F2K: block: boot volume on bus Usb, removable true, 129024 sectors",
            "F2K: image loaded",
            "F2K: entering ring 3",
            "Hello, world!",
            *EXITED_CLEAN,
        ),
    ),
    *both_paths(
        "process-suite",
        "sequential multi-process run (exit0, ret0, bare x2, bare null-write, exit0) with per-process teardown audits and a zero-leak summary",
        cmdline=" ;; ".join(PROCESS_SUITE_PROGRAMS),
        expects=PROCESS_SUITE,
    ),
    *both_paths(
        "process-concurrent",
        "two legs side by side (sched's sleep section, then hello): the short one ends before the long one, both torn down clean, then the summary",
        cmdline="CORPUS\\sched.exe sleep ;; hello",
        kernel_options="concurrent",
        ordered=True,
        expects=PROCESS_CONCURRENT,
    ),
    *both_paths(
        "process-concurrent-same-image",
        "the same image twice side by side (sched's sleep section): both alive at once at the same image base and TEB addresses, both end clean, then the summary",
        cmdline="CORPUS\\sched.exe sleep ;; CORPUS\\sched.exe sleep",
        kernel_options="concurrent",
        ordered=True,
        expects=PROCESS_CONCURRENT_SAME_IMAGE,
    ),
    *both_paths(
        "process-concurrent-md",
        "sixteen C-runtime programs alive at once (hellomd, then spawnkid sleeping, fifteen times), their DLLs' image segments shared: all end clean, then the summary",
        cmdline=" ;; ".join(PROCESS_CONCURRENT_MD_PROGRAMS),
        kernel_options="concurrent",
        ordered=True,
        expects=PROCESS_CONCURRENT_MD,
        timeout=30.0,
    ),
    # F2K's own pwd.exe, from the system directory: a boot's program starts in its image's directory
    # (kernel/src/user/params.rs, `starting_directory`: the image path in the command line's case),
    # which GetCurrentDirectoryW gives without its trailing separator. pwd prints that one line,
    # the boot's console its standard output, and ends with 0.
    *both_paths(
        "process-pwd",
        "F2K's own pwd.exe, run from \\WINNT\\system32, prints the directory it started in and exits 0",
        cmdline="WINNT\\system32\\pwd.exe",
        ordered=True,
        expects=(
            *BOOTED,
            "F2K: image loaded",
            "F2K: entering ring 3",
            r"re:^C:\\WINNT\\system32$",
            *EXITED_CLEAN,
        ),
    ),
    *both_paths(
        "process-ps",
        "F2K's own ps.exe beside sched's sleep section lists the idle process, the System process, sched and itself, sorted by id; both legs end clean, then the summary",
        cmdline="CORPUS\\sched.exe sleep ;; WINNT\\system32\\ps.exe",
        kernel_options="concurrent",
        ordered=True,
        expects=PROCESS_PS,
        # The System process's second thread, win32k's raw input thread, comes with the window
        # station.
        needs=("winsta",),
    ),
    Case(
        name="session-shutdown",
        description="a shutdown asked for by the ctrl fixture (the end-session option): CTRL_SHUTDOWN_EVENT to each console process in turn, the caller last; a handler sees it and its process ends, the default handler ends a process without one, a handler answering TRUE without ending is ended after the wait; then the summary once every process is torn down, and the machine's end right after it",
        image="kernel",
        cmdline=" ;; ".join(SESSION_LEGS).format("order"),
        kernel_options="concurrent end-session=0x1 session-wait=200",
        ordered=True,
        expects=SESSION_SHUTDOWN,
        contiguous=session_end("ShutdownNoReboot", "It is now safe to turn off your computer."),
        timeout=40.0,
    ),
    Case(
        name="session-logoff",
        description="a logoff asked for by the ctrl fixture (the end-session option): CTRL_LOGOFF_EVENT to each console process; a child whose handler answers TRUE and waits on is ended after the wait, its parent sees its end; no machine's end, the runner's summary once every program has ended",
        image="kernel",
        cmdline=" ;; ".join(SESSION_LEGS).format("ctrlc"),
        kernel_options="concurrent end-session=0x0 session-wait=200",
        ordered=True,
        expects=SESSION_LOGOFF,
        forbids=("F2K: shutdown",),
        timeout=40.0,
    ),
    Case(
        name="session-forced",
        description="a forced restart asked for by the ctrl fixture (the end-session option, EWX_REBOOT | EWX_FORCE): each console process ended without an event or a wait, the caller last; then the summary once every process is torn down, and the machine's end with ShutdownReboot right after it",
        image="kernel",
        cmdline=" ;; ".join(SESSION_LEGS).format("order"),
        kernel_options="concurrent end-session=0x6 session-wait=200",
        ordered=True,
        expects=SESSION_FORCED,
        contiguous=session_end("ShutdownReboot", f2kboot.RESTARTING),
        forbids=("event 6", "still running after"),
        timeout=40.0,
    ),
    *both_paths(
        "session-windows",
        "a shutdown asked for by a program with a window (endsess's companion endkid, answering TRUE): WM_QUERYENDSESSION, then WM_ENDSESSION TRUE, then the program ended, torn down, and the machine's end right after it",
        cmdline=ENDKID.format("yes"),
        ordered=True,
        expects=SESSION_WINDOWS_AGREE,
        contiguous=(
            "F2K: teardown audit: frame database ok",
            *(line.format("ShutdownNoReboot") for line in SESSION_MACHINE_END),
            "It is now safe to turn off your computer.",
        ),
        forbids=("refused to end", "not answering after"),
        timeout=40.0,
    ),
    *both_paths(
        "session-windows-refused",
        "a shutdown asked for by a program with a window answering FALSE (endsess's companion endkid): WM_QUERYENDSESSION, then WM_ENDSESSION FALSE, the session's end cancelled with a COM1 line, the program ending itself with 0, and no machine's end",
        cmdline=ENDKID.format("no"),
        ordered=True,
        expects=(*SESSION_WINDOWS_REFUSE, "F2K: teardown audit: frame database ok"),
        forbids=("F2K: shutdown", "not answering after"),
        timeout=40.0,
    ),
    Case(
        name="process-concurrent-many",
        description="a hundred legs side by side, past the 64 processes F2K once held (it holds as many as memory backs, as Windows 2000 does): every leg loaded, every one ends and is torn down clean, and the summary counts them all",
        image="kernel",
        cmdline=" ;; ".join(("exit0",) * 100),
        kernel_options="concurrent",
        ordered=True,
        expects=PROCESS_CONCURRENT_MANY,
        forbids=("not created", "FAILED"),
        # A hundred program loads off the boot volume, so the boot's need follows the storage the
        # run boots: measured on this machine, 0.6 s on the boot's clock from the RAM disk, 2.3 s
        # through the xHCI key, and 33-53 s through the UHCI key (F2K_STORAGE=usb) — full-speed bulk
        # moves 64-byte packets a frame apart, and the need moves with the host core's clock (this
        # machine's cores scale between about 3.0 and 5.7 GHz independently), which the boot clock's
        # load compensation does not see: a core running slowly is running, not waiting. The bound is
        # a hang-catcher, not a performance bound (the owner's ruling of 2026-12-18): 120 s sits
        # clear of the worst measured UHCI need, and every one of the hundred legs and the summary
        # is still checked.
        timeout=120.0,
    ),
    # Interrupt/timer core: the irq-smoke diagnostic boot proves the hardware layer and the
    # interrupt core are live, then the normal boot proceeds to the default image's exit (the tick
    # and the process machinery coexist, not just the diagnostic). Read from the hardware where it
    # can be: the PIC's line masks (IRQ0 the one line open before the disk connects IRQ14), the
    # PIT's read-back status for channel 0 (mode 2, both bytes, binary) beside the corpus-captured
    # divisor (11949 = 10.0144 ms); the tick counter crossing 5 (IRQ0 arrives on 0x30: on the
    # BIOS's 0x08 it would be a double fault), the clock DPC's timer expiry, and the interrupt
    # audit. The diagnostic is a test hook; the tick is default-on kernel machinery.
    *both_paths(
        "irq-smoke",
        "the interrupt diagnostic boot reports the PIC remap and masks, the PIT's programming, the live tick, the clock DPC, and the audit, then the default image exits 0",
        # The 8259 and 8254's diagnostic: the standard PC's, whatever personality the run boots.
        kernel_options="hal=standard testhook=irq-smoke",
        ordered=True,
        expects=IRQ_SMOKE,
    ),
    # The nonpaged pool grows on demand (256 MiB, 64 page tables made as blocks first reach their
    # windows): before the first process, the pool-smoke diagnostic makes a directory, takes blocks
    # of 1 MiB until they run past the old 16 MiB region, then makes a second directory. Every
    # live directory holds the new tables, the directory made before the growth reads a new page
    # through its own entry, and the tables stay when the blocks go. Then the kernel stack region
    # (448 MiB, 112 tables made as stacks first reach their windows): a stack past the old 16 MiB
    # region makes its table, installed in a directory made before it, which reaches the stack's
    # pages through its own entry; the slots below the one straddling into the next window are
    # fenced for good, so the console control thread takes that slot, its table made at its
    # creation, and runs on it; the fence moves on a window, and the first process's main thread
    # does the same with the process's directory live. Then the default image runs and
    # its teardown audit balances, the tables counted.
    Case(
        name="pool-smoke",
        description="the nonpaged pool and the kernel stack region grow past their old 16 MiB, each new page table installed in every directory (one made before the growth reads the new pages), the first process's main thread runs on a stack whose table its creation made, then the default image exits 0",
        image="kernel",
        kernel_options="testhook=pool-smoke",
        ordered=True,
        expects=(
            *BOOTED,
            "blocks of 1 MiB, past the old 16 MiB region: yes",
            "F2K: pool-smoke: tables made for the growth: yes",
            "F2K: pool-smoke: every directory holds the new tables: yes",
            "F2K: pool-smoke: a directory made before the growth reads the new pages: yes",
            "F2K: pool-smoke: blocks given back, tables kept, directories retired: yes",
            "F2K: pool-smoke: a kernel stack past the old 16 MiB region (slot 455): yes",
            "F2K: pool-smoke: a table made for the stack: yes",
            "F2K: pool-smoke: every directory holds the stack's table: yes",
            "F2K: pool-smoke: a directory made before the table runs the stack's pages: yes",
            "F2K: pool-smoke: stack released, table kept, slots fenced below 568: yes",
            "F2K: pool-smoke: a thread's stack at slot 568 made 1 table(s), 0 directories live",
            "F2K: pool-smoke: a thread's stack at slot 682 made 1 table(s), 1 directories live",
            "F2K: image loaded",
            "F2K: entering ring 3",
            *EXITED_CLEAN,
        ),
    ),
    # IDE driver: the disk-smoke diagnostic boot drives the IRQ14 read path end to end —
    # IDENTIFY, the MBR, the volume boot sector, and the first fixture's sector — then the default
    # image exits 0: coexistence, not just the diagnostic. The disk build copies
    # tests/core/hello/hello.exe into the volume first, so the fixture's bytes land on cluster 3 (LBA
    # 4067; see the disk target in the Makefile); the expected checksums are the offline CRC-32s of
    # its first 512 and 4096 bytes, and none of the interrupts is unsolicited. The reads go through
    # the block layer: the disk and the one partition the boot-time scan registers from its MBR, the
    # volume read as that partition's own sectors. The boot also mounts that partition as a FAT32
    # volume; the diagnostic reports the mount state (in disk LBAs) and two FAT entries from one FAT
    # sector — the second lookup is a cache hit. The diagnostic then finds HELLO.EXE by name in the
    # root directory and reads it through its cluster chain; the CRC-32 pinned for it is the offline
    # checksum of tests/core/hello/hello.exe whole. The controller's bus master moves every read by
    # DMA, one interrupt per command, once bring-up has set the drive's DMA mode. 14 interrupts:
    # IDENTIFY, SET MULTIPLE MODE, SET FEATURES (the DMA mode), the scan's MBR read, the mount's
    # boot-sector read, the smoke's MBR and VBR reads, the FAT sector, the single-sector file read,
    # the 8-sector run, the root directory's sector, and HELLO.EXE's 56 clusters — consecutive on the
    # disk, one run, one command (its FAT sector is already cached) — plus the boot wiring's two
    # (S8, deliberate): the loaded driver's mount read of the boot sector through the handed-over
    # partition, and the proof's lookup read through the loaded volume's own empty caches. The
    # image itself arrives as the fastfat.sys module (boot/limine.conf), costing no disk read; a boot
    # that reads /fastfat.sys from the volume instead (the kernel path) adds two commands.
    Case(
        name="disk-smoke",
        description="the IDE diagnostic boot reads the MBR, the volume boot sector, and the first fixture's sectors through the block layer and IRQ14, then the default image exits 0 (Limine disk path)",
        image="disk",
        kernel_options="testhook=disk-smoke",
        ordered=True,
        expects=(
            "F2K Booted Successfully",
            "F2K: ide: primary master: LBA28, 131072 sectors",
            "F2K: disk-smoke: drive detected (LBA supported, 131072 sectors)",
            "F2K: disk-smoke: block devices: 0 = ATA disk (131072 sectors of 512 bytes), 1 = partition 0 of device 0 (129024 sectors)",
            "F2K: disk-smoke: MBR ok (signature 0xAA55, partition 0 type 0x0C at LBA 2048, 129024 sectors)",
            "F2K: disk-smoke: volume boot sector ok (signature 0xAA55, 512 bytes/sector, 1 sector/cluster, 32 reserved, 2 FATs, 993 sectors/FAT, root cluster 2, data region at LBA 4066)",
            "F2K: disk-smoke: mount ok (127006 clusters, FAT at LBA 2080, data at LBA 4066, root cluster 2)",
            "F2K: disk-smoke: FAT cluster 3 -> 4",
            "F2K: disk-smoke: FAT cluster 2 -> end of chain",
            f"F2K: disk-smoke: HELLO.EXE: {HELLO_SIZE} bytes, first cluster 3",
            f"F2K: disk-smoke: HELLO.EXE via chain: CRC-32 {HELLO_CRC}",
            f"F2K: disk-smoke: LBA 4067 CRC-32 {HELLO_LBA_CRC}",
            f"F2K: disk-smoke: LBA 4067+8 CRC-32 {HELLO_LBA8_CRC}",
            "F2K: disk-smoke: IRQ14 serviced 14 interrupts (0 unsolicited), interrupt audit: ok",
            "F2K: image loaded",
            "F2K: entering ring 3",
            "F2K: user process exited normally (exit code=0)",
        ),
    ),
    # Memory past the old 256 MiB ceiling: the frame database is sized from the memory map, one
    # entry per frame up to the highest usable one, and the system information reports the
    # machine's pages. The GlobalMemoryStatus and performance-class blocks of the memory and
    # vmdemand fixtures run on it: the commit limit (RAM plus the 8 MiB paging file) and what remains
    # of it come back whole in MEMORYSTATUS's DWORDs, the load in range. The frame counts are
    # QEMU's i440FX map: RAM up to the firmware's last 128 KiB, conventional memory below 640 KiB.
    Case(
        name="memory-512m",
        description="a 512 MiB boot sizes the frame database for all of it and GlobalMemoryStatus and the performance class answer for it",
        image="kernel",
        storage="ide",
        memory="512M",
        cmdline=" ;; ".join(MEMORY_PROGRAMS),
        ordered=True,
        expects=(
            *BOOTED[:1],
            "F2K: frame database: 131040 frames for 130942 physical pages (511 MiB)",
            *BOOTED[1:],
            "F2K: paging file: 2048 pages (8 MiB), commit limit 132990 pages",
            *MEMORY_SYSINFO,
        ),
    ),
    # Near 4 GiB: -m 4G puts 3 GiB below the PCI hole and the last gigabyte past 4 GiB, which a
    # 32-bit physical address cannot reach and the boot leaves out. The pages and the commit limit
    # pass the signed 2 GiB mark. One boot, so the suite holds at most one 4 GiB guest at a time.
    Case(
        name="memory-4g",
        description="a 4 GiB boot sizes the frame database for the 3 GiB below the PCI hole, leaves the memory past 4 GiB out, and GlobalMemoryStatus and the performance class answer for it",
        image="kernel",
        storage="ide",
        memory="4G",
        cmdline=" ;; ".join(MEMORY_PROGRAMS),
        ordered=True,
        timeout=20.0,
        expects=(
            *BOOTED[:1],
            "F2K: frame database: 786400 frames for 786302 physical pages (3071 MiB)",
            *BOOTED[1:],
            "F2K: paging file: 2048 pages (8 MiB), commit limit 788350 pages",
            *MEMORY_SYSINFO,
        ),
    ),
    # Interrupt nesting: a disk interrupt held behind the keyboard's in service, let in by the
    # keyboard's end. The diagnostic holds the keyboard's line at the controller and asks for a
    # key, which the case presses; with interrupts masked the disk then completes a command
    # (CHECK POWER MODE, nothing armed for it: one unsolicited interrupt), and both are let in at
    # once. The disk's must be claimed after the keyboard's has lowered: claimed between the
    # keyboard's acknowledgment and its lower, on top of the keyboard's level, its raise goes
    # below the current level — the panic a `dir` hit when a key's release came in during its
    # disk reads. The IDE disk: the diagnostic drives the drive's interrupt.
    Case(
        name="nest-smoke",
        description="a disk interrupt held behind the keyboard's is claimed after the keyboard's claim has ended, both served and the interrupt audit clean, then the default image exits 0",
        image="kernel",
        storage="ide",
        # The 8259's in-service nesting: the standard PC's, whatever personality the run boots.
        kernel_options="hal=standard testhook=nest-smoke",
        ordered=True,
        press_on="F2K: nest-smoke: keyboard line held at the controller; press a key",
        expects=(
            "F2K: nest-smoke: keyboard line held at the controller; press a key",
            "F2K: nest-smoke: keyboard and disk interrupts pending together",
            "F2K: nest-smoke: both served, the disk's after the keyboard's; interrupt audit: ok",
            "F2K: entering ring 3",
            *EXITED_CLEAN,
        ),
    ),
    # Boot-time selection (kernel/src/boot/subsys.rs): `subsys=` on the kernel command line names
    # the subsystems beyond the base profile; the boot starts those, what they depend on and every
    # Boot row, and reports the set. The base profile alone runs a console program from the RAM
    # disk, with no PCI scan, IDE disk, keyboard or win32k.
    Case(
        name="subsys-base",
        description="the base profile alone (subsys= naming nothing) starts the fourteen Boot rows, reports them, and runs a console program clean",
        image="kernel",
        storage="ram",
        cmdline="hello.exe",
        kernel_options="subsys=",
        ordered=True,
        expects=(
            *BOOTED,
            f"F2K: subsystems: {','.join(BASE_PROFILE)} ({len(BASE_PROFILE)} of 20)",
            "F2K: image loaded",
            "F2K: entering ring 3",
            "Hello, world!",
            *EXITED_CLEAN,
        ),
        forbids=("F2K: pci:", "F2K: dev:", "F2K: ide:", "F2K: kbd:"),
    ),
    Case(
        name="subsys-ide",
        description="subsys=ide starts the IDE disk and the PCI scan it depends on beside the base profile, not the device tree, the keyboard or win32k",
        image="kernel",
        storage="ram",
        cmdline="hello.exe",
        kernel_options="subsys=ide",
        ordered=True,
        expects=(
            *BOOTED,
            "F2K: pci: 5 devices",
            "F2K: ide: no disk on the primary master",
            "F2K: subsystems: com1,cpu,memory,console,registry,quantum,io,interrupts,scheduler,pci,ramdisk,ide,block,bootvol,pagingfile,ntdll (16 of 20)",
            "Hello, world!",
            *EXITED_CLEAN,
        ),
        forbids=("F2K: dev:",),
    ),
    # Win32k's window station and fonts are Demand rows: a boot that selects them (here
    # subsys=gui) starts them at the first win32k service, inside the program, and says so;
    # the teardown audit counts the fonts' frames, taken after its baseline, as the boot's.
    Case(
        name="subsys-demand",
        description="subsys=gui leaves win32k's window station and fonts for the first win32k service, which starts them (a COM1 line) inside the GUI program, which then runs clean",
        image="kernel",
        storage="ram",
        cmdline="CORPUS\\hellogui.exe",
        kernel_options="subsys=gui",
        ordered=True,
        expects=(
            *BOOTED,
            f"F2K: subsystems: {','.join(BASE_PROFILE)} ({len(BASE_PROFILE)} of 20), on demand: winsta,fonts",
            "F2K: entering ring 3",
            f"F2K: subsystems started on demand: winsta,fonts ({len(BASE_PROFILE) + 2} of 20)",
            *EXITED_CLEAN,
        ),
        forbids=("refused",),
    ),
    # A program's win32k service on a boot without win32k: refused with
    # STATUS_INVALID_SYSTEM_SERVICE (Windows 2000's answer when win32k is not loaded), the first
    # refusal reported on COM1; user32's attach fails and the process ends, never served against a
    # window station that was not made.
    Case(
        name="subsys-unstarted",
        description="a GUI program on the base profile: its first win32k service is refused loudly (a COM1 line, STATUS_INVALID_SYSTEM_SERVICE), and the boot carries on to the program's end",
        image="kernel",
        storage="ram",
        cmdline="CORPUS\\winsta.exe handles",
        kernel_options="subsys=",
        ordered=True,
        expects=(
            "F2K: entering ring 3",
            "re:^F2K: win32k service 0x1[0-9a-f]{3} refused: subsystem winsta,fonts not started \\(subsys=\\), STATUS_INVALID_SYSTEM_SERVICE$",
            "F2K: teardown audit: frame database ok",
        ),
    ),
)

assert len({case.name for case in CASES}) == len(CASES), "case names are unique"


class KeyPress:
    """A boot's `during` hook: once `line` appears on COM1, press a key through the monitor."""

    def __init__(self, line: str) -> None:
        self.line = line
        self.pressed = False

    def __call__(self, socket, log: str) -> None:
        if not self.pressed and self.line in log:
            self.pressed = True
            f2kboot.qmp_command(socket, [f2kboot.sendkey("a")])


def case_needs(case: Case) -> frozenset[str]:
    """The subsystems a case's boot starts: its `needs`, else its command line's programs'
    (`f2kboot.command_needs`), and the keyboard a `press_on` case presses."""
    if case.needs is None:
        needs = f2kboot.command_needs(case.cmdline)
    else:
        needs = f2kboot.subsystem_names(case.needs, case.name)
    return needs | {"keyboard"} if case.press_on else needs


def case_storage(case: Case) -> str:
    """The storage a case's boot reads its disk by: its declaration, else the run's (F2K_STORAGE,
    `f2kboot.run_storage`), except a Limine boot's, which always reads the IDE disk (`f2kboot.boot`)."""
    if case.image != "kernel":
        return "ide"
    return case.storage or f2kboot.run_storage()


def storage_aware_expectations(case: Case) -> tuple[list[str], list[str]]:
    """The case's `expects` and `contiguous`, adjusted for the storage its boot reads its disk
    by. Two things depend on it: the PCI enumeration the pci-enumeration cases pin (a boot that
    reads its disk by "usb" or "xhci" attaches the image through a USB controller — a
    piix3-usb-uhci, a qemu-xhci — which the scan reports as a sixth function), and the
    shutdown's disk-cache line the session cases pin (the boot volume is then the key's
    partition, and its mass-storage LUN takes no cache flush, where a RAM or IDE disk's is
    flushed)."""
    storage = case_storage(case)
    expects = list(case.expects)
    contiguous = list(case.contiguous)
    if contiguous == list(PCI_ENUMERATION):
        enumeration = {
            "usb": PCI_ENUMERATION_USB,
            "xhci": PCI_ENUMERATION_XHCI,
        }.get(storage, PCI_ENUMERATION)
        first = expects.index(PCI_ENUMERATION[0])
        expects[first:first + len(PCI_ENUMERATION)] = list(enumeration)
        contiguous = list(enumeration)
    if storage in ("usb", "xhci"):
        # The boot volume is the key's partition: its LUN reports no cache flush support.
        expects = [USB_NO_CACHE_FLUSH if line == DISK_CACHE_FLUSHED else line for line in expects]
        contiguous = [
            USB_NO_CACHE_FLUSH if line == DISK_CACHE_FLUSHED else line for line in contiguous
        ]
    return expects, contiguous


@pytest.mark.parametrize(
    "case",
    [pytest.param(case, id=case.name, marks=getattr(pytest.mark, case.image)) for case in CASES],
)
def test_kernel(case, builder, log_path, boot_timeout, write_profile):
    """The case's description, as the case states it."""
    build = builder(list(case.features))
    expects, contiguous = storage_aware_expectations(case)
    expectation = f2kboot.Expectation(
        expects=expects,
        ordered=case.ordered,
        contiguous=contiguous,
        forbids=list(DEFAULT_FORBIDS + case.forbids),
    )
    log, stopped = f2kboot.boot(
        build,
        image=case.image,
        cmdline=case.cmdline,
        kernel_options=case.kernel_options,
        log_path=log_path,
        timeout=boot_timeout(case.timeout),
        done=lambda log: expectation.check(log)[0] != "pending",
        during=KeyPress(case.press_on) if case.press_on else None,
        needs=case_needs(case),
        storage=case.storage,
        **({"memory": case.memory} if case.memory is not None else {}),
    )
    write_profile(log, build)
    status, detail = expectation.check(log)
    if status == "pass":
        return
    if status == "forbidden":
        why = f"forbidden output appeared on COM1: {detail!r}"
    elif stopped == "exited":
        why = f"QEMU exited before the expected output appeared ({detail})"
    else:
        why = f"expected output not found within the timeout ({detail})"
    pytest.fail(f"{case.description}\n{why}\n{f2kboot.failure_context(log_path, log)}", pytrace=False)
