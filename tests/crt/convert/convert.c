/*
 * convert - msvcrt.dll's narrow number conversions under /MD: atoi,
 * atof and strtod's value, end pointer and errno, strtol and strtoul
 * over decimal, octal and hex inputs with base 0 and 10.
 *
 * Deterministic inputs only: doubles print as %g and as their bits,
 * so a sign, an infinity or an underflow's shape is pinned exactly.
 * Besides the functions under test, the program calls only exports
 * F2K's msvcrt already has (sprintf and _errno). It creates no file.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   atoi   atoi over blanks and tabs, signs, trailing junk, an empty
 *          string, digits after junk, INT_MAX and the values beyond
 *          it, with errno
 *   double atof over the same shapes as doubles; strtod's value, its
 *          end pointer's offset into the input, and errno, over
 *          "3.5", "-2.25e2", " 1.5x", "abc", "", ".5", "5.", and the
 *          overflows 1e999 and -1e999 (HUGE_VAL's sign, errno ERANGE)
 *   long   strtol with base 10 and base 0 ("0x1A", "010"), signs,
 *          trailing junk, an empty string, LONG_MAX and the values
 *          beyond it (the clamp, errno ERANGE), the end pointer's
 *          offset; strtoul over "4294967295", "-1", "0xFFFFFFFF" and
 *          "99999999999"
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat convert):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% convert.c
 */

#include "../common/f2kt.h"
#include <stdlib.h>
#include <errno.h>

typedef union {
    double d;
    unsigned long w[2];
} bits_t;

/* A double as printed: %g, then its bits. */
static const char *dbl(double d)
{
    static char bufs[4][64];
    static int next;
    char *b = bufs[next++ & 3];
    bits_t u;

    u.d = d;
    sprintf(b, "%g [%08lX%08lX]", d, u.w[1], u.w[0]);
    return b;
}

/* An input string as printed: printable ASCII as itself, blanks
 * escaped, any other byte as \xHH. */
static const char *qa(const char *s)
{
    static char bufs[4][128];
    static int next;
    char *b = bufs[next++ & 3];
    int len = 0;
    int i;

    for (i = 0; s[i] != 0 && len < (int)sizeof bufs[0] - 5; i++) {
        unsigned char c = (unsigned char)s[i];

        if (c == ' ') {
            len += sprintf(b + len, "\\s");
        } else if (c == '\t') {
            len += sprintf(b + len, "\\t");
        } else if (c >= 0x20 && c < 0x7F) {
            b[len++] = (char)c;
        } else {
            len += sprintf(b + len, "\\x%02X", c);
        }
    }
    b[len] = 0;
    return b;
}

/* --- atoi ---------------------------------------------------------- */

static void sec_atoi(void)
{
    static const char *inputs[] = {
        "42", " \t-17", "+8", "-0", "", "abc123", "123abc", "  +-5", "- 5", "+",
        "2147483647", "2147483648", "-2147483648", "-2147483649", "99999999999", "-99999999999"
    };
    int v;
    int e;
    int i;

    for (i = 0; i < (int)(sizeof inputs / sizeof inputs[0]); i++) {
        errno = 0;
        v = atoi(inputs[i]);
        e = errno;
        line("atoi(\"%s\"): %d errno %d", qa(inputs[i]), v, e);
    }
}

/* --- atof, strtod -------------------------------------------------- */

static void sec_double(void)
{
    static const char *inputs[] = {
        "3.5", "-2.25e2", " 1.5x", "abc", "", ".5", "5.", "0.1", "1e999", "-1e999", "1e-999"
    };
    double d;
    char *end;
    int e;
    int i;

    for (i = 0; i < (int)(sizeof inputs / sizeof inputs[0]); i++) {
        errno = 0;
        d = atof(inputs[i]);
        e = errno;
        line("atof(\"%s\"): %s errno %d", qa(inputs[i]), dbl(d), e);
    }
    for (i = 0; i < (int)(sizeof inputs / sizeof inputs[0]); i++) {
        errno = 0;
        d = strtod(inputs[i], &end);
        e = errno;
        line("strtod(\"%s\"): %s errno %d, end at +%d", qa(inputs[i]), dbl(d), e,
             (int)(end - inputs[i]));
    }
}

/* --- strtol, strtoul ----------------------------------------------- */

static void sec_long(void)
{
    static const char *inputs[] = {
        "42", "0x1A", "010", "-42", "  +17zz", "", "abc", "2147483647", "2147483648",
        "-2147483648", "-2147483649", "99999999999"
    };
    long lv;
    unsigned long uv;
    char *end;
    int e;
    int i;

    for (i = 0; i < (int)(sizeof inputs / sizeof inputs[0]); i++) {
        errno = 0;
        lv = strtol(inputs[i], &end, 10);
        e = errno;
        line("strtol(\"%s\", base 10): %ld errno %d, end at +%d", qa(inputs[i]), lv, e,
             (int)(end - inputs[i]));
    }
    for (i = 0; i < (int)(sizeof inputs / sizeof inputs[0]); i++) {
        errno = 0;
        lv = strtol(inputs[i], &end, 0);
        e = errno;
        line("strtol(\"%s\", base 0): %ld errno %d, end at +%d", qa(inputs[i]), lv, e,
             (int)(end - inputs[i]));
    }
    {
        static const char *uinputs[] = { "4294967295", "-1", "0xFFFFFFFF", "99999999999", "  12q" };

        for (i = 0; i < (int)(sizeof uinputs / sizeof uinputs[0]); i++) {
            errno = 0;
            uv = strtoul(uinputs[i], &end, 0);
            e = errno;
            line("strtoul(\"%s\", base 0): %lu errno %d, end at +%d", qa(uinputs[i]), uv, e,
                 (int)(end - uinputs[i]));
        }
    }
}

static const section_t sections[] = {
    { "atoi", sec_atoi, F2KT_ALWAYS },
    { "double", sec_double, F2KT_ALWAYS },
    { "long", sec_long, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("convert", sections, argc, argv);
}
