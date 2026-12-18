/*
 * halportw - hal.dll's wide port writes, from a driver: WRITE_PORT_USHORT,
 * WRITE_PORT_ULONG and their BUFFER forms, over the CMOS/RTC index port.
 * The program is the companion of halportw.sys (built beside it from
 * halportwsys.c, common/f2kd.h), which runs each section; the program
 * loads it, prints what it returns, and unloads it (common/f2kdhost.h).
 *
 * A wide write at 0x70 puts its low byte on the index port and its
 * following bytes on the data port (and the extended pair), so every
 * value written is CONSTRUCTED to be state-preserving: index-position
 * bytes re-select status register D (0x0D, NMI bit clear) and
 * data-position bytes carry the register's own current value, read
 * first. No read-back value is ever written (the index port does not
 * read back the index on the capture machine or on QEMU). Nothing else
 * is written, and only relations print - register D and the extended
 * data port read the same after each write - never a port's value.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   wide     WRITE_PORT_USHORT and WRITE_PORT_ULONG with constructed
 *            same-value words/dwords: register D read the same after,
 *            and (after the dword) the extended data port reads the
 *            same after
 *   widebuf  WRITE_PORT_BUFFER_USHORT (3 values) and
 *            WRITE_PORT_BUFFER_ULONG (2 values) with the same
 *            construction, then each with a count of 0: register D read
 *            the same after, and (after the dword buffer) the extended
 *            data port reads the same after
 *
 * Build (real Windows 2000 machine, MSVC 6 and the Windows 2000 DDK;
 * tests\build.bat halportw):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% halportw.c advapi32.lib
 *   and halportw.sys from halportwsys.c (tests\build.bat's :kernelmode)
 */

#define F2KD_NAME "halportw"
#include "../common/f2kt.h"
#include "../common/f2kdhost.h"

F2KD_SECTION(wide)
F2KD_SECTION(widebuf)

static const section_t sections[] = {
    { "wide", sec_wide, F2KT_ALWAYS },
    { "widebuf", sec_widebuf, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("halportw", sections, argc, argv);
}
