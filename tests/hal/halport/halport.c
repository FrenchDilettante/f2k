/*
 * halport - hal.dll's port access routines, from a driver: READ_PORT_UCHAR,
 * READ_PORT_USHORT, READ_PORT_ULONG and their BUFFER forms, and
 * WRITE_PORT_UCHAR and WRITE_PORT_BUFFER_UCHAR, over the CMOS/RTC index
 * and data ports. The program is the companion of halport.sys (built
 * beside it from halportsys.c, common/f2kd.h), which runs each section;
 * the program loads it, prints what it returns, and unloads it
 * (common/f2kdhost.h).
 *
 * Every probe stays inside what the RTC documents as side-effect free:
 * the index port only selects a register (every index written is below
 * 0x80, so the NMI-enable bit is untouched), the data port is only read,
 * and only with status register D selected - a read-only register;
 * register C, whose read clears the RTC's interrupt flags, is never
 * selected. No data port is ever written. A port's value never prints,
 * and no read-back or byte-composition claim prints either: those are
 * the port model's behavior, not the HAL contract's, and the capture
 * machine's and QEMU's models were probed and disagree on them. Only
 * relations between reads print.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   read     READ_PORT_UCHAR/USHORT/ULONG over the index and data ports:
 *            the same value on two reads
 *   readbuf  READ_PORT_BUFFER_UCHAR/USHORT/ULONG: every element the
 *            single read of the same width's (the port does not
 *            advance), the bytes past the count untouched, a count of 0
 *            leaving the buffer untouched
 *   write    WRITE_PORT_UCHAR and WRITE_PORT_BUFFER_UCHAR as index
 *            selects only: status register D read the same after each
 *            probe, a count of 0 included
 *
 * Build (real Windows 2000 machine, MSVC 6 and the Windows 2000 DDK;
 * tests\build.bat halport):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% halport.c advapi32.lib
 *   and halport.sys from halportsys.c (tests\build.bat's :kernelmode)
 */

#define F2KD_NAME "halport"
#include "../common/f2kt.h"
#include "../common/f2kdhost.h"

F2KD_SECTION(read)
F2KD_SECTION(readbuf)
F2KD_SECTION(write)

static const section_t sections[] = {
    { "read", sec_read, F2KT_ALWAYS },
    { "readbuf", sec_readbuf, F2KT_ALWAYS },
    { "write", sec_write, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("halport", sections, argc, argv);
}
