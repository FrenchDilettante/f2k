"""uefi - the disk booted under UEFI firmware: OVMF on an x86-64 machine runs Limine's
\\EFI\\BOOT\\BOOTX64.EFI off the same hybrid disk SeaBIOS boots through its MBR, and Limine starts
the kernel by Multiboot 2, as under BIOS (`f2kboot.boot`'s `firmware="uefi"`, `f2kboot.FIRMWARES`).

The firmware is left as it is, S3 on: OVMF then keeps [8 MiB, 9 MiB) as ACPI NVS, inside the kernel
image's preferred place. The loader's Multiboot 2 load runs below it, and the kernel image goes
where the memory map has room, relocated (kernel/loader/src/multiboot2.rs); the hand-off's lines
show the firmware, the GOP framebuffer, the RSDP, the reservation and the image's place.

The first boot runs hello.exe and reads COM1 only: OVMF leaves its GOP framebuffer in a graphics
mode, so the kernel's VGA text page shows nothing (the screen keeps Limine's last line). The
firmware's own boot-manager line comes first on COM1, before the kernel's, which shows the boot came
through OVMF.

The second boots the desktop: FiSH running drawdemo. The display is the GOP's, in the one mode the
firmware left (kernel/src/hw/gop.rs): the Limine entry asks for 640x480x32, as the screenshot tests
keep 640x480, and FiSH's ChangeDisplaySettings for it maps the GOP's framebuffer and clears it to
the desktop, with no `int 10h`. The screen is dumped once drawdemo says it is ready (Alt+F4 then
closes its window, which ends it) and held to its baseline, tests/core/screens/uefi/desktop.png:
the VBE desktop's pixels, drawn on a BGRx GOP.

    uv run pytest tests/core/test_uefi.py
"""
from __future__ import annotations

import pytest

import f2kboot

# OVMF and Limine's UEFI loader take a few seconds before the kernel's first line.
TIMEOUT = 20.0
EXPECTS = [
    # OVMF's boot manager starting the disk's \EFI\BOOT\BOOTX64.EFI.
    'BdsDxe: starting Boot0001 "UEFI QEMU HARDDISK',
    "F2K Booted Successfully",
    "F2K: hand-off: multiboot 2, firmware uefi",
    "F2K: hand-off: framebuffer ",
    "F2K: hand-off: acpi rsdp revision ",
    # OVMF's S3 reservation, ACPI NVS (type 4), where the kernel image would sit at its base.
    "F2K: hand-off: memory 0x0000811000-0x00008fffff type 4",
    "F2K: hand-off: ntoskrnl.exe at ",
    "F2K: command line: hello.exe",
    "F2K: frame database audit: ok",
    # The ACPI tables from the hand-off's 2.0 RSDP, through the XSDT OVMF builds: QEMU's MADT (one
    # processor, one I/O APIC, IRQ 0 on GSI 2), its FADT's PM timer at OVMF's PM base, the HPET.
    'F2K: acpi: rsdp revision 2 oem "BOCHS " from the hand-off',
    "re:^F2K: acpi: root table xsdt at 0x",
    "F2K: acpi: madt: processor uid 0 apic id 0 enabled",
    "F2K: acpi: madt: io apic id 0 at 0xfec00000, gsi base 0",
    "F2K: acpi: madt: override bus 0 irq 0 -> gsi 2, polarity bus, trigger bus",
    "F2K: acpi: madt: 1 processors (1 enabled), 1 io apics, 5 overrides, 0 nmi sources, "
    "1 local apic nmis, 0 other entries, 0 dropped",
    "F2K: acpi: fadt: pm timer io 0xb008, 24-bit",
    "re:^F2K: acpi: hpet: number 0 at memory 0xfed00000, 3 comparators",
    "F2K: acpi: mcfg none",
    "F2K: image loaded",
    "F2K: entering ring 3",
    "Hello, world!",
    "F2K: user process exited normally (exit code=0)",
    "F2K: teardown audit: frame database ok",
]


@pytest.mark.disk
def test_uefi_hello(builder, log_path, boot_timeout, write_profile):
    """hello.exe prints "Hello, world!" on COM1 and exits 0, booted under OVMF (S3 on) through
    Limine's UEFI loader, the hand-off naming the firmware, its framebuffer, its RSDP and its
    reservation, the kernel image placed clear of it, and the ACPI tables walked from that RSDP."""
    if not (f2kboot.OVMF_DIR / "edk2-x86_64-code.fd").is_file():
        pytest.skip(f"no OVMF firmware in {f2kboot.OVMF_DIR} (F2K_OVMF_DIR)")
    build = builder([])
    expectation = f2kboot.Expectation(expects=EXPECTS, ordered=True,
                                      forbids=["KERNEL PANIC", "F2K: object audit FAILED",
                                               "F2K: hand-off: framebuffer none",
                                               "F2K: hand-off: acpi rsdp none",
                                               ", skipped", "F2K: acpi: madt none"])
    log, stopped = f2kboot.boot(
        build,
        image="disk",
        firmware="uefi",
        cmdline="hello.exe",
        log_path=log_path,
        timeout=boot_timeout(TIMEOUT),
        done=lambda log: expectation.check(log)[0] != "pending",
    )
    write_profile(log, build)
    status, detail = expectation.check(log)
    if status != "pass":
        pytest.fail(f"UEFI boot ({stopped}): {status}: {detail}\n"
                    f"{f2kboot.failure_context(log_path, log)}", pytrace=False)


# The desktop boot: FiSH running drawdemo at the GOP's mode, which the Limine entry sets to the
# screenshots' 640x480.
DESKTOP_CMDLINE = f"{f2kboot.FISH} \\WINNT\\system32\\drawdemo.exe"
RESOLUTION = "640x480x32"
SCREENS = f2kboot.TESTS / "core" / "screens" / "uefi"
NAME = "uefi"
# drawdemo's window's client origin and two of its sheet's pixels (tests/screens/drawdemo): its
# red fill, which a BGRx framebuffer drawn as RGBx would show blue, and the client area's face.
ORIGIN = (20, 20)
SAMPLES = [((12, 72), b"\xff\x00\x00", "the red fill"), ((5, 60), f2kboot.FACE, "the face")]


@pytest.mark.disk
def test_uefi_desktop(builder, log_path, boot_timeout):
    """FiSH sets the GOP's mode under OVMF (the mode line, no VBE call), drawdemo draws its sheet
    and, its window closed, ends with 0, the boot tears down clean, and the screen is the baseline's."""
    if not (f2kboot.OVMF_DIR / "edk2-x86_64-code.fd").is_file():
        pytest.skip(f"no OVMF firmware in {f2kboot.OVMF_DIR} (F2K_OVMF_DIR)")
    png = f2kboot.SCREENS / NAME / "desktop.png"
    png.parent.mkdir(parents=True, exist_ok=True)
    png.unlink(missing_ok=True)
    step = f2kboot.ShotAndClose("drawdemo: ready", png)
    log, stopped = f2kboot.boot(
        builder([]),
        image="disk",
        firmware="uefi",
        resolution=RESOLUTION,
        cmdline=DESKTOP_CMDLINE,
        log_path=log_path,
        timeout=boot_timeout(TIMEOUT),
        done=f2kboot.teardown_audited,
        during=step,
        kernel_options=f2kboot.REDIRECTED_OPTION,
        needs=f2kboot.command_needs(DESKTOP_CMDLINE, "keyboard"),
    )
    context = f"(stopped: {stopped})\n{f2kboot.failure_context(log_path, log)}"
    assert step.done, f"drawdemo never said it was ready {context}"
    assert "F2K: gop: 640x480x32 BGRx, pitch 2560, at 0x" in log, f"no GOP mode line\n{context}"
    f2kboot.check_painted(log, context, [
        ("(drawdemo) exited normally (exit code=0)", "drawdemo did not end with 0"),
        (f2kboot.FISH_ENDED, "FiSH did not end with the child's 0"),
    ])
    image = f2kboot.read_screen(png)
    assert image.pixel(10, 10) == f2kboot.DESKTOP, "the desktop outside the window"
    for (x, y), colour, what in SAMPLES:
        at = (ORIGIN[0] + x, ORIGIN[1] + y)
        assert image.pixel(*at) == colour, f"{what} at {at}: {image.pixel(*at).hex()}"
    f2kboot.check_screens(NAME, SCREENS, ["desktop.png"])
