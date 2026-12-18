/*
 * halclock - hal.dll's clock routines, from a driver: HalQueryRealTimeClock
 * (the CMOS clock's date and time), HalSetTimeIncrement (the interval
 * clock's rate) and HalSetRealTimeClock (the CMOS clock written back the
 * fields just read), with ntoskrnl's KeQueryTimeIncrement beside them. The
 * program is the companion of halclock.sys (built beside it from
 * halclocksys.c, common/f2kd.h), which runs each section; the program
 * loads it, prints what it returns, and unloads it (common/f2kdhost.h).
 *
 * HalQueryRealTimeClock only reads the clock; its fields print as
 * verdicts (written, in range), never as values - the capture's date is
 * its own. HalSetTimeIncrement reprograms the interval timer, so the
 * section asks only for the increment in effect and twice it, restoring
 * the increment in effect at once; what each call returns and what
 * KeQueryTimeIncrement answers after it are the pins. HalSetRealTimeClock
 * writes the CMOS, so its section only sets back the fields just read and
 * verified in range, then checks the clock reads the same or one second
 * later; the invalid-fields red path stays unprobed.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   rtc        HalQueryRealTimeClock: the return, and each TIME_FIELDS
 *             field written (past a sentinel) and in its range
 *   increment  KeQueryTimeIncrement in its band; HalSetTimeIncrement of
 *             the increment in effect (the rate unchanged), of twice it,
 *             and of the increment in effect again to restore: what each
 *             returns and what KeQueryTimeIncrement answers after
 *   rtcset     HalQueryRealTimeClock, HalSetRealTimeClock of the fields
 *             just read (validated in range first), HalQueryRealTimeClock
 *             again: the returns, and the clock the same after or one
 *             second later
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
F2KD_SECTION(rtcset)

static const section_t sections[] = {
    { "rtc", sec_rtc, F2KT_ALWAYS },
    { "increment", sec_increment, F2KT_ALWAYS },
    { "rtcset", sec_rtcset, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("halclock", sections, argc, argv);
}
