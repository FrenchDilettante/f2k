/*
 * halbussys.c - halbus's driver, halbus.sys: hal.dll's bus data routines,
 * HalGetBusData, HalGetBusDataByOffset and HalSetBusDataByOffset, over
 * PCI configuration space and the CMOS. halbus.c, the companion program,
 * describes the sections (common/f2kd.h, the protocol).
 *
 * The slot is a PCI_SLOT_NUMBER built from its bit fields (DeviceNumber,
 * bits 0-4; FunctionNumber, bits 5-7), as a driver builds it. The devices
 * differ between VirtualBox and QEMU: a section picks its device by what
 * it is (the first present, the first absent, the first multi-function,
 * the first with an interrupt pin) and prints whether there is one, the
 * calls' return values, and relations between the bytes read; never an
 * id, a class, a register's value or a slot.
 *
 * The one write is to a function's Interrupt Line register (0x3C), a
 * scratch register no hardware acts on, and is undone at once; another
 * writes a read-only register's value back unchanged. Nothing else is
 * written: not the command register, not a BAR, not the CMOS.
 *
 * Build: tests\build.bat halbus (its :kernelmode label: cl /Gz ...
 * halbussys.c, link /DRIVER ... hal.lib ntoskrnl.lib /OUT:halbus.sys)
 */

#define F2KD_NAME "halbus"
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

/* Two headers name the same function: vendor, device, revision, class
 * and header type (the status and command registers can change). */
static int same_identity(const PCI_COMMON_CONFIG *a, const PCI_COMMON_CONFIG *b)
{
    return a->VendorID == b->VendorID && a->DeviceID == b->DeviceID && a->RevisionID == b->RevisionID
           && a->ProgIf == b->ProgIf && a->SubClass == b->SubClass && a->BaseClass == b->BaseClass
           && a->HeaderType == b->HeaderType;
}

/* Bytes from `from` on all hold the armed value. */
static int untouched(const UCHAR *bytes, ULONG from, ULONG to)
{
    ULONG i;

    for (i = from; i < to; i++) {
        if (bytes[i] != ARMED) {
            return 0;
        }
    }
    return 1;
}

/* The first device on bus 0 matching `want`: its slot, or (ULONG)-1. */
#define WANT_PRESENT 0
#define WANT_ABSENT 1
#define WANT_SINGLE 2
#define WANT_PIN 3

static ULONG find(int want)
{
    PCI_COMMON_CONFIG config;
    ULONG device;
    ULONG function;
    ULONG functions;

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
        if (want == WANT_SINGLE) {
            if (!(config.HeaderType & PCI_MULTIFUNCTION)) {
                return slot_of(device, 0);
            }
            continue;
        }
        functions = (config.HeaderType & PCI_MULTIFUNCTION) ? PCI_MAX_FUNCTION : 1;
        for (function = 0; function < functions; function++) {
            if (function != 0 && !read_header(0, slot_of(device, function), &config)) {
                continue;
            }
            if ((config.HeaderType & 0x7F) == PCI_DEVICE_TYPE && config.u.type0.InterruptPin != 0) {
                return slot_of(device, function);
            }
        }
    }
    return (ULONG)-1;
}

static void sec_slot(void)
{
    PCI_COMMON_CONFIG zero;
    PCI_COMMON_CONFIG other;
    PCI_COMMON_CONFIG again;
    ULONG device;
    ULONG function = 0;
    int found = 0;

    line("PCI_SLOT_NUMBER: DeviceNumber 3, FunctionNumber 5: AsULONG=0x%08lX", slot_of(3, 5));
    line("PCI_SLOT_NUMBER: DeviceNumber 31, FunctionNumber 7: AsULONG=0x%08lX", slot_of(31, 7));
    for (device = 0; device < PCI_MAX_DEVICES && !found; device++) {
        if (!read_header(0, slot_of(device, 0), &zero) || !(zero.HeaderType & PCI_MULTIFUNCTION)) {
            continue;
        }
        for (function = 1; function < PCI_MAX_FUNCTION && !found; function++) {
            found = read_header(0, slot_of(device, function), &other);
        }
    }
    line("a multi-function device on bus 0 with a function past 0: %s", yesno(found));
    if (!found) {
        return;
    }
    device--;
    function--;
    line("  its function's identity differs from function 0's: %s", yesno(!same_identity(&zero, &other)));
    RtlFillMemory(&again, sizeof again, ARMED);
    HalGetBusData(PCIConfiguration, 0, device << 3 | function, &again, PCI_COMMON_HDR_LENGTH);
    line("  read at AsULONG = DeviceNumber << 3 | FunctionNumber: the function's identity: %s",
         yesno(same_identity(&again, &other)));
    RtlFillMemory(&again, sizeof again, ARMED);
    HalGetBusData(PCIConfiguration, 0, slot_of(device, function) | 0x100, &again, PCI_COMMON_HDR_LENGTH);
    line("  read with a Reserved bit set (AsULONG | 0x100): the function's identity: %s",
         yesno(same_identity(&again, &other)));
}

static void sec_present(void)
{
    static UCHAR whole[512];
    static UCHAR part[512];
    static const ULONG lengths[] = { 0, 2, 4, 64, 255, 256, 512 };
    static const ULONG ranges[][2] = {
        { 0, 4 }, { 2, 2 }, { 60, 4 }, { 64, 4 }, { 128, 16 }, { 252, 4 }, { 252, 8 }, { 255, 1 }, { 255, 2 },
        { 256, 4 }, { 300, 4 }, { 0, 0 }
    };
    ULONG slot = find(WANT_PRESENT);
    ULONG got;
    ULONG i;

    line("a device on bus 0: %s", yesno(slot != (ULONG)-1));
    if (slot == (ULONG)-1) {
        return;
    }
    for (i = 0; i < sizeof lengths / sizeof lengths[0]; i++) {
        RtlFillMemory(part, sizeof part, ARMED);
        got = HalGetBusData(PCIConfiguration, 0, slot, part, lengths[i]);
        line("HalGetBusData(its function 0, %lu bytes): %lu, the bytes past those untouched: %s", lengths[i], got,
             yesno(untouched(part, got, sizeof part)));
    }
    RtlFillMemory(whole, sizeof whole, ARMED);
    HalGetBusData(PCIConfiguration, 0, slot, whole, 256);
    for (i = 0; i < sizeof ranges / sizeof ranges[0]; i++) {
        ULONG offset = ranges[i][0];
        ULONG length = ranges[i][1];
        RtlFillMemory(part, sizeof part, ARMED);
        got = HalGetBusDataByOffset(PCIConfiguration, 0, slot, part, offset, length);
        line("HalGetBusDataByOffset(offset %lu, %lu bytes): %lu, the bytes past those untouched: %s", offset, length,
             got, yesno(untouched(part, got, sizeof part)));
        if (offset == 0 || offset == 60) {
            line("  the same bytes as HalGetBusData's: %s",
                 yesno(got == length && RtlCompareMemory(part, whole + offset, length) == length));
        }
    }
}

static void sec_absent(void)
{
    static UCHAR buf[256];
    PCI_COMMON_CONFIG zero;
    PCI_COMMON_CONFIG other;
    ULONG slot = find(WANT_ABSENT);
    ULONG got;

    line("an empty slot on bus 0: %s", yesno(slot != (ULONG)-1));
    if (slot != (ULONG)-1) {
        RtlFillMemory(buf, sizeof buf, ARMED);
        got = HalGetBusData(PCIConfiguration, 0, slot, buf, 64);
        line("HalGetBusData(the empty slot, 64 bytes): %lu, VendorID=0x%04X, the bytes past those untouched: %s",
             got, *(USHORT *)buf, yesno(untouched(buf, got, sizeof buf)));
        RtlFillMemory(buf, sizeof buf, ARMED);
        got = HalGetBusDataByOffset(PCIConfiguration, 0, slot, buf, 0, 4);
        line("HalGetBusDataByOffset(the empty slot, offset 0, 4 bytes): %lu, the bytes untouched: %s", got,
             yesno(untouched(buf, 0, sizeof buf)));
        RtlFillMemory(buf, sizeof buf, ARMED);
        got = HalGetBusDataByOffset(PCIConfiguration, 0, slot, buf, 8, 4);
        line("HalGetBusDataByOffset(the empty slot, offset 8, 4 bytes): %lu, the bytes untouched: %s", got,
             yesno(untouched(buf, 0, sizeof buf)));
    }

    slot = find(WANT_SINGLE);
    line("a single-function device on bus 0: %s", yesno(slot != (ULONG)-1));
    if (slot != (ULONG)-1) {
        PCI_SLOT_NUMBER one;
        read_header(0, slot, &zero);
        one.u.AsULONG = slot;
        one.u.bits.FunctionNumber = 1;
        RtlFillMemory(&other, sizeof other, ARMED);
        got = HalGetBusData(PCIConfiguration, 0, one.u.AsULONG, &other, 64);
        line("HalGetBusData(its function 1, 64 bytes): %lu, VendorID=0x%04X, function 0's identity: %s", got,
             other.VendorID, yesno(same_identity(&zero, &other)));
    }

    RtlFillMemory(buf, sizeof buf, ARMED);
    got = HalGetBusData(PCIConfiguration, 255, slot_of(0, 0), buf, 64);
    line("HalGetBusData(bus 255, 64 bytes): %lu, the bytes untouched: %s", got, yesno(untouched(buf, 0, sizeof buf)));
    RtlFillMemory(buf, sizeof buf, ARMED);
    got = HalGetBusDataByOffset(PCIConfiguration, 255, slot_of(0, 0), buf, 0, 4);
    line("HalGetBusDataByOffset(bus 255, offset 0, 4 bytes): %lu, the bytes untouched: %s", got,
         yesno(untouched(buf, 0, sizeof buf)));
}

/* The CMOS, read only: the return values, and status register D's
 * "valid RAM and time" bit (never a byte of the clock or the setup). */
static void sec_cmos(void)
{
    static UCHAR buf[128];
    static const ULONG reads[][3] = {
        { 0, 0x00, 64 }, { 0, 0x00, 1 }, { 0, 0x3F, 1 }, { 0, 0x3E, 4 }, { 0, 0x40, 1 }, { 0, 0x00, 0 },
        { 1, 0x00, 1 }
    };
    ULONG got;
    ULONG i;

    for (i = 0; i < sizeof reads / sizeof reads[0]; i++) {
        RtlFillMemory(buf, sizeof buf, ARMED);
        got = HalGetBusData(Cmos, reads[i][0], reads[i][1], buf, reads[i][2]);
        line("HalGetBusData(Cmos, bus %lu, offset 0x%02lX, %lu bytes): %lu", reads[i][0], reads[i][1], reads[i][2],
             got);
    }
    RtlFillMemory(buf, sizeof buf, ARMED);
    got = HalGetBusData(Cmos, 0, 0x0D, buf, 1);
    line("HalGetBusData(Cmos, bus 0, offset 0x0D, 1 byte): %lu, status register D's valid bit (0x80) set: %s", got,
         yesno(got == 1 && (buf[0] & 0x80) != 0));
    RtlFillMemory(buf, sizeof buf, ARMED);
    got = HalGetBusDataByOffset(Cmos, 0, 0x0D, buf, 0, 1);
    line("HalGetBusDataByOffset(Cmos, bus 0, slot 0x0D, offset 0, 1 byte): %lu", got);
}

/* HalSetBusDataByOffset: one scratch register changed and restored. */
static void sec_write(void)
{
    ULONG slot = find(WANT_PIN);
    ULONG empty = find(WANT_ABSENT);
    UCHAR original = ARMED;
    UCHAR value;
    UCHAR back;
    USHORT vendor = 0;
    USHORT vendor_back = 0;
    ULONG got;

    line("a function on bus 0 with an interrupt pin: %s", yesno(slot != (ULONG)-1));
    if (slot != (ULONG)-1) {
        HalGetBusDataByOffset(PCIConfiguration, 0, slot, &original, 0x3C, 1);
        value = (UCHAR)(original ^ 0x01);
        got = HalSetBusDataByOffset(PCIConfiguration, 0, slot, &value, 0x3C, 1);
        back = ARMED;
        HalGetBusDataByOffset(PCIConfiguration, 0, slot, &back, 0x3C, 1);
        line("HalSetBusDataByOffset(its Interrupt Line, offset 0x3C, 1 byte, another value): %lu, read back: %s",
             got, yesno(back == value));
        got = HalSetBusDataByOffset(PCIConfiguration, 0, slot, &original, 0x3C, 1);
        back = ARMED;
        HalGetBusDataByOffset(PCIConfiguration, 0, slot, &back, 0x3C, 1);
        line("HalSetBusDataByOffset(its Interrupt Line, restored): %lu, read back as it was: %s", got,
             yesno(back == original));

        HalGetBusDataByOffset(PCIConfiguration, 0, slot, &vendor, 0, 2);
        got = HalSetBusDataByOffset(PCIConfiguration, 0, slot, &vendor, 0, 2);
        HalGetBusDataByOffset(PCIConfiguration, 0, slot, &vendor_back, 0, 2);
        line("HalSetBusDataByOffset(its VendorID, read-only, the same value): %lu, unchanged: %s", got,
             yesno(vendor_back == vendor));

        value = (UCHAR)vendor;
        got = HalSetBusDataByOffset(PCIConfiguration, 0, slot, &value, 256, 1);
        line("HalSetBusDataByOffset(offset 256, 1 byte): %lu", got);
        got = HalSetBusDataByOffset(PCIConfiguration, 0, slot, &value, 0x3C, 0);
        line("HalSetBusDataByOffset(offset 0x3C, 0 bytes): %lu", got);
    }
    if (empty != (ULONG)-1) {
        value = 0;
        got = HalSetBusDataByOffset(PCIConfiguration, 0, empty, &value, 0x3C, 1);
        line("HalSetBusDataByOffset(an empty slot, offset 0x3C, 1 byte): %lu", got);
    }
    value = 0;
    got = HalSetBusDataByOffset(PCIConfiguration, 255, slot_of(0, 0), &value, 0x3C, 1);
    line("HalSetBusDataByOffset(bus 255, offset 0x3C, 1 byte): %lu", got);
}

static const f2kd_section_t sections[] = {
    { "slot", sec_slot },
    { "present", sec_present },
    { "absent", sec_absent },
    { "cmos", sec_cmos },
    { "write", sec_write },
    { NULL, NULL }
};

F2KD_FIXTURE(sections, NULL, NULL, NULL, NULL)
