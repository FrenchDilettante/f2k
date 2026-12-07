/*
 * clock - msvcrt.dll's time calls that F2K's msvcrt has not
 * implemented: clock and difftime, ctime and asctime under a fixed
 * time zone, _time64, _ftime, _strdate and _strtime.
 *
 * Every one is reached through GetProcAddress on msvcrt.dll, so the
 * program still loads where the DLL lacks the export and prints "no
 * export" for it: on F2K each block fails until the export lands.
 *
 * Deterministic inputs only: the calendar conversions run over fixed
 * time_t values under TZ=GMT0, which the ctime section sets itself
 * (_putenv, then _tzset, both exports F2K's msvcrt has); _strdate and
 * _strtime take the current date, so only their shape is printed (the
 * length, whether every unit is a digit or a separator). clock is
 * CPU time, so only its order and its not-(-1) shape are printed.
 * Besides the functions under test, the program calls only exports
 * F2K's msvcrt already has (_putenv, _tzset, sprintf) and kernel32's
 * GetModuleHandleA and GetProcAddress. It creates no file.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   clock    clock() twice around a bounded loop: the second not
 *            before the first, neither (clock_t)-1; difftime of fixed
 *            doubles
 *   ctime    under TZ=GMT0: ctime of 946684800 and of 0 and of
 *            -1, asctime of fixed struct tm values, _time64 of the
 *            same, _ftime's struct _timeb fields, _strdate and
 *            _strtime's shapes
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat clock):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% clock.c
 */

#include "../common/f2kt.h"
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <sys/timeb.h>

/* An msvcrt.dll export's address, or NULL. */
static FARPROC crt_export(const char *name)
{
    HMODULE crt = GetModuleHandleA("msvcrt.dll");

    if (crt == NULL) {
        return NULL;
    }
    return GetProcAddress(crt, name);
}

/* A narrow string as printed: printable ASCII as itself, CR, LF and
 * any other byte escaped. */
static const char *qa(const char *s)
{
    static char bufs[8][128];
    static int next;
    char *b = bufs[next++ & 7];
    int len = 0;
    int i;

    if (s == NULL) {
        return "NULL";
    }
    for (i = 0; s[i] != 0 && len < (int)sizeof bufs[0] - 6; i++) {
        unsigned char c = (unsigned char)s[i];

        if (c == '\r') {
            len += sprintf(b + len, "\\r");
        } else if (c == '\n') {
            len += sprintf(b + len, "\\n");
        } else if (c >= 0x20 && c < 0x7F) {
            b[len++] = (char)c;
        } else {
            len += sprintf(b + len, "\\x%02X", c);
        }
    }
    b[len] = 0;
    return b;
}

typedef clock_t (__cdecl *clock_fn)(void);
typedef double (__cdecl *difftime_fn)(time_t t1, time_t t2);
typedef char *(__cdecl *ctime_fn)(const time_t *t);
typedef char *(__cdecl *asctime_fn)(const struct tm *t);
typedef __int64 (__cdecl *time64_fn)(__int64 *t);
typedef void (__cdecl *ftime_fn)(struct _timeb *tb);
typedef char *(__cdecl *strdate_fn)(char *buf);
typedef char *(__cdecl *strtime_fn)(char *buf);

/* --- clock --------------------------------------------------------- */

static void sec_clock(void)
{
    clock_fn p_clock = (clock_fn)crt_export("clock");
    difftime_fn p_difftime = (difftime_fn)crt_export("difftime");
    clock_t c1;
    clock_t c2;
    volatile long spin;

    line("msvcrt exports clock %s, difftime %s", yesno(p_clock != NULL), yesno(p_difftime != NULL));
    if (p_clock != NULL) {
        c1 = p_clock();
        for (spin = 0; spin < 100000L; spin++) {
        }
        c2 = p_clock();
        line("clock() twice around a bounded loop: first is not -1: %s, second not before first: %s",
             yesno(c1 != (clock_t)-1), yesno(c2 >= c1));
    }
    if (p_difftime != NULL) {
        line("difftime(1000, 997): %g", p_difftime((time_t)1000, (time_t)997));
        line("difftime(997, 1000): %g", p_difftime((time_t)997, (time_t)1000));
    }
}

/* --- ctime --------------------------------------------------------- */

/* Whether every character of `s` is a digit or one of "/ :". */
static int digits_and_seps(const char *s)
{
    int i;

    for (i = 0; s[i] != 0; i++) {
        if (!(s[i] >= '0' && s[i] <= '9') && s[i] != '/' && s[i] != ' ' && s[i] != ':') {
            return 0;
        }
    }
    return 1;
}

static void sec_ctime(void)
{
    ctime_fn p_ctime = (ctime_fn)crt_export("ctime");
    asctime_fn p_asctime = (asctime_fn)crt_export("asctime");
    time64_fn p_time64 = (time64_fn)crt_export("_time64");
    ftime_fn p_ftime = (ftime_fn)crt_export("_ftime");
    strdate_fn p_strdate = (strdate_fn)crt_export("_strdate");
    strtime_fn p_strtime = (strtime_fn)crt_export("_strtime");
    struct tm fixed;
    struct _timeb tb;
    char buf[32];
    time_t t;
    __int64 t64;
    char *r;

    line("msvcrt exports ctime %s, asctime %s, _time64 %s, _ftime %s, _strdate %s, _strtime %s",
         yesno(p_ctime != NULL), yesno(p_asctime != NULL), yesno(p_time64 != NULL), yesno(p_ftime != NULL),
         yesno(p_strdate != NULL), yesno(p_strtime != NULL));

    /* Fixed zone, fixed times: the calendar conversions' answers are
       the same on every machine. */
    _putenv("TZ=GMT0");
    _tzset();

    if (p_ctime != NULL) {
        t = 946684800;      /* 2000-01-01 00:00:00 UTC */
        line("ctime(946684800) under GMT0: [%s]", qa(p_ctime(&t)));
        t = 0;
        line("ctime(0) under GMT0: [%s]", qa(p_ctime(&t)));
        t = (time_t)-1;
        r = p_ctime(&t);
        line("ctime(-1) under GMT0: %s", r == NULL ? "NULL" : qa(r));
    }
    if (p_asctime != NULL) {
        memset(&fixed, 0, sizeof fixed);
        fixed.tm_year = 100;    /* 2000 */
        fixed.tm_mon = 0;
        fixed.tm_mday = 1;
        line("asctime(2000-01-01 00:00:00): [%s]", qa(p_asctime(&fixed)));
        fixed.tm_hour = 23;
        fixed.tm_min = 59;
        fixed.tm_sec = 59;
        line("asctime(2000-01-01 23:59:59): [%s]", qa(p_asctime(&fixed)));
    }
    if (p_time64 != NULL) {
        __int64 r64;

        t64 = 946684800;
        r64 = p_time64(&t64);
        line("_time64(&946684800): %I64d", r64);
        line("_time64(NULL) is not -1: %s", yesno(p_time64(NULL) != (__int64)-1));
    }
    if (p_ftime != NULL) {
        p_ftime(&tb);
        line("_ftime: time in [946684800, now]: %s, timezone %d, dstflag %d", yesno(tb.time >= 946684800),
             tb.timezone, tb.dstflag);
    }
    /* The current date and time are machine values: only their
       shape is printed, never the string itself. */
    if (p_strdate != NULL) {
        r = p_strdate(buf);
        line("_strdate: %s, %d chars, digits and '/' only %s", r == NULL ? "NULL" : "a string",
             r == NULL ? 0 : (int)strlen(r), r == NULL ? "-" : yesno(digits_and_seps(r)));
    }
    if (p_strtime != NULL) {
        r = p_strtime(buf);
        line("_strtime: %s, %d chars, digits and ':' only %s", r == NULL ? "NULL" : "a string",
             r == NULL ? 0 : (int)strlen(r), r == NULL ? "-" : yesno(digits_and_seps(r)));
    }
}

static const section_t sections[] = {
    { "clock", sec_clock, F2KT_ALWAYS },
    { "ctime", sec_ctime, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("clock", sections, argc, argv);
}
