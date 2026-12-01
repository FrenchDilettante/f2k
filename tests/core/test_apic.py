"""apic - the local APIC and I/O APIC drivers read on QEMU's `pc` machine (the apic-smoke boot,
its test hook armed by the kernel option `testhook=apic-smoke`).

Once the ACPI tables are read, the kernel opens the boot processor's local APIC in the mode the
firmware left it (xAPIC under SeaBIOS: the page at the MADT's 0xfee00000) and each I/O APIC the MADT
names, and reports what their registers hold, changing nothing: the interrupts stay on the 8259 pair
and the boot runs hello.exe as usual. The APIC personality that switches over is a later slice.

    uv run pytest tests/core/test_apic.py
"""
from __future__ import annotations

import pytest

import f2kboot

TIMEOUT = 15.0
EXPECTS = [
    "F2K: acpi: madt: io apic id 0 at 0xfec00000, gsi base 0",
    # QEMU's local APIC: integrated (version 0x14), LVT entries up to 5 (timer, thermal,
    # performance, LINT0, LINT1, error), the BSP's ID 0. SeaBIOS leaves it software-enabled with
    # LINT0 as the 8259's virtual wire (ExtINT) and LINT1 as NMI, as the MP specification asks.
    "F2K: apic-smoke: local apic XApic, id 0, version 0x14, max lvt 5, integrated true",
    "re:^F2K: apic-smoke: spurious vector 0x[0-9a-f]+, enabled true; lint0 ExtInt; lint1 Nmi; "
    "error status 0x0$",
    # QEMU's I/O APIC: version 0x20 (or the 82093AA's 0x11 on old machine types), 24 pins from GSI 0.
    "re:^F2K: apic-smoke: io apic id 0 version 0x(20|11), 24 pins from gsi 0$",
    # IRQ 0 on GSI 2 through the MADT's override, at ISA's modes.
    "F2K: apic-smoke: isa irq 0 -> gsi 2, High, Edge",
    "Hello, world!",
    "F2K: user process exited normally (exit code=0)",
]


def test_acpi_apic_smoke(builder, log_path, boot_timeout, write_profile):
    """The local APIC's mode, ID, version, spurious register, LINT entries and error status, the I/O
    APIC's ID, version and pins, and IRQ 0's line after the overrides, read on `pc`; then
    hello.exe runs as on any boot."""
    build = builder([])
    expectation = f2kboot.Expectation(expects=EXPECTS, ordered=True,
                                      forbids=["KERNEL PANIC", "unusable", "unmappable"])
    log, stopped = f2kboot.boot(
        build,
        image="kernel",
        cmdline="hello.exe",
        kernel_options="testhook=apic-smoke",
        log_path=log_path,
        timeout=boot_timeout(TIMEOUT),
        done=lambda log: expectation.check(log)[0] != "pending",
    )
    write_profile(log, build)
    status, detail = expectation.check(log)
    if status != "pass":
        pytest.fail(f"apic-smoke boot ({stopped}): {status}: {detail}\n"
                    f"{f2kboot.failure_context(log_path, log)}", pytrace=False)
