/*
 * halbus - hal.dll's bus data routines, from a driver: HalGetBusData,
 * HalGetBusDataByOffset and HalSetBusDataByOffset over PCI configuration
 * space (the slot a PCI_SLOT_NUMBER built from its bit fields), and
 * HalGetBusData over the CMOS. The program is the companion of
 * halbus.sys (built beside it from halbussys.c, common/f2kd.h), which
 * runs each section; the program loads it, prints what it returns, and
 * unloads it (common/f2kdhost.h).
 *
 * VirtualBox's and QEMU's PCI devices differ (ids, slots, how many): a
 * section picks its device by what it is and prints whether there is
 * one, the routines' return values and relations between the bytes they
 * read. Before each read the buffer is filled with 0xA5, so a line shows
 * whether bytes past the returned length were written.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   slot     PCI_SLOT_NUMBER's AsULONG for (device 3, function 5) and
 *            (31, 7); the first multi-function device on bus 0 with a
 *            function past 0: whether its function differs from function
 *            0, and whether reading at AsULONG = device << 3 | function,
 *            and with a Reserved bit set, reads that function
 *   present  the first device on bus 0: HalGetBusData of 0, 2, 4, 64,
 *            255, 256 and 512 bytes, and HalGetBusDataByOffset at offsets
 *            and lengths inside, across and past the 256 bytes: the
 *            returns, the bytes past them untouched, the bytes the same
 *            as HalGetBusData's
 *   absent   the first empty slot on bus 0 (HalGetBusData's return and
 *            VendorID, HalGetBusDataByOffset's), function 1 of the first
 *            single-function device, and bus 255
 *   cmos     HalGetBusData over Cmos bus 0 (offsets 0x00-0x40, within and
 *            across 0x40) and bus 1: the returns; status register D's
 *            valid bit; HalGetBusDataByOffset over Cmos
 *   write    HalSetBusDataByOffset on the Interrupt Line register (0x3C)
 *            of the first function with an interrupt pin, changed and
 *            restored, each read back; its VendorID (read-only) written
 *            back unchanged; offset 256; 0 bytes; an empty slot; bus 255
 *
 * Build (real Windows 2000 machine, MSVC 6 and the Windows 2000 DDK;
 * tests\build.bat halbus):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% halbus.c advapi32.lib
 *   and halbus.sys from halbussys.c (tests\build.bat's :kernelmode)
 */

#define F2KD_NAME "halbus"
#include "../common/f2kt.h"
#include "../common/f2kdhost.h"

F2KD_SECTION(slot)
F2KD_SECTION(present)
F2KD_SECTION(absent)
F2KD_SECTION(cmos)
F2KD_SECTION(write)

static const section_t sections[] = {
    { "slot", sec_slot, F2KT_ALWAYS },
    { "present", sec_present, F2KT_ALWAYS },
    { "absent", sec_absent, F2KT_ALWAYS },
    { "cmos", sec_cmos, F2KT_ALWAYS },
    { "write", sec_write, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("halbus", sections, argc, argv);
}
