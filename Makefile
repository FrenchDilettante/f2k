# F2K Makefile
# Windows 2000-compatible OS in Rust

# Architecture
ARCH ?= x86
TARGET ?= x86-f2k
# Host triple for unit tests: .cargo/config.toml defaults cargo to the
# kernel target, so host tests (run-tests) override it back to the host
# (detected from the toolchain; override on the command line if needed).
RUST_HOST_TARGET ?= $(shell rustc -vV | sed -n 's/^host: //p')
# Build options (target spec, build-std, linker) live in .cargo/config.toml,
# so cargo and rust-analyzer use the same settings as make.
# The cargo profile the kernel builds with: release (the default), checked (release with the
# debug assertions and overflow checks on), or dev (unoptimized; its image no longer fits the
# 16 MiB kernel image window on x86_64 hosts). Each builds in its own directory (dev's is debug/).
# The on-target suite boots its own default profile, TEST_PROFILE below.
KERNEL_PROFILE ?= release
PROFILE_DIR = $(if $(filter dev,$(KERNEL_PROFILE)),debug,$(KERNEL_PROFILE))
OUT_DIR = $(BUILD_DIR)/$(TARGET)/$(PROFILE_DIR)
# What the loaders boot: the boot loader (kernel/loader), a Multiboot ELF carrying the kernel's
# image and naming its symbols. Beside it lie the kernel's link (ntoskrnl, an ELF with its symbols
# and debugging information) and the PE32 image the loader's build emits from it, ntoskrnl.exe.
KERNEL_ELF ?= $(OUT_DIR)/f2k-kernel
NTOSKRNL_EXE = $(OUT_DIR)/ntoskrnl.exe
# The loadable driver image: fastfat.sys (the PE32 kernel module the drivers/fat32sys build emits
# beside its link), carried by the disk as the fastfat.sys boot module.
FAT32SYS = $(OUT_DIR)/fastfat.sys
# Cargo features for kernel builds (comma-separated, no spaces). The
# on-target suite passes them per case; manual builds accept them too
# (e.g. `make disk CARGO_FEATURES=run-ret0`).
CARGO_FEATURES ?=
# The debug port: DEBUGPORT=1 builds the kernel and its boot loader with their `debugport` cargo
# feature, COM1 as the port a kernel debugger sits on (Windows 2000's /DEBUGPORT=COM1), where the
# kernel's log lines and the console's output copy go; DEBUGPORT=0 builds them with no UART code at
# all, as a free build's KdPrint. Outside QEMU, COM1 is never used: real machines have no COM port.
#   On, for QEMU: kernel, disk, cmd-disk and run, and the on-target suite (test, check-all), whose
#   harness passes DEBUGPORT=1 itself. `make disk` is also the only disk image there is today, so
#   it stays on; an image of it for a real machine is made with `make disk DEBUGPORT=0`.
#   Off, for machines other than QEMU: vbox-image (VirtualBox), and the USB-key image to come.
# Recorded in the build stamps (debugport=), so a build without the port is never booted by the
# suite. The perf-trace feature turns the port on too: its dump is the port's.
DEBUGPORT ?= 1
# The test hooks: TEST_HOOKS=1 builds the kernel with its `test-hooks` cargo feature, the diagnostic
# boots the on-target suite runs (the fault tests, the smoke diagnostics, the stop screen's test
# stops), each inert unless the kernel command line names it (`testhook=<name>`, `stoptest=<kind>`;
# kernel/src/boot/testhook.rs), so one build serves them all. On for every profile but release (the
# suite's checked, dev); off for release, the image for real machines. The suite passes TEST_HOOKS=1
# itself. Recorded in the build stamps (testhooks=).
TEST_HOOKS ?= $(if $(filter release,$(KERNEL_PROFILE)),0,1)
comma := ,
empty :=
space := $(empty) $(empty)
KERNEL_FEATURE_LIST = $(CARGO_FEATURES) $(if $(filter 1,$(DEBUGPORT)),debugport) \
                      $(if $(filter 1,$(TEST_HOOKS)),test-hooks)
KERNEL_FEATURES = $(subst $(space),$(comma),$(strip $(KERNEL_FEATURE_LIST)))
FEATURE_FLAGS = $(if $(KERNEL_FEATURES),--features $(KERNEL_FEATURES),)
# The boot loader's (kernel/loader): it reports a refused image on the same port.
LOADER_FEATURE_FLAGS = $(if $(filter 1,$(DEBUGPORT)),--features debugport,)
# The build stamps: what the boot image and the disk image were built with, beside each (the
# suite's --no-build refuses a build whose stamps differ from what a test needs). Removed before a
# build, written once it succeeded.
KERNEL_STAMP = $(KERNEL_ELF).build
DISK_STAMP = $(DISK_IMG).build
BUILD_STAMP = features=$(CARGO_FEATURES)\ndebugport=$(DEBUGPORT)\ntesthooks=$(TEST_HOOKS)\nprofile=$(KERNEL_PROFILE)

# The perf-trace build forces frame pointers for its stack walk. Cargo's RUSTFLAGS replaces the
# target's rustflags in .cargo/config.toml, so the whole set is spelled out here — keep them in
# sync.
KERNEL_RUSTFLAGS = -Z unstable-options -C relocation-model=static -C code-model=kernel \
                   -C link-arg=-nostdlib -C link-arg=-static
ifneq (,$(findstring perf-trace,$(CARGO_FEATURES)))
export RUSTFLAGS := $(KERNEL_RUSTFLAGS) -C force-frame-pointers=yes
endif

# Warnings are not tolerated (owner ruling 2026-12-18): the kernel and userland builds deny
# them, so any compiler warning fails those builds. Cargo's RUSTFLAGS replaces the target's
# rustflags in .cargo/config.toml, so the kernel's whole set is spelled out here with -Dwarnings
# appended — keep it in sync with .cargo/config.toml, as KERNEL_RUSTFLAGS above is. The userland
# target's config sets no rustflags of its own, so its build appends -Dwarnings to whatever
# RUSTFLAGS it already has (the perf-trace export above, if any). The flags go on the build
# invocations themselves, never exported from here: the host test builds (run-tests, cargo test)
# pass no RUSTFLAGS and are unaffected.
DENY_WARNINGS = -Dwarnings
KERNEL_BUILD_RUSTFLAGS = $(KERNEL_RUSTFLAGS) \
                         $(if $(findstring perf-trace,$(CARGO_FEATURES)),-C force-frame-pointers=yes) \
                         $(DENY_WARNINGS)
USERLAND_BUILD_RUSTFLAGS = $(strip $(RUSTFLAGS) $(DENY_WARNINGS))

# Directories
BOOT_DIR ?= boot
KERNEL_DIR ?= kernel
LOADER_DIR ?= kernel/loader
DRIVERS_DIR ?= drivers
BUILD_DIR ?= target
SCRIPTS_DIR ?= scripts
# The cmd disk's Limine entry command line after the kernel's "--": the program's path on the
# volume and its arguments. The entry carries the option `smss` before the "--" (see cmd-disk), so
# the boot runs the session stack to its Initial Command's shell — cmd.exe, the registry seed's —
# and runs no program of this line's own.
CMDLINE ?= WINNT\system32\cmd.exe
# make vbox-image: the files laid over the VirtualBox disk's volume (at their paths in it), and the
# VDI.
VBOX_EXTRAS ?= vbox-image
VBOX_VDI ?= $(BUILD_DIR)/f2k.vdi
EXPORTGEN_DIR ?= tools/exportgen
USERLAND_DIR ?= userland
# The screen tests' programs, each a crate of the userland workspace beside its test and its
# screenshots (tests/screens/<program>/).
SCREENS_DIR ?= tests/screens
# A program's crate directory: userland/<program>, or tests/screens/<program> for a screen test's.
crate_dir = $(firstword $(wildcard $(USERLAND_DIR)/$(1) $(SCREENS_DIR)/$(1)))

# Tools
NASM ?= nasm
DD ?= dd

# QEMU settings: make run's machine is interactive. QEMU's window shows the VGA text screen and
# takes the PS/2 keyboard, and COM1, the kernel's log, goes to the terminal.
QEMU ?= qemu-system-i386
QEMU_FLAGS ?= -m 256M -serial stdio -no-reboot -no-shutdown -net none
# make run-uefi's machine: x86-64 with OVMF, QEMU's edk2 build (Homebrew's qemu ships it), its
# variable store a fresh copy each run. QEMU's `pc` keeps the IDE disk the kernel reads; S3 stays
# on, as on a real machine (tests/f2kboot.py).
QEMU_UEFI ?= qemu-system-x86_64
OVMF_DIR ?= $(abspath $(dir $(shell command -v $(QEMU_UEFI)))../share/qemu)
OVMF_VARS ?= $(OUT_DIR)/f2k-uefi-vars.fd
QEMU_UEFI_FLAGS ?= -machine pc \
	-drive if=pflash,format=raw,readonly=on,file=$(OVMF_DIR)/edk2-x86_64-code.fd \
	-drive if=pflash,format=raw,file=$(OVMF_VARS)

# Disk image settings
DISK_IMG ?= $(OUT_DIR)/f2k-disk.img
# 64MB disk image (131072 * 512 bytes): large enough for a spec-compliant FAT32 partition
DISK_SIZE ?= 131072
# A fixture's directory, tests/<dll>/<name>: the fixtures are grouped by the DLL they exercise, and
# their names are unique across the groups (the disk carries them flat, by name).
fixture_dir = $(patsubst %/fixture.toml,%,$(wildcard tests/*/$(1)/fixture.toml))
# The corpus fixtures the disk carries in its root directory (tests/<dll>/<name>/<name>.exe, stored
# as NAME.EXE), after HELLO.EXE: the boots load their images from the volume by these paths.
DISK_FIXTURES ?= exit0 ret0
# The sectioned fixtures (tests/README.md), in their own directory, \CORPUS, the way each runs from
# its own directory on the real machine: the root keeps its one cluster (the disk-smoke pins it).
# They are the fixtures whose declaration, tests/<dll>/<name>/fixture.toml, says kind "sectioned",
# less those declared ahead of their real-machine build (no <name>.exe yet). Each one's companion
# DLLs, programs and drivers (tests/<dll>/<name>/*.dll, *.exe but its own, and a kernel-mode
# fixture's *.sys) go beside it, as they sit beside the program on the real machine, and the DLLs
# in a subdirectory of its
# (tests/<dll>/<name>/<sub>/*.dll) in that subdirectory.
CORPUS_FIXTURES ?= $(sort $(foreach fixture,$(notdir $(patsubst %/fixture.toml,%,$(shell grep -l '^kind = "sectioned"' tests/*/*/fixture.toml))),$(if $(wildcard $(call fixture_dir,$(fixture))/$(fixture).exe),$(fixture))))
# The system DLLs the userland workspace builds, which the disk carries in its system directory
# (\WINNT\system32, under the kernel's NtSystemRoot).
SYSTEM_DLLS = $(BUILD_DIR)/userland/i686-f2k-pe/release/ntdll.dll \
              $(BUILD_DIR)/userland/i686-f2k-pe/release/kernel32.dll \
              $(BUILD_DIR)/userland/i686-f2k-pe/release/msvcrt.dll \
              $(BUILD_DIR)/userland/i686-f2k-pe/release/advapi32.dll \
              $(BUILD_DIR)/userland/i686-f2k-pe/release/user32.dll \
              $(BUILD_DIR)/userland/i686-f2k-pe/release/gdi32.dll \
              $(BUILD_DIR)/userland/i686-f2k-pe/release/shell32.dll \
              $(BUILD_DIR)/userland/i686-f2k-pe/release/winmm.dll \
              $(BUILD_DIR)/userland/i686-f2k-pe/release/msgina.dll \
              $(BUILD_DIR)/userland/i686-f2k-pe/release/userenv.dll
# F2K's own programs the userland workspace builds (userland/<program>; drawdemo, a screen test's,
# tests/screens/drawdemo), which the disk carries in
# the system directory beside the DLLs. The target names every image it links <name>.dll (the
# DLLs are its binaries too), so `userland` copies each program to its .exe name beside it.
SYSTEM_PROGRAMS = pwd ps shutdown fish drawdemo smss csrss winlogon deskshell
SYSTEM_EXES = $(foreach program,$(SYSTEM_PROGRAMS),$(BUILD_DIR)/userland/i686-f2k-pe/release/$(program).exe)
# The session manager, smss.exe (userland/smss, smss.md): always built, and on the disk unless
# SMSS=0, which makes the minimal image without it. The kernel starts it only under its option
# `smss` (kernel/src/process/smss.rs); a boot without that option never reads it, so the disk the
# tests boot carries it at no cost. The subsystem servers, csrss.exe (userland/csrss) and winlogon.exe
# (userland/winlogon, a stand-in), are always on the disk beside it: the seed's Required list names
# both, so an `smss` boot starts and registers each, and a boot without the option `smss` never loads
# them either, as nothing starts them yet.
SMSS ?= 1
DISK_SYSTEM_EXES = $(if $(filter 0,$(SMSS)),$(filter-out %/smss.exe,$(SYSTEM_EXES)),$(SYSTEM_EXES))
# F2K's command interpreter (userland/cmd), built and copied to its .exe name as the programs are,
# but kept off the disk the tests boot: it goes on its own disk (`cmd-disk`), a copy of that one
# whose boot runs the session stack (`smss` before the `--`) to the Initial Command's shell, the
# disk make run and make vbox-image boot.
CMD_PROGRAM = cmd
CMD_EXE = $(BUILD_DIR)/userland/i686-f2k-pe/release/$(CMD_PROGRAM).exe
# F2K's own test programs (tests/screens/<program>, each beside the test that runs it), built and
# copied to their .exe names as the programs are, but kept off the disk the tests boot: the test
# that needs one boots a copy of that disk with it added (keyshow.exe: test_guikeys.py; fontshow.exe:
# test_tahoma.py, with the font it draws; dlgshow.exe: test_dialogs.py; menushow.exe:
# test_nonclient.py; scrollshow.exe: test_scrollbars.py; nestshow.exe: test_nesting.py;
# shapeshow.exe: test_shapeshow.py; mapshow.exe: test_mapshow.py; textshow.exe: test_textshow.py;
# listboxshow.exe: test_listboxes.py; comboboxshow.exe: test_comboboxes.py; clipshow.exe:
# test_childpaint.py; mapshare.exe: test_mapshare.py; flushkept.exe: core/test_flush_kept.py;
# nativehello.exe and nativeparent.exe, native programs in tests/core/nativehello and
# tests/core/nativeparent: core/test_native.py; smcheck.exe, a native program in tests/core/smcheck:
# core/test_smssboot.py; lpccheck.exe, a native program in tests/core/lpccheck: core/test_lpc.py;
# cursorshow.exe: test_cursorshow.py; moveshow.exe: test_moveshow.py; drawshow.exe:
# test_drawshow.py).
TEST_PROGRAMS = keyshow fontshow dlgshow menushow scrollshow nestshow shapeshow mapshow textshow listboxshow comboboxshow clipshow mapshare flushkept nativehello nativeparent smcheck lpccheck cursorshow moveshow drawshow
TEST_EXES = $(foreach program,$(TEST_PROGRAMS),$(BUILD_DIR)/userland/i686-f2k-pe/release/$(program).exe)
CMD_DISK_IMG ?= $(OUT_DIR)/f2k-cmd-disk.img
# The system's fonts (fonts/README.md), which the cmd disk carries in \WINNT\Fonts.
SYSTEM_FONTS = $(sort $(wildcard fonts/*.ttf))

# Limine bootloader settings
LIMINE_DIR ?= $(BOOT_DIR)/limine
LIMINE_BIN ?= $(LIMINE_DIR)/limine
LIMINE_SYS ?= $(LIMINE_DIR)/limine-bios.sys
# Limine's UEFI loaders: x86-64 firmware runs BOOTX64.EFI, 32-bit firmware BOOTIA32.EFI. Both go in
# the volume's \EFI\BOOT, the removable-media path firmware boots from, beside the BIOS install.
LIMINE_EFI ?= $(LIMINE_DIR)/BOOTX64.EFI $(LIMINE_DIR)/BOOTIA32.EFI
LIMINE_CONF ?= $(BOOT_DIR)/limine.conf

.PHONY: help
help:
	@echo "F2K Build System"
	@echo "================"
	@echo ""
	@echo "Usage: make [target]"
	@echo ""
	@echo "Targets:"
	@echo "  all           - Build everything and create bootable disk"
	@echo "  userland     - Build the system DLLs (ntdll.dll, which the kernel embeds, kernel32.dll,"
	@echo "                 msvcrt.dll, advapi32.dll, user32.dll, gdi32.dll, shell32.dll, winmm.dll, msgina.dll and userenv.dll) and F2K's"
	@echo "                 own programs (pwd.exe, ps.exe, shutdown.exe, fish.exe, drawdemo.exe, smss.exe, csrss.exe, winlogon.exe, deskshell.exe, cmd.exe,"
	@echo "                 keyshow.exe, fontshow.exe, dlgshow.exe, menushow.exe, scrollshow.exe,"
	@echo "                 nestshow.exe, shapeshow.exe, mapshow.exe, textshow.exe, listboxshow.exe,"
	@echo "                 comboboxshow.exe, clipshow.exe, mapshare.exe, flushkept.exe,"
	@echo "                 cursorshow.exe, moveshow.exe, drawshow.exe: the screen tests' programs, in"
	@echo "                 tests/screens/)"
	@echo "  kernel       - Build the kernel (the system DLLs first), its image ntoskrnl.exe, and the"
	@echo "                 boot loader that carries it (f2k-kernel, what the loaders boot)"
	@echo "  drivers      - Build the loadable driver image fastfat.sys (drivers/fat32sys), the disk"
	@echo "                 carries as the fastfat.sys boot module"
	@echo "  test        - Run every on-target QEMU test (kernel boots and the corpus)"
	@echo "  run-tests    - Run host unit tests (cargo test --lib, and the kernel's doc tests)"
	@echo "  compat       - The tests' pins checked against the export specs, the host scenarios run,"
	@echo "                 and the DLL compatibility report written (target/compat/report.html)"
	@echo "  precommit    - The gate before every commit, fastest first: build (disk), check,"
	@echo "                 fmt-check, file-size, dup, run-tests, test"
	@echo "  check-all    - run-tests, then compat, then test"
	@echo "  check        - cargo check + clippy"
	@echo "  file-size    - Fail on a Rust file this branch touched that is over FILE_SIZE_MAX (1000)"
	@echo "  dup          - Copy-paste detection (jscpd, tools/jscpd/): fail on any duplicated block"
	@echo "                 not marked as deliberate in the code"
	@echo "  fixture-syntax - Host syntax check of the corpus fixtures' C/C++ sources (clang"
	@echo "                 -fsyntax-only with a generated stub windows.h; the real build needs"
	@echo "                 the Windows 2000 VM's MSVC 6). Whole suite by default; FILE=<path>"
	@echo "                 checks one source, e.g. FILE=tests/userenv/userenv/userenv.c — use that"
	@echo "                 when only one fixture's C changed; precommit does not run this"
	@echo "  miri         - The kernel's host tests (those MIRI_TESTS names) under Miri, the"
	@echo "                 undefined-behaviour checker (MIRI_TESTS=:: for every test)"
	@echo "  fmt          - Format the Rust sources (rustfmt) and the Markdown files (rumdl)"
	@echo "  fmt-check    - Fail if a Rust source or a Markdown file is not formatted"
	@echo "  disk         - Create Limine-bootable hard disk image (needs mtools), the one the tests boot"
	@echo "  cmd-disk     - The disk with cmd.exe added, booting through the session stack to cmd"
	@echo "  limine       - Download/setup limine bootloader (if needed)"
	@echo "  run          - Boot the cmd disk in a QEMU window: the session stack, then cmd.exe"
	@echo "  run-uefi     - As run, under UEFI firmware (OVMF) on an x86-64 machine: COM1 only, the"
	@echo "                 screen keeps the boot loader's last line"
	@echo "                 (keyboard and screen in the window, COM1 on the terminal)"
	@echo "  vbox-image   - The cmd disk as a VirtualBox VDI, vbox-image/'s files laid over its volume"
	@echo "                 (built without the debug port: DEBUGPORT=0)"
	@echo "  clean        - Clean build artifacts"
	@echo "  clobber      - Remove all build artifacts"
	@echo ""
	@echo "Environment:"
	@echo "  ARCH=x86             - Target architecture (default: x86)"
	@echo "  TARGET=x86-f2k       - Rust target (default: x86-f2k)"
	@echo "  DISK_IMG=...         - Disk image path"
	@echo "  DEBUGPORT=1          - The kernel's debug port, COM1 (QEMU only): 1 (the default) or 0"
	@echo "  TEST_HOOKS=1         - The suite's diagnostic boots in the kernel, inert unless named:"
	@echo "                         1 for every profile but release (the default there: 0)"
	@echo "  SMSS=1               - smss.exe on the disk (1, the default); 0 leaves it out (the minimal image)"
	@echo "  CMDLINE='...'        - The cmd disk's command line after the \"--\" (default: F2K's cmd.exe);"
	@echo "                         the boot runs the session stack to the Initial Command's shell"
	@echo "  KERNEL_PROFILE=release - Kernel cargo profile: release (the default), checked (release, checks on), or dev"
	@echo "  TEST_PROFILE=checked   - Profile make test builds and boots: checked (the default), release, or dev"

.PHONY: all
all: disk

# The system DLLs (userland/, its own Cargo workspace and target): the kernel embeds ntdll (and its
# tests read the others), and the disk carries them all, so they build first. Their generated stubs and .def come from the export specs
# (userland/<dll>/exports.toml, through tools/exportgen), the source the kernel's NT service table
# is generated from too.
.PHONY: userland
# Each .exe is replaced whole, by a rename, and only when its .dll changed: a test copying one onto
# its disk while another worker's build runs this (tests/f2kboot.py's disk_with_programs holds no
# build lock) reads the old file or the new one, never one cp has just truncated.
userland:
	@echo "Building the system DLLs and programs..."
	@cd $(USERLAND_DIR) && RUSTFLAGS="$(USERLAND_BUILD_RUSTFLAGS)" cargo build --release
	@for exe in $(SYSTEM_EXES) $(CMD_EXE) $(TEST_EXES); do \
		cmp -s $${exe%.exe}.dll $$exe && continue; \
		cp $${exe%.exe}.dll $$exe.tmp && mv -f $$exe.tmp $$exe || exit 1; \
	done

# The kernel's link first, then the boot loader, whose build emits the kernel's image from it. The
# loader's build is handed the link's checksum (F2K_KERNEL_LINK_CHECKSUM): cargo going back to a
# feature set it built before puts that build's cached link back with its old modification time,
# which cargo's own check of the link (newer than the image's last emission) would miss.
.PHONY: kernel
kernel: userland
	@echo "Building F2K kernel..."
	rm -f $(KERNEL_STAMP)
	cd $(KERNEL_DIR) && RUSTFLAGS="$(KERNEL_BUILD_RUSTFLAGS)" cargo build --profile $(KERNEL_PROFILE) $(FEATURE_FLAGS)
	cd $(LOADER_DIR) && RUSTFLAGS="$(KERNEL_BUILD_RUSTFLAGS)" F2K_KERNEL_LINK_CHECKSUM="$$(cksum < $(abspath $(OUT_DIR))/ntoskrnl)" \
		cargo build --profile $(KERNEL_PROFILE) $(LOADER_FEATURE_FLAGS)
	printf '$(BUILD_STAMP)\n' > $(KERNEL_STAMP)
	@echo "Kernel built: $(NTOSKRNL_EXE), booted as $(KERNEL_ELF)"

# The loadable driver images (today fastfat.sys, from drivers/fat32sys): the crate's binary links
# by scripts/driver.x86 (preferred base = the modules region's start), and its build script emits
# the PE32 module beside the link. Like `make kernel` for the boot loader, the second cargo run
# passes the link's checksum (F2K_DRIVER_LINK_CHECKSUM), so the build script — which runs before
# the link on the first pass — emits the image from it on the second.
.PHONY: drivers
drivers:
	@echo "Building the loadable driver image (fastfat.sys)..."
	cd $(DRIVERS_DIR)/fat32sys && F2K_KERNEL_PROFILE=$(KERNEL_PROFILE) cargo build --profile $(KERNEL_PROFILE)
	cd $(DRIVERS_DIR)/fat32sys && F2K_KERNEL_PROFILE=$(KERNEL_PROFILE) \
		F2K_DRIVER_LINK_CHECKSUM="$$(cksum < $(abspath $(OUT_DIR))/fat32sys)" \
		cargo build --profile $(KERNEL_PROFILE)
	test -f $(FAT32SYS)
	@echo "Driver image built: $(FAT32SYS)"

.PHONY: disk
disk: kernel drivers limine
	@echo "Creating Limine-bootable disk image..."
	rm -f $(DISK_IMG) $(DISK_STAMP)
	$(DD) if=/dev/zero of=$(DISK_IMG) bs=512 count=$(DISK_SIZE)
	# MBR with one active FAT32 partition at 1 MiB; Limine's stage 2 goes in the gap before it
	python3 $(SCRIPTS_DIR)/create_partition_table.py $(DISK_IMG) $(DISK_SIZE)
	mformat -F -i $(DISK_IMG)@@1M -v F2K ::
	# The disk-smoke checksum fixture goes in first: the first file into a
	# fresh volume gets cluster 3 (LBA 4067), the sector the diagnostic
	# reads. It must stay ahead of every other copy and the mmd below (a
	# directory would take the cluster).
	mcopy -i $(DISK_IMG)@@1M $(call fixture_dir,hello)/hello.exe ::/HELLO.EXE
	mmd -i $(DISK_IMG)@@1M ::/boot ::/boot/limine
	mcopy -i $(DISK_IMG)@@1M $(KERNEL_ELF) ::/f2k-kernel
	# The fastfat.sys driver image, carried as the fastfat.sys boot module (boot/limine.conf names
	# it with Limine 12's module_path/module_string keys; the boot wiring loads it through the .sys
	# loader and mounts the general volume through the loaded driver — a kernel-path boot, whose
	# loader carries no fastfat.sys module, reads /fastfat.sys from the boot volume instead).
	mcopy -i $(DISK_IMG)@@1M $(FAT32SYS) ::/fastfat.sys
	mcopy -i $(DISK_IMG)@@1M $(LIMINE_SYS) $(LIMINE_CONF) ::/boot/limine/
	# Limine's UEFI loaders, so the one image boots under BIOS (the MBR's Limine) and UEFI alike:
	# the firmware runs \EFI\BOOT\BOOTX64.EFI off the FAT32 partition, which finds the same
	# /boot/limine/limine.conf.
	mmd -i $(DISK_IMG)@@1M ::/EFI ::/EFI/BOOT
	mcopy -i $(DISK_IMG)@@1M $(LIMINE_EFI) ::/EFI/BOOT/
	# The corpus the boots run, by 8.3 name: the loader reads every image from
	# the volume by path. The root's entries stay within its one sector.
	for exe in $(foreach fixture,$(DISK_FIXTURES),$(call fixture_dir,$(fixture))/$(fixture).exe); do \
		mcopy -i $(DISK_IMG)@@1M $$exe ::/$$(basename $$exe | tr a-z A-Z) || exit 1; \
	done
	# The system directory, under the system root (KUSER_SHARED_DATA's NtSystemRoot, C:\WINNT):
	# the system DLLs the userland workspace builds. ntdll loads kernel32 from here into every
	# process, and msvcrt, advapi32, user32, gdi32, shell32, winmm, msgina and userenv into the programs that import them
	# (the kernel maps ntdll itself and reads kernel32's start thunk from here at boot). F2K's own
	# programs go beside them, on the PATH every process starts with. The kernel's image,
	# ntoskrnl.exe, sits there too, where Windows 2000 keeps its kernel; the boot itself never
	# reads it (the boot loader carries the image it maps).
	mmd -i $(DISK_IMG)@@1M ::/WINNT ::/WINNT/system32
	mcopy -i $(DISK_IMG)@@1M $(SYSTEM_DLLS) $(DISK_SYSTEM_EXES) $(NTOSKRNL_EXE) ::/WINNT/system32/
	# The sectioned corpus in \CORPUS, with the files fixture's data tree beside
	# FILES.EXE and the two attributes git cannot carry (tests/kernel32/files/setup.bat
	# sets them on the real machine).
	mmd -i $(DISK_IMG)@@1M ::/CORPUS
	for directory in $(foreach fixture,$(CORPUS_FIXTURES),$(call fixture_dir,$(fixture))); do \
		fixture=$$(basename $$directory); \
		mcopy -i $(DISK_IMG)@@1M $$directory/$$fixture.exe \
			::/CORPUS/$$(echo $$fixture | tr a-z A-Z).EXE || exit 1; \
		for companion in $$directory/*.dll $$directory/*.exe $$directory/*.sys $$directory/*/*.dll; do \
			[ -f "$$companion" ] || continue; \
			[ "$$companion" = "$$directory/$$fixture.exe" ] && continue; \
			place=$$(dirname "$${companion#$$directory}" | tr a-z A-Z); \
			[ "$$place" = / ] || mmd -D s -i $(DISK_IMG)@@1M ::/CORPUS$$place 2>/dev/null; \
			mcopy -i $(DISK_IMG)@@1M "$$companion" \
				::/CORPUS$${place%/}/$$(basename "$$companion" | tr a-z A-Z) || exit 1; \
		done; \
	done
	mcopy -s -i $(DISK_IMG)@@1M $(call fixture_dir,files)/DATA ::/CORPUS/
	mattrib -i $(DISK_IMG)@@1M +r ::/CORPUS/DATA/RDONLY.TXT
	mattrib -i $(DISK_IMG)@@1M +h ::/CORPUS/DATA/HIDDEN.TXT
	# The paging file, as Windows 2000's setup leaves one: hidden and system, at the boot's 8 MiB
	# (kernel/src/mem/pagingfile.rs's BOOT_MAX_PAGES). The boot takes it over as it is, contents
	# and all, rather than allocating its 16384 clusters at every boot; a boot that finds it
	# missing, or of another size, makes it or sizes it itself.
	$(DD) if=/dev/zero of=$(OUT_DIR)/pagefile.sys bs=4096 count=2048 2>/dev/null
	mcopy -i $(DISK_IMG)@@1M $(OUT_DIR)/pagefile.sys ::/pagefile.sys
	mattrib -i $(DISK_IMG)@@1M -a +h +s ::/pagefile.sys
	rm -f $(OUT_DIR)/pagefile.sys
	$(LIMINE_BIN) bios-install $(DISK_IMG)
	cp $(KERNEL_STAMP) $(DISK_STAMP)
	@echo "Disk image created: $(DISK_IMG)"

# The cmd disk: the disk with cmd.exe beside the system's programs, the system's fonts (fonts/*.ttf)
# in \WINNT\Fonts, where win32k loads them at its start, and its Limine entry's command line, after
# the kernel's path, `smss -- $(CMDLINE)`: the option `smss` before the `--` starts the session
# manager instead of the command line's programs, and the stack's Initial Command (the registry
# seed's, cmd.exe) is the shell winlogon's hand-off starts. The disk the tests boot carries no fonts.
.PHONY: cmd-disk
cmd-disk: disk
	@printf 'Creating the disk that boots through the session stack to cmd.exe...\n'
	rm -f $(CMD_DISK_IMG)
	cp $(DISK_IMG) $(CMD_DISK_IMG)
	mcopy -i $(CMD_DISK_IMG)@@1M $(CMD_EXE) ::/WINNT/system32/
	mmd -i $(CMD_DISK_IMG)@@1M ::/WINNT/Fonts
	mcopy -i $(CMD_DISK_IMG)@@1M $(SYSTEM_FONTS) ::/WINNT/Fonts/
	grep -q '^    path: boot():/f2k-kernel$$' $(LIMINE_CONF)
	{ sed '/^    path: boot():\/f2k-kernel$$/q' $(LIMINE_CONF); \
	  printf '    cmdline: smss -- %s\n' '$(CMDLINE)'; \
	  sed '1,/^    path: boot():\/f2k-kernel$$/d' $(LIMINE_CONF); } > $(CMD_DISK_IMG).conf
	mcopy -o -i $(CMD_DISK_IMG)@@1M $(CMD_DISK_IMG).conf ::/boot/limine/limine.conf
	rm -f $(CMD_DISK_IMG).conf
	@echo "Disk image created: $(CMD_DISK_IMG)"

# The cmd disk booted through Limine, in a QEMU window.
.PHONY: run
run: cmd-disk
	@printf 'Booting %s in QEMU: smss -- %s\n' '$(CMD_DISK_IMG)' '$(CMDLINE)'
	$(QEMU) $(QEMU_FLAGS) -drive file=$(CMD_DISK_IMG),format=raw,if=ide

# The cmd disk under UEFI: OVMF runs Limine's \EFI\BOOT\BOOTX64.EFI off the same image.
.PHONY: run-uefi
run-uefi: cmd-disk
	@printf 'Booting %s in QEMU under OVMF: smss -- %s\n' '$(CMD_DISK_IMG)' '$(CMDLINE)'
	cp $(OVMF_DIR)/edk2-i386-vars.fd $(OVMF_VARS)
	$(QEMU_UEFI) $(QEMU_UEFI_FLAGS) $(QEMU_FLAGS) -drive file=$(CMD_DISK_IMG),format=raw,if=ide

# The cmd disk as a VirtualBox VDI, vbox-image/'s files laid over its volume after cmd.exe (so
# `vbox-image/WINNT/system32/cmd.exe` replaces F2K's). VirtualBox is not QEMU: its kernel is built
# without the debug port (DEBUGPORT above) or the test hooks (TEST_HOOKS), and so are the cmd disk
# and the disk it is made from.
.PHONY: vbox-image
vbox-image: DEBUGPORT = 0
vbox-image: TEST_HOOKS = 0
vbox-image: cmd-disk
	python3 $(SCRIPTS_DIR)/vbox_image.py $(CMD_DISK_IMG) $(VBOX_EXTRAS) $(VBOX_VDI)

.PHONY: clean
clean:
	@echo "Cleaning build artifacts..."
	cd $(KERNEL_DIR) && cargo clean
	cd $(USERLAND_DIR) && cargo clean

.PHONY: clobber
clobber: clean
	@echo "Removing target directory..."
	-rm -rf $(BUILD_DIR)

# On-target QEMU tests, through pytest (uv drives the environment, pyproject.toml): the kernel's own
# boots are tests/core/kernel/test_kernel.py (kernel features to build with, image to boot,
# expected COM1 strings); the sectioned corpus's tests are tests/<dll>/<name>/test_<name>.py, one per
# fixture, over its real-machine capture (gating fixtures must pass; the rest run as expected failures, a
# progress report). `make test` runs them all; each test builds what it needs, and boots run in
# parallel. New cases are data, not new Makefile targets: narrow a run through pytest instead
# (`make test PYTEST_FLAGS="-n 4 -m disk"`, or the `kernel` and `corpus` markers).
UV ?= uv
PYTEST = $(UV) run pytest
PYTEST_FLAGS ?= -n 4
# The profile the on-target suite builds and boots by default: checked, release with the debug
# assertions and overflow checks on (the dev-profile kernel image outgrows the 16 MiB kernel image
# window on x86_64 hosts). The host cargo tests (run-tests) and `make check` are unaffected: they
# run under cargo's own default profile, dev.
TEST_PROFILE ?= checked

.PHONY: test
test:
	F2K_KERNEL_PROFILE=$(TEST_PROFILE) $(PYTEST) tests $(PYTEST_FLAGS)

# Miri, the interpreter that checks for undefined behaviour, over the kernel's host tests: each of
# MIRI_TESTS (libtest filters, matching any part of a test's path) runs as its own Miri process,
# MIRI_JOBS at a time, its output in target/miri/logs/; a failing one's tail is shown. Cargo runs
# from a directory outside the repository, naming the kernel's manifest: the repository's
# .cargo/config.toml (build-std, the kernel target) breaks Miri, and cargo reads its configuration
# from the working directory up. The build lives in its own target directory; the toolchain is the
# repository's (rust-toolchain), with the miri component. The rig leaks its dispatchers and records
# on purpose, hence -Zmiri-ignore-leaks; some tests read the repository's files (the export specs),
# hence -Zmiri-disable-isolation.
#
# The default set is the code with the most unsafe aliasing to check (the dispatcher and its
# records, the level cells and locks, the processor's slots, the heap and the pool, the frame and
# page tables, the I/O manager, the object directory, the wait discipline and its objects) and
# takes minutes. Left out: the modules too slow to interpret (whole DLL images, file systems: an
# hour and more). `make miri MIRI_TESTS=::` runs every test.
MIRI_TOOLCHAIN = $(shell sed -n 's/^channel = "\(.*\)"/\1/p' rust-toolchain)
MIRI_DIR ?= $(patsubst %/,%,$(or $(TMPDIR),/tmp))/f2k-miri
MIRI_TARGET_DIR ?= $(CURDIR)/$(BUILD_DIR)/miri
MIRI_MANIFEST = $(CURDIR)/$(KERNEL_DIR)/Cargo.toml
MIRIFLAGS ?= -Zmiri-ignore-leaks -Zmiri-disable-isolation
MIRI_JOBS ?= 6
MIRI_TESTS ?= sched::dispatcher sched::thread sched::switch sched::semaphore sched::process \
	sched::idle sched::object sched::tests sched::census sched::database sched::list \
	sched::startup \
	level:: sync:: pcr:: slots:: mem::heap mem::dma mem::pool mem::frame mem::paging:: mem::pte \
	dev::io hal::exports hal::tests csr:: win32k::text ob:: process:: fs::file interrupt:: \
	user::apc user::context mem::tlb mem::kmap hw::i8042 input::mouclass hw::pic hw::rtc \
	hw::pci::config sched::wait:: sched::apc sched::timer sched::waitable_timer sched::mutex \
	sched::event block::lock nt::signal nt::wait nt::tests lpc::
MIRI_ENV = cd $(MIRI_DIR) && CARGO_TARGET_DIR=$(MIRI_TARGET_DIR) MIRIFLAGS="$(MIRIFLAGS)"
MIRI_TEST = cargo +$(MIRI_TOOLCHAIN) miri test --manifest-path $(MIRI_MANIFEST) --lib
# A group still running after MIRI_GROUP_TIMEOUT seconds fails, naming the test it was running
# (scripts/test_timeout.py): the default groups take a few minutes each on a loaded machine.
MIRI_GROUP_TIMEOUT ?= 900
MIRI_RUN = python3 $(CURDIR)/$(SCRIPTS_DIR)/test_timeout.py --test-timeout 0 \
	--run-timeout $(MIRI_GROUP_TIMEOUT) --

.PHONY: miri
miri: userland
	@mkdir -p $(MIRI_DIR) $(MIRI_TARGET_DIR)/logs
	$(MIRI_ENV) $(MIRI_TEST) --no-run
	@printf '%s\n' $(MIRI_TESTS) | xargs -P $(MIRI_JOBS) -n 1 sh -c '\
		log="$(MIRI_TARGET_DIR)/logs/$$1.log"; \
		if ($(MIRI_ENV) $(MIRI_RUN) $(MIRI_TEST) -q -- "$$1") > "$$log" 2>&1; then \
			echo "miri ok: $$1 ($$(grep -o "[0-9]* passed" "$$log"))"; \
		else \
			echo "miri FAILED: $$1 (see $$log)"; tail -40 "$$log"; exit 1; \
		fi' sh

# The gate every change passes before it is committed, roughly in order of the time each step
# takes, stopping at the first failure: the build (the system DLLs, the kernel and the disk), cargo
# check and clippy, formatting, the Rust file-size limit, copy-paste detection, the host unit
# tests, then the on-target suite (PYTEST_FLAGS passes through, e.g. "-n 2"). The fixtures' C
# syntax check is NOT here: it runs per changed source via "make fixture-syntax FILE=<path>".
.PHONY: precommit
precommit:
	$(MAKE) disk
	$(MAKE) check
	$(MAKE) fmt-check
	$(MAKE) file-size
	$(MAKE) dup
	$(MAKE) run-tests
	$(MAKE) test

# Everything a change is verified with, fastest first, stopping at the first failure: the host unit
# tests, the pins and the host scenarios (every scenario run), and the on-target suite
# (PYTEST_FLAGS passes through, e.g. "-n 2").
.PHONY: check-all
check-all:
	$(MAKE) run-tests
	$(MAKE) compat
	$(MAKE) test

# The system DLLs' compatibility (scripts/compat.py): --check holds the tests' pins against the
# export specs and the captures; --run runs every host scenario, ignored ones included (keeping the
# results under target/test-results/), and fails once a known gap's scenario passes; --report writes
# the compatibility report, target/compat/report.html: every export of every spec as a square in one
# treemap, then one section per tests/compat/*.toml (pe_deps.py's dependency sets) with each
# executable's imports as squares in the same representation. Squares are coloured by the pinning
# tests' results: the host scenarios (run here) and the on-target suite's last run
# (target/test-results/pytest.json, which every `make test` keeps). A DLL among tests/compat/*.toml
# is a compatibility target (F2K runs the real one): a section, not part of the treemap.
.PHONY: compat
compat: userland
	@$(UV) run scripts/compat.py --check --run --report

# Each host test runs under scripts/test_timeout.py: a test still running after HOST_TEST_TIMEOUT
# seconds (the slowest takes about 10 s on a loaded machine) is named and the run fails, instead of
# a looping test holding the run forever. `make run-tests HOST_TEST_TIMEOUT=0` turns it off.
HOST_TEST_TIMEOUT ?= 120
HOST_TEST = python3 $(CURDIR)/$(SCRIPTS_DIR)/test_timeout.py --test-timeout $(HOST_TEST_TIMEOUT) --

.PHONY: run-tests
run-tests: run-tests-kernel-lib run-tests-kernel-doc run-tests-loader run-tests-exportgen \
           run-tests-drivers run-tests-rtl run-tests-dlls run-tests-programs
	@echo "Running host unit tests..."

# The host unit tests, one target each, so `make run-tests -j4` runs the suites in parallel.
# The userland crates share target/userland-host: cargo serializes on its lock, so that group
# runs together while the kernel, loader and exportgen suites run beside it.
# CARGO_UNSTABLE_BUILD_STD=std throughout: the workspace config builds core from source for
# the kernel; for host tests that collides with the host's prebuilt std, so build std (and its
# deps) from source instead.
.PHONY: run-tests-kernel-lib
run-tests-kernel-lib: userland
	cd $(KERNEL_DIR) && CARGO_UNSTABLE_BUILD_STD=std $(HOST_TEST) cargo test --lib --target $(RUST_HOST_TARGET)

# The kernel's documentation tests: the compile-fail examples of the level tokens and the
# locks, each checked for the error code it names (against the library's plain host build).
.PHONY: run-tests-kernel-doc
run-tests-kernel-doc: userland
	cd $(KERNEL_DIR) && CARGO_UNSTABLE_BUILD_STD=std $(HOST_TEST) cargo test --doc --target $(RUST_HOST_TARGET)

# The boot loader's work on the kernel's image (its library).
.PHONY: run-tests-loader
run-tests-loader:
	cd $(LOADER_DIR) && CARGO_UNSTABLE_BUILD_STD=std $(HOST_TEST) cargo test --lib --target $(RUST_HOST_TARGET)

# The export-spec generator the build scripts run (a host crate of its own).
.PHONY: run-tests-exportgen
run-tests-exportgen:
	cd $(EXPORTGEN_DIR) && CARGO_UNSTABLE_BUILD_STD=std $(HOST_TEST) cargo test --target $(RUST_HOST_TARGET)

# The shared driver crates and the fastfat.sys driver image: the DDK layouts, the FAT32 file
# system the kernel links, and the driver image's logic (its host tests read the emitted
# fastfat.sys through the kernel's .sys loader, so the image builds first, and the kernel's
# library, so the system DLLs build first).
.PHONY: run-tests-drivers
run-tests-drivers: userland drivers
	cd $(DRIVERS_DIR)/ddk && CARGO_UNSTABLE_BUILD_STD=std $(HOST_TEST) cargo test --lib --target $(RUST_HOST_TARGET)
	cd $(DRIVERS_DIR)/fat32 && CARGO_UNSTABLE_BUILD_STD=std $(HOST_TEST) cargo test --lib --target $(RUST_HOST_TARGET)
	cd $(DRIVERS_DIR)/fat32sys && F2K_KERNEL_PROFILE=$(KERNEL_PROFILE) \
		CARGO_UNSTABLE_BUILD_STD=std $(HOST_TEST) cargo test --lib --target $(RUST_HOST_TARGET)

# The userland runtime's host tests, under the root configuration as the kernel's are (std
# built from source): the userland workspace's own configuration would hand them a from-source
# core beside the prebuilt std (its build-std array cannot be emptied from the command line).
.PHONY: run-tests-rtl
run-tests-rtl:
	CARGO_UNSTABLE_BUILD_STD=std $(HOST_TEST) cargo test --manifest-path $(USERLAND_DIR)/rtl/Cargo.toml --target $(RUST_HOST_TARGET) --target-dir target/userland-host

# The system DLLs' user-mode code (their libraries).
.PHONY: run-tests-dlls
run-tests-dlls:
	for dll in kernel32 msvcrt advapi32 user32 gdi32 shell32 winmm msgina userenv secur32; do \
		CARGO_UNSTABLE_BUILD_STD=std $(HOST_TEST) cargo test --manifest-path $(USERLAND_DIR)/$$dll/Cargo.toml --lib --target $(RUST_HOST_TARGET) --target-dir target/userland-host || exit 1; \
	done

# The compiler's helpers, F2K's own programs' runtime and the native programs', the programs'
# libraries (a program without one, fontshow, is passed over), and what the screen tests'
# programs share.
.PHONY: run-tests-programs
run-tests-programs:
	for crate in $(foreach crate,compiler-helpers exe native $(SYSTEM_PROGRAMS) $(CMD_PROGRAM) $(TEST_PROGRAMS) common,$(call crate_dir,$(crate))); do \
		[ -f $$crate/src/lib.rs ] || continue; \
		CARGO_UNSTABLE_BUILD_STD=std $(HOST_TEST) cargo test --manifest-path $$crate/Cargo.toml --lib --target $(RUST_HOST_TARGET) --target-dir target/userland-host || exit 1; \
	done

# Lints clippy holds every crate to beyond its defaults: a debug_assert! whose argument mutates
# (debug_assert_with_mut_call) changes what the code does once a release build compiles the
# argument out. Then the unsafe rules: unsafe only at the ABI edge (a safe fn never dereferences
# a pointer it is handed), one unsafe operation per block, a SAFETY comment on each block and a
# `# Safety` section on each unsafe fn, and pointer casts by `cast`/`cast_mut`/`from_ref` rather
# than `as`. Host test builds are not linted here.
CLIPPY_LINTS = \
	-D clippy::debug_assert_with_mut_call \
	-D unsafe_op_in_unsafe_fn \
	-D clippy::undocumented_unsafe_blocks \
	-D clippy::missing_safety_doc \
	-D clippy::not_unsafe_ptr_arg_deref \
	-D clippy::multiple_unsafe_ops_per_block \
	-D clippy::ptr_as_ptr \
	-D clippy::ptr_cast_constness \
	-D clippy::borrow_as_ptr \
	-D clippy::as_ptr_cast_mut

.PHONY: check
check: userland
	@echo "Checking code..."
	cd $(USERLAND_DIR) && cargo clippy --release -- $(CLIPPY_LINTS)
	# The kernel three times: without the debug port (an image for a real machine), with it
	# (QEMU's), and with the test hooks too (the suite's).
	cd $(KERNEL_DIR) && cargo clippy -- $(CLIPPY_LINTS)
	cd $(KERNEL_DIR) && cargo clippy --features debugport -- $(CLIPPY_LINTS)
	cd $(KERNEL_DIR) && cargo clippy --features debugport,test-hooks -- $(CLIPPY_LINTS)
	# The loader's build script reads the kernel's dev link (target/x86-f2k/debug/ntoskrnl) for its
	# exports, so build that link first: a stale one fails the check on a new export.
	cd $(KERNEL_DIR) && cargo build
	cd $(LOADER_DIR) && cargo clippy -- $(CLIPPY_LINTS)
	cd $(LOADER_DIR) && cargo clippy --features debugport -- $(CLIPPY_LINTS)

# The Rust file-size limit (scripts/file-size.sh), "you touch it, you fix it": every Rust file the
# branch creates or changes (committed, staged, unstaged or untracked), tests included, runs to at
# most FILE_SIZE_MAX lines. Untouched files keep their length until work reaches them.
FILE_SIZE_MAX ?= 1000

.PHONY: file-size
file-size:
	@$(SCRIPTS_DIR)/file-size.sh $(FILE_SIZE_MAX)

# Copy-paste detection: jscpd over the Rust sources, its config and baseline in tools/jscpd/. Not
# part of check; run by hand. The script builds jscpd with cargo install into target/tools/jscpd/
# on first use.
.PHONY: dup
dup:
	tools/jscpd/dup.sh

# The corpus fixtures' C/C++ sources are built on the real Windows 2000 machine with MSVC 6, which
# the host does not have; but "is this legal C?" does not need it. scripts/fixture_syntax.py
# generates a stub windows.h into a temp dir and runs clang -fsyntax-only over every
# tests/<dll>/<name>/ source (the kernel-mode driver side excepted), so a bad edit fails here
# instead of after a VM round-trip. CLANG overrides the compiler. FILE=<path> checks just that
# one source — the form to use when a single fixture's C changed (precommit does not run this).
CLANG ?= clang

.PHONY: fixture-syntax
fixture-syntax:
	python3 $(SCRIPTS_DIR)/fixture_syntax.py $(CLANG) $(FILE)


# Formatting: the Rust sources' settings live in rustfmt.toml at the workspace root, the Markdown
# files' (rumdl) in pyproject.toml.
.PHONY: fmt fmt-check
fmt:
	cargo fmt --all
	cd $(EXPORTGEN_DIR) && cargo fmt
	cd $(USERLAND_DIR) && cargo fmt --all
	uv run rumdl fmt .

fmt-check:
	cargo fmt --all -- --check
	cd $(EXPORTGEN_DIR) && cargo fmt -- --check
	cd $(USERLAND_DIR) && cargo fmt --all -- --check
	uv run rumdl check .

# =============================================================================
# Limine Bootloader Targets
# =============================================================================

.PHONY: limine
limine:
	@echo "Setting up limine bootloader..."
	@mkdir -p $(LIMINE_DIR)
	@# A private temporary directory, so parallel checkouts (worktrees) don't race on the download.
	@# The limine binary is copied last: it's what marks the setup as done (with the UEFI loaders,
	@# which a setup from before them lacks).
	@if [ ! -f $(LIMINE_BIN) ] || [ ! -f $(LIMINE_DIR)/BOOTX64.EFI ]; then \
		tmp=$$(mktemp -d "$${TMPDIR:-/tmp}/limine.XXXXXX") && \
		trap 'rm -rf "$$tmp"' EXIT && \
		echo "Downloading limine binary release..." && \
		curl -fsSL -o "$$tmp/limine.tar.xz" https://github.com/Limine-Bootloader/Limine/releases/download/v12.9.3/limine-binary.tar.xz && \
		tar xJf "$$tmp/limine.tar.xz" -C "$$tmp" && \
		$(MAKE) -C "$$tmp/limine-binary" limine && \
		cp "$$tmp/limine-binary/limine-bios.sys" $(LIMINE_DIR)/ && \
		cp "$$tmp/limine-binary/BOOTX64.EFI" "$$tmp/limine-binary/BOOTIA32.EFI" $(LIMINE_DIR)/ && \
		cp "$$tmp/limine-binary/limine" $(LIMINE_DIR)/ && \
		chmod +x $(LIMINE_BIN) ; \
	fi
	@echo "Limine bootloader ready in $(LIMINE_DIR)/"
