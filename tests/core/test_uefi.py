"""uefi - the disk booted under UEFI firmware: OVMF on an x86-64 machine runs Limine's
\\EFI\\BOOT\\BOOTX64.EFI off the same hybrid disk SeaBIOS boots through its MBR, and Limine starts
the kernel by Multiboot 1, as under BIOS (`f2kboot.boot`'s `firmware="uefi"`, `f2kboot.FIRMWARES`).

The boot runs hello.exe and reads COM1 only: OVMF leaves its GOP framebuffer in a graphics mode, so
the kernel's VGA text page shows nothing (the screen keeps Limine's last line). The firmware's own
boot-manager line comes first on COM1, before the kernel's, which shows the boot came through OVMF.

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
    "F2K: command line: hello.exe",
    "F2K: frame database audit: ok",
    "F2K: image loaded",
    "F2K: entering ring 3",
    "Hello, world!",
    "F2K: user process exited normally (exit code=0)",
    "F2K: teardown audit: frame database ok",
]


@pytest.mark.disk
def test_uefi_hello(builder, log_path, boot_timeout, write_profile):
    """hello.exe prints "Hello, world!" on COM1 and exits 0, booted under OVMF through Limine's UEFI
    loader."""
    if not (f2kboot.OVMF_DIR / "edk2-x86_64-code.fd").is_file():
        pytest.skip(f"no OVMF firmware in {f2kboot.OVMF_DIR} (F2K_OVMF_DIR)")
    build = builder([])
    expectation = f2kboot.Expectation(expects=EXPECTS, ordered=True,
                                      forbids=["KERNEL PANIC", "F2K: object audit FAILED"])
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
