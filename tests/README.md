# F2K Test Corpus

C programs compiled on a real Windows 2000 machine with the era's toolchain (MSVC 6).
They are the compatibility baseline: every test is a real PE32 executable whose imports and behavior are dictated by that environment, not by what F2K happens to implement.

## Layout

The tests are grouped by the DLL they exercise, one directory per group:

```text
tests/
├── core/       # the kernel's own boots and the console/shell/input/screen tests, and the fixtures
│               # exit0, ret0, hello and bare
├── screens/    # F2K's own GUI test programs, one directory each: the program's crate, its test and
│               # its committed baseline screenshots
├── kernel32/   # runtime, memory, threads, sync, sched, files, fswrite, dll, dllmain, msgtable,
│               # console, spawn, pipe, newcon, screen, lineedit, ctrl, lstr, utility, toolhelp,
│               # batspawn, shutparm, profile, threx, vmedge, vmdemand, startup, lcid, ntquery, manyproc,
│               # manythrd, manyhndl, locale, atom, resource, fscache, knowndll, csrinfo
├── user32/     # hellogui, winsta, guiclass, guiwin, guigeo, guimsg, guipaint, guidisp, exitwin,
│               # endsess, dialog, wndlong, wintext, focus, controls, menus, accel, coords,
│               # keyinput, mousein, mousemnu, ncmouse, clipbrd, wsprintf, rects, chars, props,
│               # wintree, scroll, caret, editctl, edmouse, manywin, desktops, keymap, shell,
│               # dialog2, winmisc, icons, listbox, combobox, cursor, msgwait, timers, hooks,
│               # drawhelp, redraw, movepnt, focus2
├── gdi32/      # guidc, gditext, ttfont, bitmaps, mapmode, shapes, regions, manygdi, txlayout,
│               # curves, fills, dcstate, palette, bitmaps2
├── advapi32/   # registry, token
├── ntdll/      # sminfo: the session manager and the system it builds, seen from user mode
├── ntoskrnl/   # kernel-mode fixtures over ntoskrnl.exe's exports: drvload, mmio
├── hal/        # kernel-mode fixtures over hal.dll's exports: halvec, halbus, irql, dmabuf, timing
├── crt/        # msvcrt.dll's (built with /MD): hellomd, crt, seh, fd, wide, process, strings,
│               # msvcrt, cxxeh, wmain
├── cmd/        # script fixtures, run by cmd.exe: bat*; HAND-CAPTURES.md, the interactive checks
├── harness/    # checks of the tests and the repository themselves (no QEMU)
└── common/     # f2kt.h, srcsum.c, stamp.bat shared by the fixtures' sources; f2kd.h, f2kdhost.h
                # and f2kdproto.h, the kernel-mode fixtures' driver and companion sides
```

The fixtures that call ntdll directly (`memory`, `files`, `spawn`, `pipe`) reach its exports through `GetProcAddress`, declaring the structures they need themselves, and sit in the group of the DLL whose behaviour they observe; `ntdll/` holds the fixtures that observe no DLL's own behaviour but the native system's (`sminfo`).
msvcrt's group is `crt/`: a `tests/msvcrt/` directory would shadow Python's `msvcrt` module, which `subprocess` imports to detect Windows.
Inside its group, each test has its own directory, named after the test:

```text
tests/<dll>/<name>/
├── <name>.c        # the source, built on the real Windows 2000 machine (<name>.cpp for C++)
├── <name>.exe      # the compiled fixture (committed; it is the point)
├── *.dll           # companion DLLs the program loads, if any (committed, built beside it
│                   # from their checked-in source and .def)
├── <name>sys.c     # a kernel-mode fixture's driver source (hal/, ntoskrnl/)
├── <name>.sys      # its driver, built from it with the Windows 2000 DDK (committed)
├── <other>.exe     # companion programs the program starts, if any (committed)
├── build.bat       # the fixture's real-machine build script (tests\build.bat discovers and calls it)
├── capture.bat     # its real-machine capture script, where the default capture does not fit, if any
├── fixture.toml    # the declaration: kind, description, and how its capture compares
├── output.txt      # the real-machine capture, where there is one
├── overrides.txt   # blocks the capture script cannot take (an interactive console...), if any
├── test_<name>.py  # sectioned fixtures: binds the fixture's tests (f2kboot.corpus_test)
└── imports.txt     # verified facts from the binary, where relevant
```

Build intermediates (`.obj` etc.) are ignored, not committed.
A fixture's name is unique across the groups: the disk carries every program in one directory, and the declarations, pins and results name a fixture by its name alone (`f2kboot.fixture_directory` refuses a name two groups declare).
The pytest side sits beside the groups: `conftest.py` and `f2kboot.py` (building, booting, comparing), and the kernel's own boots in `core/kernel/test_kernel.py` and `core/test_limine.py`.

## Sectioned fixtures

The sectioned fixtures cover the public API by area rather than one smoke path each.
Each is a list of named sections: `<fixture> <section>` runs one section, and the suite runs every section as its own process; with no argument a fixture runs all its sections except the named-only ones (those that end the process, or whose output depends on an interactive console).

What a fixture covers is its `fixture.toml`'s `description` (and its source's section names); this file does not repeat them.
They follow one set of conventions, from `common/f2kt.h`:

- **Observe, don't assert.**
  A line prints what a call returned (`ret=0 err=288`); the real-machine capture is the expectation, and where F2K disagrees, F2K is wrong.
  Nothing machine-specific is printed: no addresses, handle values, thread ids, absolute paths or raw timings (timing-shaped facts print as a verdict against a band).
- **The last error is armed with a sentinel** before the call under observation and printed through `leif(failed)` only when the call failed (`failed` is its failure test, e.g. `h == NULL` or `r == 0`): the error number, or `-` when the sentinel survived - a call that fails without setting it still prints `-`.
  A successful call prints `-` (what it left there is machine junk), so the captures pin which failing calls set the error.
- **One line, one `WriteFile`.**
  Output never interleaves across threads and does not depend on CRT stdio buffering, so a redirected capture matches the console.
- **The A and W forms both run.**
  A section observing an A function calls its W twin on the same inputs right after; a wide string prints through `ws()`/`wsn()` (a unit below 0x100 as its byte, any other as `<U+XXXX>`), which call no API.
- **Critical paths are covered even where F2K has nothing yet**: a fixture importing an export F2K lacks fails to load until the export lands, which is the point - the fixtures lead the kernel.

The kernel-mode fixtures (ntoskrnl, hal) ground the kernel's driver layer: each is a driver `<name>.sys` plus its companion program `<name>.exe`, a sectioned fixture like any other, whose sections load the driver without the service control manager (a service key under `HKLM\SYSTEM\CurrentControlSet\Services`, `SeLoadDriverPrivilege`, ntdll's `NtLoadDriver` through `GetProcAddress`), send it a buffered `DeviceIoControl` naming the section, print the driver's lines, then unload and delete the key.
They follow the same conventions in kernel mode: every call within its documented preconditions, everything changed restored, every loop and wait bounded, no interrupt ever connected.
The capture needs an administrator's account, so `capture.bat` takes the groups last.
Capture `files`, `fswrite` and `fscache` from a local FAT32 volume: F2K's boot volume is FAT32, and file-system details differ elsewhere.

### Capturing

After `build.bat`, run `capture.bat` on the real machine: with no arguments it runs every fixture that owns a capture, the groups in a fixed order with the kernel-mode groups (ntoskrnl, hal) last; each fixture's `output.txt` is written as blocks of `>>> <command line>`, the output, and `<<< exit code=N` (ERRORLEVEL, signed), after a header of the OS build (`ver`) and the binary's source stamp (`<fixture>.exe --source`) - nothing machine- or date-specific, so recapturing gives the same file.
Each fixture owns its capture: one with a `capture.bat` beside its program is captured by that script (the special ones); every other fixture is captured by `capture.bat`'s default: its sections if its program lists them (`<name>.exe --list`, for the fixtures built on `common/f2kt.h`), or its one script block if it is a cmd fixture (`<name>.cmd`, run by a cmd.exe of its own).
The smoke fixtures (`exit0`, `ret0`, `hello`) and the hand-captured `hellogui` are not captured.
Both scripts take arguments to run only some: a fixture's name (`capture.bat dll`, found in any group) or a group's name (`capture.bat cmd`); an unknown name fails with "no such fixture or group".

`build.bat` builds `common/srcsum.exe` first if it is missing, and each fixture's `build.bat` calls `common/stamp.bat` to stamp its binary with the CRC-32 of its sources and `f2kt.h` (`<fixture>.exe --source` prints it); `harness/test_repository.py` checks the stamp against the checked-in source, so a stale binary shows.
Binaries built before the stamp existed skip that check; once `build.bat` has rebuilt them all, set `REQUIRE_SOURCE_STAMPS = True` in `harness/test_repository.py`.

A block the script cannot take goes in the fixture's `overrides.txt` (same format): `runtime console` needs an interactive console, and `sched yield`'s `Sleep(10) does: yes` is the real-hardware answer the VirtualBox capture VM cannot give.
The suite merges it over `output.txt` (a block replaces the captured block with the same command line, or comes after them), so a recapture never drops it.

### Running against F2K

The first of a fixture's tests to run boots the batch, the others read its log; a run of one block (`uv run pytest tests/kernel32/runtime -k crt`) boots that block alone.
If the boot stops early, the block it stopped in fails with the reason and every later block fails as not run.
Each block keeps its `timeout`.

The fixture's declaration, `fixture.toml`, states what its comparison allows:

- `gate = true` once F2K passes every block; `[pending]` for the blocks still on the work list, each with its reason - both run as strict expected failures (a block that starts passing fails the run; `--runxfail` shows the first differing line); `[unstable]` for a block F2K matches only some of the time (a non-strict expected failure, never a way to accept a wrong answer); `[skip]` for blocks that must never run on F2K (a call the real machine refuses but F2K would carry out), each reported as skipped, never compared; `[retake]` for a capture to be retaken.
- `[masks]` for the few capture lines that carry machine-specific values (per section, `"virtual" = [...]`: each `*` one value, each `**` any text, only in that section's block).
- `[pins]` for the exports each section pins (`event = ["kernel32.CreateEventA"]`, `"*"` for every block: what the C runtime's startup calls); `scripts/compat.py` reports each export's coverage from them.
- `separate` names sections that boot each on its own beside the fixture's one batch (a section that waits out long timeouts runs in parallel instead of holding the boot up), with `[section_memory]` giving such a boot its own guest memory.
- `system_programs` names F2K's own programs the fixture's boot needs in `\WINNT\system32` (the base disk leaves them out), `data_files` files of the fixture's directory its program reads beside it, `system_fonts = true` the system's fonts in `\WINNT\Fonts`: each makes the batch boot a copy of the disk with them added.
- `boot_under` names one program the boot runs first, wrapping each block command under it (FiSH sets the graphics mode before the block's program runs, which `hellogui` and `guidc` need).
- `storage = "ide"` boots the fixture's batch from the IDE disk; `needs` names kernel subsystems the boot starts beside the base profile (default: what the fixture's programs import), `[keys]` the keys an interactive block needs pressed through QMP (per section, steps of what to wait for - an output line or the screen's last line - and what to press or hold), `mouse = true` keeps the PS/2 mouse.
- A `[pending]`, `[unstable]`, `[skip]`, `[masks]`, `[pins]`, `[keys]` or `separate` section with no captured block is an error, as is a mask that matches none of its block's lines; a section both pending and skipped is an error.
- A sectioned fixture may be declared ahead of its real-machine files (`<name>.exe` and `output.txt`, both absent): it is then one skipped test, the disk build leaves it out, and `harness/test_repository.py` refuses a fixture holding only one of them.

The fixture's companion DLLs and programs go into `\CORPUS` beside its program by their uppercase 8.3 names (checked distinct across the fixtures), as they sit beside it on the real machine.
Every corpus boot goes through QEMU's Multiboot loader (`-kernel`, the command line by `-append`), reading its disk from guest memory (the image a Multiboot module `f2k-disk`, the kernel's RAM disk, 256M), except `core/test_limine.py`'s, which boot from the disk through Limine.
The IDE disk (a QEMU snapshot) stays with the boots that test it: the kernel cases declaring `storage="ide"`, every Limine boot, every kept disk, and a fixture declaring it; `F2K_STORAGE=ide` boots every test that declares no storage from it, as every boot did before the RAM disk.
`F2K_STORAGE=usb` boots every test that declares no storage with the disk attached through a `piix3-usb-uhci` + `usb-storage` device, `F2K_STORAGE=xhci` through a `qemu-xhci` + `usb-storage` device — the firmware serves the key as an INT 13h drive — while the boot loader still hands the kernel the image as the `f2k-disk` module; the kernel's own USB stack enumerates the key's mass-storage LUN (its UHCI driver for `usb`, its xHCI driver for `xhci`) and mounts the key's partition as the boot volume; the guest memory stays `RAM_MEMORY`.
`--full-system` (or `F2K_FULL_SYSTEM=1`) boots every test with every subsystem as a drift guard, whose results must equal the narrowed run's.
Every boot's COM1 log stays under `target/qemu/logs/`, a batch's named after its fixture.

A screen test's program (`screens/<program>/`, a crate of the userland workspace) is booted added to a copy of the disk, driven through QMP where it takes input, and its screen dumps (`target/qemu/screens/<test>/<name>.png`) are compared pixel for pixel with its committed baselines (`screens/<program>/<name>.png`, `core/screens/hello.png` for `core/test_textscreen.py`): a changed or missing baseline is rewritten in the canonical encoding with a diff image beside it and the test fails naming the file; committing the rewritten file accepts it (`--update-screens` rewrites them all), and `harness/test_harness.py` checks every baseline is canonical.
F2K's own screens are for the owner to look at, never compared with Windows 2000.

### Tracing a slow block

`--perf-trace` builds the kernel with its `perf-trace` cargo feature and turns each boot's COM1 log into a performance profile beside it (`target/qemu/profiles/<test id>.json`, loadable at profiler.firefox.com), via `scripts/perf_profile.py`.
The sampling rate is `SAMPLES_PER_TICK` in kernel/src/perf.rs; above the default 1 the tick-exact pins hold only at 1, so a profiling build is for inspection, not verification.

## Script fixtures

A script fixture, `cmd/<name>/`, is a batch script `<name>.cmd` (CRLF) whose output under Windows 2000's own cmd.exe is the expectation for F2K's cmd.exe.
It holds the script, `fixture.toml` (`kind = "script"`, one block, so `masks` is a list and `pending` a string), `test_<name>.py`, and once captured `output.txt`; nothing is built.
Its capture is one block, `>>> cmd /c <name>.cmd`, taken by `capture.bat` with a cmd.exe of its own from the fixture's directory (refused unless command extensions are on, Windows 2000's default).
On F2K the block's boot attaches a copy of the disk with F2K's cmd.exe in `\WINNT\system32` and in `\CORPUS` and the script in `\CORPUS`, and runs `CORPUS\cmd /c <name>.cmd`.
A script may run `spawnkid.exe` and `pipekid.exe` (copied beside it for the capture); it writes any other batch files it needs itself, named after it, and deletes its files at its start and end.
A script prints nothing machine-specific where it can, and its name is no internal command's (cmd.exe reads `echo.cmd` as `echo` followed by `.cmd`).
A script fixture without its capture is awaited (one skipped test); one declared ahead of its capture whose F2K run should show its gap holds a one-line placeholder block instead, pending until the capture replaces it.
What no script can capture (the interactive prompt, Ctrl+C and Ctrl+Break, a case that would open a window) is a checklist done by hand on the real machine, `cmd/HAND-CAPTURES.md`.

## Legacy fixtures

The single-path smokes predate the sectioned fixtures; each one's scenario reappears in a sectioned fixture (named in the fixture's `description`), and they retire once the suite passes those blocks in their place (`tests/core/test_limine.py` names each successor).
`exit0` (the one-import boot smoke), `ret0` (the CRT startup smoke) and `hello` (the console smoke, the pinned import trace, and the disk-smoke checksum file) stay, as `fixture.toml` of kind `smoke` (no capture) checked by the kernel cases in `core/kernel/test_kernel.py`.

## Building

Run `build.bat` from a command prompt that has the MSVC 6 compiler on PATH (the VS command prompt sets this up, e.g. via `vcvars32.bat`).
Each fixture owns its build script, `<dll>\<name>\build.bat`, which builds inside its own directory; expected exit code 0 means pass.
`tests\build.bat` discovers them: with no arguments it builds every fixture that owns one, group by group, and with arguments only those named (a fixture's name, found in any group, or a group's name), stopping at the first failure; run one fixture's `build.bat` directly to build just it.
The kernel-mode fixtures' drivers need the Windows 2000 DDK as well: run from its free build environment (its command prompt sets `BASEDIR`); the fixture's `build.bat` holds the compiler and linker lines, and a full build outside that environment skips them, saying so.

## How F2K consumes these

F2K loads every fixture from its boot disk: the disk build copies the single-path fixtures into the FAT32 volume's root by their 8.3 names (`DISK_FIXTURES` in the Makefile; the root's one cluster is full) and the sectioned fixtures into `\CORPUS`, and the kernel reads the selected program off the volume by path before loading it.
The disk's system directory, `\WINNT\system32`, holds the system DLLs the userland workspace builds; ntdll loads every program's DLLs from the volume.

A boot chooses its programs by command line: the text after `--` on the kernel command line, `<program> [arguments]` several separated by ` ;; `, run one after another, each its own process; a command line's first token is the image's root-relative volume path; without a command line the kernel runs `exit0`.
Each process's start and end are announced on COM1 (`F2K: process 1 of 6: exit0`, the observed exit code, then the teardown audit; a child ends with its own line), and a block ends when its whole process tree has ended, so a child's output captured inside its parent's block is judged with it; the harness never takes an end line as a program's output.
A kernel case can pass the kernel its own options before `--` (`redirected`, `end-session=`, `session-wait=`, `bootlog`, `nomouse`, `subsys=`; see `kernel/src/boot/`).
Host unit tests still read the checked-in `.exe` files directly (`include_bytes!`, test builds only).
