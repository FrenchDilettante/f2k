/*
 * irqlsys.c - irql's driver, irql.sys: hal.dll's IRQL, spin lock and
 * timing routines, and ntoskrnl's beside them. irql.c, the companion
 * program, describes the sections (common/f2kd.h, the protocol).
 *
 * The routines are called through the DDK's own names: on x86,
 * KeRaiseIrql, KeLowerIrql, KeAcquireSpinLock and KeReleaseSpinLock are
 * macros over hal.dll's fastcall KfRaiseIrql, KfLowerIrql,
 * KfAcquireSpinLock and KfReleaseSpinLock, KeAcquireSpinLockAtDpcLevel
 * and KeReleaseSpinLockFromDpcLevel over ntoskrnl's
 * KefAcquireSpinLockAtDpcLevel and KefReleaseSpinLockFromDpcLevel, and
 * KeQueryTickCount reads ntoskrnl's KeTickCount; whatever the DDK binds
 * is what the import table shows.
 *
 * Values taken at a raised IRQL are kept in locals and printed once the
 * IRQL is back at PASSIVE_LEVEL (line() formats through ntoskrnl's
 * _vsnprintf, which must not run above DISPATCH_LEVEL). Timings print as
 * verdicts against bands, with 64-bit products only (UInt32x32To64: no
 * run-time library division); the counter's frequency and the time
 * increment, the capture machine's HAL's own, also print as values, on
 * lines fixture.toml masks.
 *
 * Build: tests\build.bat irql (its :kernelmode label: cl /Gz ... irqlsys.c,
 * link /DRIVER ... hal.lib ntoskrnl.lib /OUT:irql.sys)
 */

#define F2KD_NAME "irql"
#include "../common/f2kd.h"

/* --- IRQL ------------------------------------------------------------ */

static void sec_irql(void)
{
    KIRQL at_start;
    KIRQL old_apc, old_dispatch, old_same, old_device, old_high;
    KIRQL at_apc, at_dispatch, at_same, at_device, at_high;
    KIRQL back_device, back_same, back_dispatch, back_apc, back_passive;
    KIRQL to_dpc, at_dpc, after_dpc, apc_old, to_dpc_from_apc, at_dpc_from_apc;
    KIRQL old_profile, at_profile, old_clock, at_clock, after_levels;

    at_start = KeGetCurrentIrql();
    KeRaiseIrql(APC_LEVEL, &old_apc);
    at_apc = KeGetCurrentIrql();
    KeRaiseIrql(DISPATCH_LEVEL, &old_dispatch);
    at_dispatch = KeGetCurrentIrql();
    KeRaiseIrql(DISPATCH_LEVEL, &old_same);
    at_same = KeGetCurrentIrql();
    KeRaiseIrql(12, &old_device);
    at_device = KeGetCurrentIrql();
    KeRaiseIrql(HIGH_LEVEL, &old_high);
    at_high = KeGetCurrentIrql();
    KeLowerIrql(old_high);
    back_device = KeGetCurrentIrql();
    KeLowerIrql(old_device);
    back_same = KeGetCurrentIrql();
    KeLowerIrql(old_same);
    back_dispatch = KeGetCurrentIrql();
    KeLowerIrql(old_dispatch);
    back_apc = KeGetCurrentIrql();
    KeLowerIrql(old_apc);
    back_passive = KeGetCurrentIrql();

    line("KeGetCurrentIrql at the dispatch: %u", at_start);
    line("KeRaiseIrql(APC_LEVEL): old=%u, IRQL=%u", old_apc, at_apc);
    line("KeRaiseIrql(DISPATCH_LEVEL): old=%u, IRQL=%u", old_dispatch, at_dispatch);
    line("KeRaiseIrql(DISPATCH_LEVEL), at it: old=%u, IRQL=%u", old_same, at_same);
    line("KeRaiseIrql(12): old=%u, IRQL=%u", old_device, at_device);
    line("KeRaiseIrql(HIGH_LEVEL): old=%u, IRQL=%u", old_high, at_high);
    line("KeLowerIrql back, step by step: %u %u %u %u %u", back_device, back_same, back_dispatch, back_apc,
         back_passive);

    to_dpc = KeRaiseIrqlToDpcLevel();
    at_dpc = KeGetCurrentIrql();
    KeLowerIrql(to_dpc);
    after_dpc = KeGetCurrentIrql();
    KeRaiseIrql(APC_LEVEL, &apc_old);
    to_dpc_from_apc = KeRaiseIrqlToDpcLevel();
    at_dpc_from_apc = KeGetCurrentIrql();
    KeLowerIrql(to_dpc_from_apc);
    KeLowerIrql(apc_old);
    line("KeRaiseIrqlToDpcLevel: old=%u, IRQL=%u; KeLowerIrql(old): IRQL=%u", to_dpc, at_dpc, after_dpc);
    line("KeRaiseIrqlToDpcLevel at APC_LEVEL: old=%u, IRQL=%u", to_dpc_from_apc, at_dpc_from_apc);

    KeRaiseIrql(PROFILE_LEVEL, &old_profile);
    at_profile = KeGetCurrentIrql();
    KeLowerIrql(old_profile);
    KeRaiseIrql(CLOCK2_LEVEL, &old_clock);
    at_clock = KeGetCurrentIrql();
    KeLowerIrql(old_clock);
    after_levels = KeGetCurrentIrql();
    line("KeRaiseIrql(PROFILE_LEVEL=%d): old=%u, IRQL=%u", PROFILE_LEVEL, old_profile, at_profile);
    line("KeRaiseIrql(CLOCK2_LEVEL=%d): old=%u, IRQL=%u; back: %u", CLOCK2_LEVEL, old_clock, at_clock,
         after_levels);
}

/* --- Spin locks ------------------------------------------------------ */

static void sec_spinlock(void)
{
    KSPIN_LOCK lock;
    KSPIN_LOCK second;
    ULONG initialized, held, released;
    KIRQL old, at, after;
    KIRQL apc, apc_old, apc_at, apc_after;
    KIRQL dpc, dpc_old, dpc_at, dpc_after, at_dpc_level, after_dpc_level, back;
    KIRQL first_old, second_old, nested_at, nested_after_second, nested_after;

    lock = (KSPIN_LOCK)0xF2F2F2F2;
    KeInitializeSpinLock(&lock);
    initialized = (ULONG)lock;
    KeAcquireSpinLock(&lock, &old);
    at = KeGetCurrentIrql();
    held = (ULONG)lock;
    KeReleaseSpinLock(&lock, old);
    after = KeGetCurrentIrql();
    released = (ULONG)lock;
    line("KeInitializeSpinLock: the lock word is 0: %s", yesno(initialized == 0));
    line("KeAcquireSpinLock at PASSIVE_LEVEL: old=%u, IRQL=%u", old, at);
    line("the lock word while held: nonzero: %s", yesno(held != 0));
    line("KeReleaseSpinLock: IRQL=%u, the lock word 0 again: %s", after, yesno(released == 0));

    KeRaiseIrql(APC_LEVEL, &apc);
    KeAcquireSpinLock(&lock, &apc_old);
    apc_at = KeGetCurrentIrql();
    KeReleaseSpinLock(&lock, apc_old);
    apc_after = KeGetCurrentIrql();
    KeLowerIrql(apc);
    line("KeAcquireSpinLock at APC_LEVEL: old=%u, IRQL=%u; released: IRQL=%u", apc_old, apc_at, apc_after);

    KeRaiseIrql(DISPATCH_LEVEL, &dpc);
    KeAcquireSpinLock(&lock, &dpc_old);
    dpc_at = KeGetCurrentIrql();
    KeReleaseSpinLock(&lock, dpc_old);
    dpc_after = KeGetCurrentIrql();
    KeAcquireSpinLockAtDpcLevel(&lock);
    at_dpc_level = KeGetCurrentIrql();
    KeReleaseSpinLockFromDpcLevel(&lock);
    after_dpc_level = KeGetCurrentIrql();
    KeLowerIrql(dpc);
    back = KeGetCurrentIrql();
    line("KeAcquireSpinLock at DISPATCH_LEVEL: old=%u, IRQL=%u; released: IRQL=%u", dpc_old, dpc_at, dpc_after);
    line("KeAcquireSpinLockAtDpcLevel: IRQL=%u; KeReleaseSpinLockFromDpcLevel: IRQL=%u; lowered: %u", at_dpc_level,
         after_dpc_level, back);

    KeInitializeSpinLock(&second);
    KeAcquireSpinLock(&lock, &first_old);
    KeAcquireSpinLock(&second, &second_old);
    nested_at = KeGetCurrentIrql();
    KeReleaseSpinLock(&second, second_old);
    nested_after_second = KeGetCurrentIrql();
    KeReleaseSpinLock(&lock, first_old);
    nested_after = KeGetCurrentIrql();
    line("two locks: old=%u then old=%u, IRQL=%u; the second released: IRQL=%u; the first: IRQL=%u", first_old,
         second_old, nested_at, nested_after_second, nested_after);
}

/* --- Timing ---------------------------------------------------------- */

/* A 100 ms wait at PASSIVE_LEVEL. */
static void wait_100ms(void)
{
    LARGE_INTEGER interval;

    interval.QuadPart = -1000000;   /* 100 ms, relative, in 100 ns units */
    KeDelayExecutionThread(KernelMode, FALSE, &interval);
}

static void sec_stall(void)
{
    static const ULONG stalls[] = { 0, 1, 50, 1000, 10000 };
    LARGE_INTEGER frequency;
    LARGE_INTEGER before, after;
    ULONGLONG elapsed, asked, slack, ceiling;
    ULONG i;

    KeQueryPerformanceCounter(&frequency);
    if (frequency.HighPart != 0 || frequency.LowPart == 0) {
        line("the counter's frequency fits 32 bits and is not 0: no");
        return;
    }
    for (i = 0; i < sizeof stalls / sizeof stalls[0]; i++) {
        before = KeQueryPerformanceCounter(NULL);
        KeStallExecutionProcessor(stalls[i]);
        after = KeQueryPerformanceCounter(NULL);
        after.QuadPart -= before.QuadPart;
        if (after.HighPart != 0) {
            line("KeStallExecutionProcessor(%lu): took past 32 bits of counts", stalls[i]);
            continue;
        }
        /* In counts times 1 000 000: what elapsed, what was asked, two
         * counts of granularity, and the ceiling (ten times the time
         * asked and 20 ms). */
        elapsed = UInt32x32To64(after.LowPart, 1000000);
        asked = UInt32x32To64(stalls[i], frequency.LowPart);
        slack = UInt32x32To64(2, 1000000);
        ceiling = UInt32x32To64(stalls[i] * 10 + 20000, frequency.LowPart);
        line("KeStallExecutionProcessor(%lu): at least the time asked: %s, under ten times it and 20 ms: %s",
             stalls[i], yesno(elapsed + slack >= asked), yesno(elapsed <= ceiling));
    }
}

static void sec_counter(void)
{
    LARGE_INTEGER frequency, again, previous, now, start, end;
    ULONG start_ticks[2], end_ticks[2];
    LARGE_INTEGER t0, t1;
    ULONG increment;
    ULONG ticks;
    ULONGLONG by_counter, by_ticks, tick_slack;
    int monotonic = 1;
    int i;

    KeQueryPerformanceCounter(&frequency);
    KeQueryPerformanceCounter(&again);
    line("KeQueryPerformanceCounter: the frequency at least 1 MHz: %s, the same on a second call: %s",
         yesno(frequency.HighPart != 0 || frequency.LowPart >= 1000000), yesno(again.QuadPart == frequency.QuadPart));
    line("the frequency: %lu Hz", frequency.LowPart);

    previous = KeQueryPerformanceCounter(NULL);
    for (i = 0; i < 1000; i++) {
        now = KeQueryPerformanceCounter(NULL);
        monotonic = monotonic && now.QuadPart >= previous.QuadPart;
        previous = now;
    }
    line("1000 reads: never backwards: %s", yesno(monotonic));

    increment = KeQueryTimeIncrement();
    KeQueryTickCount(&t0);
    start = KeQueryPerformanceCounter(NULL);
    wait_100ms();
    end = KeQueryPerformanceCounter(NULL);
    KeQueryTickCount(&t1);
    start_ticks[0] = t0.LowPart;
    end_ticks[0] = t1.LowPart;
    start_ticks[1] = (ULONG)t0.HighPart;
    end_ticks[1] = (ULONG)t1.HighPart;
    end.QuadPart -= start.QuadPart;
    ticks = end_ticks[0] - start_ticks[0];
    if (end.HighPart != 0 || frequency.HighPart != 0 || end_ticks[1] != start_ticks[1]) {
        line("a 100 ms wait: past 32 bits of counts or ticks");
        return;
    }
    /* Both in 100 ns units times the frequency. */
    by_counter = UInt32x32To64(end.LowPart, 10000000);
    by_ticks = UInt32x32To64(ticks * increment, frequency.LowPart);
    tick_slack = UInt32x32To64(2 * increment, frequency.LowPart);
    line("a 100 ms wait: the counter's time within half and twice the tick count's (two ticks' slack): %s",
         yesno(by_counter + by_counter + tick_slack >= by_ticks && by_counter <= by_ticks + by_ticks + tick_slack));
}

static void sec_ticks(void)
{
    LARGE_INTEGER t0, t1, t2;
    ULONG increment = KeQueryTimeIncrement();
    ULONG ticks;
    ULONG elapsed;

    line("KeQueryTimeIncrement: in 1-20 ms (10000-200000 units of 100 ns): %s",
         yesno(increment >= 10000 && increment <= 200000));
    line("the time increment: %lu", increment);

    KeQueryTickCount(&t0);
    KeQueryTickCount(&t1);
    wait_100ms();
    KeQueryTickCount(&t2);
    ticks = t2.LowPart - t0.LowPart;
    elapsed = ticks * increment;   /* 100 ns units: no overflow under 7 minutes */
    line("KeQueryTickCount twice at once: at most one tick apart: %s", yesno(t1.LowPart - t0.LowPart <= 1));
    line("KeQueryTickCount across a 100 ms wait: advanced: %s, by 80 ms - 1 s of ticks: %s", yesno(ticks > 0),
         yesno(elapsed >= 800000 && elapsed <= 10000000));
}

static const f2kd_section_t sections[] = {
    { "irql", sec_irql },
    { "spinlock", sec_spinlock },
    { "stall", sec_stall },
    { "counter", sec_counter },
    { "ticks", sec_ticks },
    { NULL, NULL }
};

F2KD_FIXTURE(sections, NULL, NULL, NULL, NULL)
