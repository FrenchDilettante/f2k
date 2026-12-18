/*
 * halclocksys.c - halclock's driver, halclock.sys: hal.dll's clock
 * routines, HalQueryRealTimeClock (the CMOS clock's date and time),
 * HalSetTimeIncrement (the interval clock's rate) and HalSetRealTimeClock
 * (the CMOS clock written back the fields just read), with ntoskrnl's
 * KeQueryTimeIncrement beside them. halclock.c, the companion program,
 * describes the sections (common/f2kd.h, the protocol).
 *
 * The three routines sit outside the ntddk extract of the HAL contract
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
 * about the clock is touched by this section, and it never writes the
 * CMOS.
 *
 * HalSetRealTimeClock writes the CMOS clock, so the rtcset section uses
 * only the read-back-same-fields shape: it reads the clock, validates
 * the fields read, sets the same fields back and reads the clock again,
 * printing whether the clock reads the same or one second later. The
 * write moves the clock by under a second and nothing here depends on
 * the wall-clock; the invalid-fields red path stays unprobed. The
 * fields are validated before they go back, so nothing unreadable is
 * ever written to the CMOS, and the reading is armed with a sentinel
 * first so a call that wrote nothing fails the validation instead of
 * sending sentinel bytes to the clock chip.
 *
 * Build: tests\build.bat halclock (its :kernelmode label: cl /Gz ...
 * halclocksys.c, link /DRIVER ... hal.lib ntoskrnl.lib /OUT:halclock.sys)
 */

#define F2KD_NAME "halclock"
#include "../common/f2kd.h"

NTHALAPI BOOLEAN HalQueryRealTimeClock(PTIME_FIELDS TimeFields);
NTHALAPI ULONG HalSetTimeIncrement(ULONG DesiredIncrement);
NTHALAPI BOOLEAN HalSetRealTimeClock(PTIME_FIELDS TimeFields);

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

/* The fields of a clock reading are fit to write back to the CMOS: every
 * field the set takes is in its range (the sentinel-armed unread fields
 * fail here, so a call that wrote nothing is never set back). */
static int fields_in_range(TIME_FIELDS *t)
{
    return t->Year >= 1980 && t->Year <= 2099
        && t->Month >= 1 && t->Month <= 12
        && t->Day >= 1 && t->Day <= 31
        && t->Hour <= 23 && t->Minute <= 59 && t->Second <= 59
        && t->Milliseconds <= 999 && t->Weekday <= 6;
}

static int days_in_month(int year, int month)
{
    static const int days[] = { 31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31 };
    int d = days[month - 1];

    if (month == 2 && year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)) {
        d = 29;
    }
    return d;
}

static void next_day(int *year, int *month, int *day)
{
    if (++*day > days_in_month(*year, *month)) {
        *day = 1;
        if (++*month > 12) {
            *month = 1;
            ++*year;
        }
    }
}

/* Two readings of the clock compare as the same moment or one second
 * apart, with the midnight rollover folded in: the same date and a
 * seconds-of-day difference of 0 or 1, or 23:59:59 followed by 00:00:00
 * on the next day. Milliseconds and weekday are not compared (the clock
 * chip keeps no sub-second field and recomputes the weekday). */
static int same_or_one_second_later(TIME_FIELDS *before, TIME_FIELDS *after)
{
    long b;
    long a;
    int y;
    int m;
    int d;

    if (!fields_in_range(before) || !fields_in_range(after)) {
        return 0;
    }
    if (before->Year == after->Year && before->Month == after->Month
        && before->Day == after->Day) {
        b = before->Hour * 3600L + before->Minute * 60L + before->Second;
        a = after->Hour * 3600L + after->Minute * 60L + after->Second;
        return a - b == 0 || a - b == 1;
    }
    if (before->Hour == 23 && before->Minute == 59 && before->Second == 59
        && after->Hour == 0 && after->Minute == 0 && after->Second == 0) {
        y = before->Year;
        m = before->Month;
        d = before->Day;
        next_day(&y, &m, &d);
        return y == after->Year && m == after->Month && d == after->Day;
    }
    return 0;
}

static void sec_rtcset(void)
{
    TIME_FIELDS before;
    TIME_FIELDS after;
    BOOLEAN ok;
    BOOLEAN set;
    int valid;

    /* Read the clock, set the same fields back, read it again. The write
     * moves the clock by under a second; nothing here depends on the
     * wall-clock. */
    RtlFillMemory(&before, sizeof before, ARMED);
    ok = HalQueryRealTimeClock(&before);
    line("HalQueryRealTimeClock (before): true: %s", yesno(ok == TRUE));
    if (ok != TRUE) {
        return;
    }
    valid = fields_in_range(&before);
    line("  the fields read in range to set back: %s", yesno(valid));
    if (!valid) {
        return;
    }
    set = HalSetRealTimeClock(&before);
    line("HalSetRealTimeClock(the fields just read): true: %s", yesno(set == TRUE));

    RtlFillMemory(&after, sizeof after, ARMED);
    ok = HalQueryRealTimeClock(&after);
    line("HalQueryRealTimeClock (after): true: %s", yesno(ok == TRUE));
    if (ok != TRUE) {
        return;
    }
    line("  the clock reads the same after or one second later: %s",
         yesno(same_or_one_second_later(&before, &after)));
}

static const f2kd_section_t sections[] = {
    { "rtc", sec_rtc },
    { "increment", sec_increment },
    { "rtcset", sec_rtcset },
    { NULL, NULL }
};

F2KD_FIXTURE(sections, NULL, NULL, NULL, NULL)
