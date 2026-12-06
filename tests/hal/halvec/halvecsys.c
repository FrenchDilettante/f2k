/*
 * halvecsys.c - halvec's driver, halvec.sys: hal.dll's
 * HalGetInterruptVector, which only computes (no interrupt is ever
 * connected). halvec.c, the companion program, describes the sections
 * (common/f2kd.h, the protocol).
 *
 * The relations hold a HAL's scheme to its lines: the 8259 HALs' vector
 * 0x30 + level and IRQL 27 - level, and the APIC HALs' vectors in the
 * device priority classes 0x50-0xCF, IRQL the class less one (vector
 * 0x93: IRQL 8), one vector per level.
 *
 * Each call starts with Irql and Affinity armed with sentinels (0xEE,
 * 0xEEEEEEEE), so a line shows whether the HAL wrote them. A vector and
 * an IRQL the HAL computes from a level alone print as values; affinity
 * prints as a relation to KeQueryActiveProcessors() (the processors the
 * capture machine has are its own); a real device's interrupt line, which
 * differs between VirtualBox and QEMU, prints only through relations.
 *
 * Build: tests\build.bat halvec (its :kernelmode label: cl /Gz ...
 * halvecsys.c, link /DRIVER ... hal.lib ntoskrnl.lib /OUT:halvec.sys)
 */

#define F2KD_NAME "halvec"
#include "../common/f2kd.h"

#define IRQL_ARMED 0xEE
#define AFFINITY_ARMED 0xEEEEEEEEul

typedef struct {
    ULONG vector;
    KIRQL irql;
    KAFFINITY affinity;
} vector_t;

static vector_t get_vector(INTERFACE_TYPE type, ULONG bus, ULONG level)
{
    vector_t v;

    v.irql = IRQL_ARMED;
    v.affinity = AFFINITY_ARMED;
    v.vector = HalGetInterruptVector(type, bus, level, level, &v.irql, &v.affinity);
    return v;
}

static const char *irql_text(KIRQL irql)
{
    static char bufs[4][8];
    static int next;
    char *b = bufs[next++ & 3];

    if (irql == IRQL_ARMED) {
        return "untouched";
    }
    b[0] = (char)('0' + irql / 10);
    b[1] = (char)('0' + irql % 10);
    b[2] = '\0';
    return irql < 10 ? b + 1 : b;
}

static const char *affinity_text(KAFFINITY affinity)
{
    if (affinity == AFFINITY_ARMED) {
        return "untouched";
    }
    return affinity == KeQueryActiveProcessors() ? "the active processors" : "other";
}

/* One line per level, 0-15, of a bus type, and the relations the
 * levels it maps satisfy. */
static void levels(const char *label, INTERFACE_TYPE type, ULONG bus)
{
    ULONG level;
    int mapped = 0;
    int plus_30 = 1;
    int minus_27 = 1;
    int minus_28 = 1;
    int in_classes = 1;
    int by_class = 1;
    int distinct = 1;
    ULONG seen[16];
    ULONG i;

    for (level = 0; level < 16; level++) {
        vector_t v = get_vector(type, bus, level);
        line("%s bus %lu level %2lu: vector=0x%02lX IRQL=%s affinity=%s", label, bus, level, v.vector,
             irql_text(v.irql), affinity_text(v.affinity));
        seen[level] = v.vector;
        if (v.vector != 0) {
            mapped++;
            plus_30 = plus_30 && v.vector == 0x30 + level;
            minus_27 = minus_27 && v.irql == 27 - level;
            minus_28 = minus_28 && v.irql == 28 - level;
            in_classes = in_classes && v.vector >= 0x50 && v.vector <= 0xCF;
            by_class = by_class && v.irql == v.vector / 16 - 1;
            for (i = 0; i < level; i++) {
                distinct = distinct && seen[i] != v.vector;
            }
        }
    }
    line("%s: levels mapped: %d; for each, vector = 0x30 + level: %s, IRQL = 27 - level: %s, "
         "IRQL = 28 - level: %s", label, mapped, yesno(mapped && plus_30), yesno(mapped && minus_27),
         yesno(mapped && minus_28));
    line("%s: for each mapped level, vector in 0x50-0xCF: %s, IRQL = vector / 16 - 1: %s, a vector of its "
         "own: %s", label, yesno(mapped && in_classes), yesno(mapped && by_class), yesno(mapped && distinct));
}

static void sec_isa(void)
{
    levels("Isa", Isa, 0);
}

static void sec_internal(void)
{
    levels("Internal", Internal, 0);
}

/* The PCI bus's levels: the synthetic ones, then a real device's. */
static void sec_pci(void)
{
    PCI_COMMON_CONFIG config;
    PCI_SLOT_NUMBER slot;
    ULONG device;
    ULONG function;
    ULONG got;
    int found = 0;
    UCHAR line_number = 0;
    vector_t v;
    vector_t isa;

    levels("PCIBus", PCIBus, 0);

    /* The first function on bus 0 with an interrupt pin and a line the
     * 8259 pair can route (1-15). */
    for (device = 0; device < PCI_MAX_DEVICES && !found; device++) {
        for (function = 0; function < PCI_MAX_FUNCTION && !found; function++) {
            slot.u.AsULONG = 0;
            slot.u.bits.DeviceNumber = device;
            slot.u.bits.FunctionNumber = function;
            got = HalGetBusData(PCIConfiguration, 0, slot.u.AsULONG, &config, PCI_COMMON_HDR_LENGTH);
            if (got < PCI_COMMON_HDR_LENGTH || config.VendorID == PCI_INVALID_VENDORID) {
                if (function == 0) {
                    break;
                }
                continue;
            }
            if ((config.HeaderType & 0x7F) == PCI_DEVICE_TYPE && config.u.type0.InterruptPin != 0
                && config.u.type0.InterruptLine >= 1 && config.u.type0.InterruptLine <= 15) {
                found = 1;
                line_number = config.u.type0.InterruptLine;
            }
            if (function == 0 && !(config.HeaderType & PCI_MULTIFUNCTION)) {
                break;
            }
        }
    }
    line("a device on bus 0 with an interrupt line 1-15: %s", yesno(found));
    if (!found) {
        return;
    }
    v = get_vector(PCIBus, 0, line_number);
    isa = get_vector(Isa, 0, line_number);
    line("HalGetInterruptVector(PCIBus, 0, its line): vector = 0x30 + line: %s, IRQL = 27 - line: %s, "
         "IRQL = 28 - line: %s", yesno(v.vector == 0x30u + line_number), yesno(v.irql == 27 - line_number),
         yesno(v.irql == 28 - line_number));
    line("  the same vector and IRQL as Isa's for the line: %s, affinity=%s",
         yesno(v.vector == isa.vector && v.irql == isa.irql), affinity_text(v.affinity));
}

/* Buses and bus types the machine does not have. */
static void sec_absent(void)
{
    vector_t v;

    v = get_vector(PCIBus, 255, 5);
    line("PCIBus bus 255 level 5: vector=0x%02lX IRQL=%s affinity=%s", v.vector, irql_text(v.irql),
         affinity_text(v.affinity));
    v = get_vector(Isa, 1, 5);
    line("Isa bus 1 level 5: vector=0x%02lX IRQL=%s affinity=%s", v.vector, irql_text(v.irql),
         affinity_text(v.affinity));
    v = get_vector(Eisa, 0, 5);
    line("Eisa bus 0 level 5: vector=0x%02lX IRQL=%s affinity=%s", v.vector, irql_text(v.irql),
         affinity_text(v.affinity));
    v = get_vector(MicroChannel, 0, 5);
    line("MicroChannel bus 0 level 5: vector=0x%02lX IRQL=%s affinity=%s", v.vector, irql_text(v.irql),
         affinity_text(v.affinity));
}

static const f2kd_section_t sections[] = {
    { "isa", sec_isa },
    { "internal", sec_internal },
    { "pci", sec_pci },
    { "absent", sec_absent },
    { NULL, NULL }
};

F2KD_FIXTURE(sections, NULL, NULL, NULL, NULL)
