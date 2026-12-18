/*
 * halsetbdsys.c - halsetbd's driver, halsetbd.sys: hal.dll's
 * HalSetBusData, the form that writes from offset 0, over PCI
 * configuration space. halsetbd.c, the companion program, describes the
 * section (common/f2kd.h, the protocol).
 *
 * The only bytes ever written are a present function's ID registers
 * (offsets 0-3, VendorID and DeviceID), read first and written back
 * unchanged: both are read-only by the PCI specification, so the write
 * is ignored by the hardware and nothing of the device changes - the
 * same shape tests/hal/halbus captures for HalSetBusDataByOffset's
 * VendorID write. Everything else is a write that reaches no device: a
 * length of 0, an empty slot, the function 1 of a single-function
 * device, a bus that does not exist. The command register, the BARs and
 * the CMOS are never written.
 *
 * The slot is a PCI_SLOT_NUMBER built from its bit fields, as a driver
 * builds it. The devices differ between VirtualBox and QEMU: the
 * section picks its device by what it is (the first present, the first
 * absent, the first single-function) and prints whether there is one
 * and the calls' return values, never an id or a slot.
 *
 * Build: tests\build.bat halsetbd (its :kernelmode label: cl /Gz ...
 * halsetbdsys.c, link /DRIVER ... hal.lib ntoskrnl.lib /OUT:halsetbd.sys)
 */

#define F2KD_NAME "halsetbd"
#include "../common/f2kd.h"

#define ARMED 0xA5

static ULONG slot_of(ULONG device, ULONG function)
{
    PCI_SLOT_NUMBER slot;

    slot.u.AsULONG = 0;
    slot.u.bits.DeviceNumber = device;
    slot.u.bits.FunctionNumber = function;
    return slot.u.AsULONG;
}

/* A function's common header (64 bytes), read: whether it is present. */
static int read_header(ULONG bus, ULONG slot, PCI_COMMON_CONFIG *config)
{
    ULONG got;

    RtlFillMemory(config, PCI_COMMON_HDR_LENGTH, ARMED);
    got = HalGetBusData(PCIConfiguration, bus, slot, config, PCI_COMMON_HDR_LENGTH);
    return got >= 2 && config->VendorID != PCI_INVALID_VENDORID;
}

/* The first device on bus 0 matching `want`: its slot, or (ULONG)-1. */
#define WANT_PRESENT 0
#define WANT_ABSENT 1
#define WANT_SINGLE 2

static ULONG find(int want)
{
    PCI_COMMON_CONFIG config;
    ULONG device;

    for (device = 0; device < PCI_MAX_DEVICES; device++) {
        int present = read_header(0, slot_of(device, 0), &config);
        if (want == WANT_ABSENT) {
            if (!present) {
                return slot_of(device, 0);
            }
            continue;
        }
        if (!present) {
            continue;
        }
        if (want == WANT_PRESENT) {
            return slot_of(device, 0);
        }
        if (!(config.HeaderType & PCI_MULTIFUNCTION)) {
            return slot_of(device, 0);
        }
    }
    return (ULONG)-1;
}

static void sec_setbus(void)
{
    UCHAR id[4];
    UCHAR back[4];
    ULONG slot;
    ULONG empty;
    ULONG single;
    ULONG got;

    slot = find(WANT_PRESENT);
    line("a device on bus 0: %s", yesno(slot != (ULONG)-1));
    if (slot != (ULONG)-1) {
        /* Its ID registers, read and written back unchanged through
         * HalSetBusData, which writes from offset 0. */
        RtlZeroMemory(id, sizeof id);
        got = HalGetBusData(PCIConfiguration, 0, slot, id, 4);
        line("HalGetBusData(its function 0, 4 bytes): %lu", got);
        got = HalSetBusData(PCIConfiguration, 0, slot, id, 4);
        RtlFillMemory(back, sizeof back, ARMED);
        HalGetBusData(PCIConfiguration, 0, slot, back, 4);
        line("HalSetBusData(its ID registers, the same 4 bytes): %lu, read back unchanged: %s",
             got, yesno(RtlCompareMemory(id, back, 4) == 4));
        got = HalSetBusData(PCIConfiguration, 0, slot, id, 2);
        line("HalSetBusData(its VendorID, the same 2 bytes): %lu", got);
        got = HalSetBusData(PCIConfiguration, 0, slot, id, 0);
        line("HalSetBusData(its function 0, 0 bytes): %lu", got);
    }

    empty = find(WANT_ABSENT);
    line("an empty slot on bus 0: %s", yesno(empty != (ULONG)-1));
    if (empty != (ULONG)-1) {
        id[0] = 0;
        got = HalSetBusData(PCIConfiguration, 0, empty, id, 4);
        line("HalSetBusData(an empty slot, 4 bytes): %lu", got);
    }

    single = find(WANT_SINGLE);
    line("a single-function device on bus 0: %s", yesno(single != (ULONG)-1));
    if (single != (ULONG)-1) {
        PCI_SLOT_NUMBER one;

        one.u.AsULONG = single;
        one.u.bits.FunctionNumber = 1;
        id[0] = 0;
        got = HalSetBusData(PCIConfiguration, 0, one.u.AsULONG, id, 4);
        line("HalSetBusData(its function 1, which does not exist, 4 bytes): %lu", got);
    }

    id[0] = 0;
    got = HalSetBusData(PCIConfiguration, 255, slot_of(0, 0), id, 4);
    line("HalSetBusData(bus 255, 4 bytes): %lu", got);
}

static const f2kd_section_t sections[] = {
    { "setbus", sec_setbus },
    { NULL, NULL }
};

F2KD_FIXTURE(sections, NULL, NULL, NULL, NULL)
