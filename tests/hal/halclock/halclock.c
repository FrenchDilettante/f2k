/*
 * halclock - hal.dll's clock routines, from a driver: HalQueryRealTimeClock
 * (the CMOS clock's date and time) and HalSetTimeIncrement (the interval
 * clock's rate), with ntoskrnl's KeQueryTimeIncrement beside them. The
 * program is the companion of halclock.sys (built beside it from
 * halclocksys.c, common/f2kd.h), which runs each section; the program
 * loads it, prints what it returns, and unloads it (common/f2kdhost.h).
 *
 * HalQueryRealTimeClock only reads the clock; its fields print as
 * verdicts (written, in range), never as values - the capture's date is
 * its own. HalSetTimeIncrement reprograms the interval timer, so the
 * section asks only for the increment in effect and twice it, restoring
 * the increment in effect at once; what each call returns and what
 * KeQueryTimeIncrement answers after it are the pins. The CMOS is never
 * written.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   rtc        HalQueryRealTimeClock: the return, and each TIME_FIELDS
 *             field written (past a sentinel) and in its range
 *   increment  KeQueryTimeIncrement in its band; HalSetTimeIncrement of
 *             the increment in effect (the rate unchanged), of twice it,
 *             and of the increment in effect again to restore: what each
 *             returns and what KeQueryTimeIncrement answers after
 *
 * Build (real Windows 2000 machine, MSVC 6 and the Windows 2000 DDK;
 * tests\build.bat halclock):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% halclock.c advapi32.lib
 *   and halclock.sys from halclocksys.c (tests\build.bat's :kernelmode)
 */

#define F2KD_NAME "halclock"
#include "../common/f2kt.h"
#include "../common/f2kdhost.h"

F2KD_SECTION(rtc)
F2KD_SECTION(increment)

static const section_t sections[] = {
    { "rtc", sec_rtc, F2KT_ALWAYS },
    { "increment", sec_increment, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("halclock", sections, argc, argv);
}
