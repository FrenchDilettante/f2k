/*
 * timingsys.c - timing's driver, timing.sys: the HAL's timing answers,
 * ntoskrnl's KeQueryTimeIncrement and KeQueryTickCount, and hal.dll's
 * KeQueryPerformanceCounter and KeStallExecutionProcessor. timing.c, the
 * companion program, describes the sections (common/f2kd.h, the
 * protocol).
 *
 * Every measurement runs at PASSIVE_LEVEL, every loop bounded by the
 * counter (two seconds at most). Times are compared with 64-bit products
 * only (UInt32x32To64), and the values printed on masked lines are
 * divided by div64() below, in 32-bit steps: the driver needs no run-time
 * library helper (_aulldiv, _allmul), which F2K's ntoskrnl may lack.
 *
 * Build: tests\build.bat timing (its :kernelmode label: cl /Gz ...
 * timingsys.c, link /DRIVER ... ntoskrnl.lib hal.lib /OUT:timing.sys)
 */

#define F2KD_NAME "timing"
#include "../common/f2kd.h"

/* How many steps of the tick count the tick section measures. */
#define TICKS 10

/* A 64-bit value over a 32-bit divisor, the quotient 0xFFFFFFFF when it
 * does not fit 32 bits (or the divisor is 0): restoring division a bit
 * at a time, on ULONGs alone. */
static ULONG div64(ULONGLONG value, ULONG divisor)
{
    ULARGE_INTEGER n;
    ULONG rest;
    ULONG low;
    ULONG quotient = 0;
    int i;

    n.QuadPart = value;
    if (divisor == 0 || n.HighPart >= divisor) {
        return 0xFFFFFFFFul;
    }
    rest = n.HighPart;
    low = n.LowPart;
    for (i = 0; i < 32; i++) {
        ULONG carry = rest & 0x80000000ul;

        rest = (rest << 1) | (low >> 31);
        low <<= 1;
        quotient <<= 1;
        if (carry || rest >= divisor) {
            rest -= divisor;
            quotient |= 1;
        }
    }
    return quotient;
}

/* The counter's frequency, 0 when it does not fit 32 bits (a line says
 * so). */
static ULONG frequency_of(void)
{
    LARGE_INTEGER frequency;

    KeQueryPerformanceCounter(&frequency);
    if (frequency.HighPart != 0 || frequency.LowPart == 0) {
        line("the counter's frequency fits 32 bits and is not 0: no");
        return 0;
    }
    return frequency.LowPart;
}

/* The counts since `start`, 0xFFFFFFFF past 32 bits. */
static ULONG counts_since(LARGE_INTEGER start)
{
    LARGE_INTEGER now = KeQueryPerformanceCounter(NULL);

    now.QuadPart -= start.QuadPart;
    return now.HighPart != 0 ? 0xFFFFFFFFul : now.LowPart;
}

static void sec_increment(void)
{
    ULONG increment = KeQueryTimeIncrement();

    line("KeQueryTimeIncrement: %lu (100 ns units)", increment);
    line("  10.0144 ms (100144): %s, 15.625 ms (156250): %s", yesno(increment == 100144),
         yesno(increment == 156250));
}

static void sec_counter(void)
{
    LARGE_INTEGER frequency, again;

    KeQueryPerformanceCounter(&frequency);
    KeQueryPerformanceCounter(&again);
    line("KeQueryPerformanceCounter: the frequency fits 32 bits: %s, the same on a second call: %s",
         yesno(frequency.HighPart == 0), yesno(again.QuadPart == frequency.QuadPart));
    line("  the ACPI PM timer's (3579545 Hz): %s, the 8254's (1193182 Hz): %s, over 100 MHz (a time-stamp "
         "counter's): %s", yesno(frequency.HighPart == 0 && frequency.LowPart == 3579545),
         yesno(frequency.HighPart == 0 && frequency.LowPart == 1193182),
         yesno(frequency.HighPart != 0 || frequency.LowPart > 100000000));
    line("the frequency: %lu Hz", frequency.LowPart);
}

static void sec_tick(void)
{
    LARGE_INTEGER t, start;
    ULONG increment = KeQueryTimeIncrement();
    ULONG frequency = frequency_of();
    ULONG limit;
    ULONG first, previous, counts;
    ULONG steps = 0;
    int one_at_a_time = 1;
    ULONGLONG by_counter;

    if (frequency == 0) {
        return;
    }
    limit = frequency * 2 > frequency ? frequency * 2 : 0xFFFFFFFFul;   /* two seconds of counts */

    /* A step's edge: the tick count read until it changes. */
    start = KeQueryPerformanceCounter(NULL);
    KeQueryTickCount(&t);
    first = t.LowPart;
    do {
        KeQueryTickCount(&t);
    } while (t.LowPart == first && counts_since(start) < limit);
    if (t.LowPart == first) {
        line("the tick count changed within two seconds: no");
        return;
    }

    /* Then TICKS steps, by the counter. */
    start = KeQueryPerformanceCounter(NULL);
    previous = t.LowPart;
    first = previous;
    while (steps < TICKS && counts_since(start) < limit) {
        KeQueryTickCount(&t);
        if (t.LowPart != previous) {
            one_at_a_time = one_at_a_time && t.LowPart - previous == 1;
            previous = t.LowPart;
            steps = previous - first;
        }
    }
    counts = counts_since(start);
    if (steps < TICKS) {
        line("%d steps of the tick count within two seconds: no (%lu)", TICKS, steps);
        return;
    }
    line("%d steps of the tick count: each one tick: %s", TICKS, yesno(one_at_a_time));

    /* Both in 100 ns units times the frequency, times 100: the counter's
     * time against TICKS increments, within 5% and within 1%. Each step
     * reads one more tick, so `steps` is TICKS here. */
    by_counter = UInt32x32To64(counts, 1000000000);
    line("  by the counter, within 5%% of %d times KeQueryTimeIncrement: %s, within 1%%: %s", TICKS,
         yesno(by_counter >= UInt32x32To64(steps * increment * 95, frequency)
               && by_counter <= UInt32x32To64(steps * increment * 105, frequency)),
         yesno(by_counter >= UInt32x32To64(steps * increment * 99, frequency)
               && by_counter <= UInt32x32To64(steps * increment * 101, frequency)));
    line("one tick by the counter: %lu (100 ns units)",
         div64(UInt32x32To64(counts, 10000000 / TICKS), frequency));
}

static void sec_stall(void)
{
    static const ULONG stalls[] = { 10, 100, 1000, 10000 };
    LARGE_INTEGER before;
    ULONG frequency = frequency_of();
    ULONG counts;
    ULONGLONG elapsed;
    ULONG i;

    if (frequency == 0) {
        return;
    }
    for (i = 0; i < sizeof stalls / sizeof stalls[0]; i++) {
        before = KeQueryPerformanceCounter(NULL);
        KeStallExecutionProcessor(stalls[i]);
        counts = counts_since(before);
        /* In counts times 1 000 000 (us times the frequency); two counts
         * of granularity below. */
        elapsed = UInt32x32To64(counts, 1000000);
        line("KeStallExecutionProcessor(%lu): at least the time asked: %s, within 1.1 times it + 20 us: %s, "
             "within 1.5 times it + 100 us: %s", stalls[i],
             yesno(elapsed + UInt32x32To64(2, 1000000) >= UInt32x32To64(stalls[i], frequency)),
             yesno(elapsed <= UInt32x32To64(stalls[i] + stalls[i] / 10 + 20, frequency)),
             yesno(elapsed <= UInt32x32To64(stalls[i] + stalls[i] / 2 + 100, frequency)));
        line("  it took %lu us", div64(elapsed, frequency));
    }
}

static const f2kd_section_t sections[] = {
    { "increment", sec_increment },
    { "counter", sec_counter },
    { "tick", sec_tick },
    { "stall", sec_stall },
    { NULL, NULL }
};

F2KD_FIXTURE(sections, NULL, NULL, NULL, NULL)
