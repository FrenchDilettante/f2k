/*
 * halclocksys.c - halclock's driver, halclock.sys: hal.dll's clock
 * routines, HalQueryRealTimeClock (the CMOS clock's date and time) and
 * HalSetTimeIncrement (the interval clock's rate), with ntoskrnl's
 * KeQueryTimeIncrement beside them. halclock.c, the companion program,
 * describes the sections (common/f2kd.h, the protocol).
 *
 * The two routines sit outside the ntddk extract of the HAL contract
 * header, so they are declared here as that header declares them:
 * NTHALAPI (imported, stdcall under /Gz), from hal.dll. If the DDK's
 * own headers declare them too, the declarations are identical.
 *
 * HalQueryRealTimeClock only reads the clock. The fields are armed
 * with a sentinel first, so a line shows which ones the call writes;
 * the values themselves never print (the capture's date is its own) -
 * only that each field is written and in its range, and the return.
 *
 * HalSetTimeIncrement reprograms the interval timer, so the section
 * asks only for rates that are valid on any machine: the increment in
 * effect (KeQueryTimeIncrement's, so the rate does not change), then
 * twice it, then the increment in effect again to restore it. The twice
 * rate holds for the few microseconds between two calls; both rates
 * give a timer divisor inside 16 bits. What each call returns and what
 * KeQueryTimeIncrement answers after it are the pins. Nothing else
 * about the clock is touched, and the CMOS is never written.
 *
 * Build: tests\build.bat halclock (its :kernelmode label: cl /Gz ...
 * halclocksys.c, link /DRIVER ... hal.lib ntoskrnl.lib /OUT:halclock.sys)
 */

#define F2KD_NAME "halclock"
#include "../common/f2kd.h"

NTHALAPI BOOLEAN HalQueryRealTimeClock(PTIME_FIELDS TimeFields);
NTHALAPI ULONG HalSetTimeIncrement(ULONG DesiredIncrement);

#define ARMED 0xA5
#define SENTINEL 0xA5A5

static void sec_rtc(void)
{
    TIME_FIELDS t;
    BOOLEAN ok;

    RtlFillMemory(&t, sizeof t, ARMED);
    ok = HalQueryRealTimeClock(&t);
    line("HalQueryRealTimeClock: true: %s", yesno(ok == TRUE));
    line("  the year written: %s, in 1980-2099: %s, the month written: %s, in 1-12: %s",
         yesno(t.Year != SENTINEL), yesno(t.Year >= 1980 && t.Year <= 2099),
         yesno(t.Month != SENTINEL), yesno(t.Month >= 1 && t.Month <= 12));
    line("  the day written: %s, in 1-31: %s, the hour written: %s, in 0-23: %s",
         yesno(t.Day != SENTINEL), yesno(t.Day >= 1 && t.Day <= 31),
         yesno(t.Hour != SENTINEL), yesno(t.Hour <= 23));
    line("  the minute written: %s, in 0-59: %s, the second written: %s, in 0-59: %s",
         yesno(t.Minute != SENTINEL), yesno(t.Minute <= 59),
         yesno(t.Second != SENTINEL), yesno(t.Second <= 59));
    line("  the milliseconds written: %s, in 0-999: %s, the weekday written: %s, in 0-6: %s",
         yesno(t.Milliseconds != SENTINEL), yesno(t.Milliseconds <= 999),
         yesno(t.Weekday != SENTINEL), yesno(t.Weekday <= 6));
}

static void sec_increment(void)
{
    ULONG current;
    ULONG returned;
    ULONG after;

    current = KeQueryTimeIncrement();
    line("KeQueryTimeIncrement: in 1-20 ms (10000-200000 units of 100 ns): %s",
         yesno(current >= 10000 && current <= 200000));

    /* The increment in effect, asked for again: the rate does not
     * change. */
    returned = HalSetTimeIncrement(current);
    after = KeQueryTimeIncrement();
    line("HalSetTimeIncrement(the increment in effect): returned it: %s, KeQueryTimeIncrement unchanged: %s",
         yesno(returned == current), yesno(after == current));

    /* Twice the increment, then straight back: the rate changes for the
     * few microseconds between the calls and is restored. */
    returned = HalSetTimeIncrement(current * 2);
    after = KeQueryTimeIncrement();
    line("HalSetTimeIncrement(twice the increment): returned twice: %s, returned the increment in effect: %s",
         yesno(returned == current * 2), yesno(returned == current));
    line("  KeQueryTimeIncrement after: twice: %s, unchanged: %s",
         yesno(after == current * 2), yesno(after == current));

    returned = HalSetTimeIncrement(current);
    after = KeQueryTimeIncrement();
    line("HalSetTimeIncrement(the increment in effect, restoring): returned it: %s, KeQueryTimeIncrement restored: %s",
         yesno(returned == current), yesno(after == current));
}

static const f2kd_section_t sections[] = {
    { "rtc", sec_rtc },
    { "increment", sec_increment },
    { NULL, NULL }
};

F2KD_FIXTURE(sections, NULL, NULL, NULL, NULL)
