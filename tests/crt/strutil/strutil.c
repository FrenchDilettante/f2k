/*
 * strutil - msvcrt.dll's string utilities that a shell or calculator
 * calls and F2K's msvcrt has not implemented: the _itoa, _ltoa,
 * _i64toa and _ui64toa conversions, _strrev, _strupr, _strlwr,
 * _strset and _strnset, strpbrk, strspn and strtok, strerror and
 * _strerror.
 *
 * Every one is reached through GetProcAddress on msvcrt.dll, so the
 * program still loads where the DLL lacks the export and prints "no
 * export" for it: on F2K each block fails until the export lands.
 *
 * Deterministic inputs only. Besides the functions under test, the
 * program calls only exports F2K's msvcrt already has (sprintf,
 * strcmp, strlen) and kernel32's GetModuleHandleA and GetProcAddress.
 * It creates no file.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   itoa   _itoa, _ltoa, _i64toa and _ui64toa in radix 10, 16 and 2
 *          over 0, -1, 255 and the 64-bit limits, whether each
 *          returns the buffer
 *   case   _strrev (odd, even and empty lengths, the return),
 *          _strupr and _strlwr over mixed case and a Latin-1 byte,
 *          _strset and _strnset (the bytes past the count untouched)
 *   span   strpbrk (found at an offset, not found, empty sets),
 *          strspn (the prefix counts), strtok over "a,b,,c" (the
 *          tokens, the second call's position kept, NULL at the end)
 *   err    strerror of 0, ENOENT and an unknown number (the strings,
 *          as printed), _strerror of a fixed text
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat strutil):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% strutil.c
 */

#include "../common/f2kt.h"
#include <stdlib.h>
#include <string.h>
#include <errno.h>

/* An msvcrt.dll export's address, or NULL. */
static FARPROC crt_export(const char *name)
{
    HMODULE crt = GetModuleHandleA("msvcrt.dll");

    if (crt == NULL) {
        return NULL;
    }
    return GetProcAddress(crt, name);
}

/* A narrow string as printed: printable ASCII as itself, any other
 * byte as \xHH. Rotates through eight buffers. */
static const char *qa(const char *s)
{
    static char bufs[8][256];
    static int next;
    char *b = bufs[next++ & 7];
    int len = 0;
    int i;

    if (s == NULL) {
        return "NULL";
    }
    for (i = 0; s[i] != 0 && len < (int)sizeof bufs[0] - 5; i++) {
        unsigned char c = (unsigned char)s[i];

        if (c >= 0x20 && c < 0x7F) {
            b[len++] = (char)c;
        } else {
            len += sprintf(b + len, "\\x%02X", c);
        }
    }
    b[len] = 0;
    return b;
}

/* `n` bytes as printed, NULs included. Rotates through four buffers. */
static const char *bytes_of(const char *s, int n)
{
    static char bufs[4][512];
    static int next;
    char *b = bufs[next++ & 3];
    int len = 0;
    int i;

    for (i = 0; i < n && len < (int)sizeof bufs[0] - 5; i++) {
        unsigned char c = (unsigned char)s[i];

        if (c == 0) {
            len += sprintf(b + len, "\\0");
        } else if (c >= 0x20 && c < 0x7F && c != '\\') {
            b[len++] = (char)c;
        } else {
            len += sprintf(b + len, "\\x%02X", c);
        }
    }
    b[len] = 0;
    return b;
}

/* A pointer into a narrow string as printed: its offset, or NULL. */
static const char *off_a(const char *s, const char *p)
{
    static char buf[16];

    if (p == NULL) {
        return "NULL";
    }
    sprintf(buf, "+%d", (int)(p - s));
    return buf;
}

/* --- itoa ---------------------------------------------------------- */

typedef char *(__cdecl *itoa_fn)(int value, char *buf, int radix);
typedef char *(__cdecl *ltoa_fn)(long value, char *buf, int radix);
typedef char *(__cdecl *i64toa_fn)(__int64 value, char *buf, int radix);
typedef char *(__cdecl *ui64toa_fn)(unsigned __int64 value, char *buf, int radix);

/* One conversion: the string, and whether the buffer came back. */
static void show_itoa(const char *what, char *r, const char *buf, const char *text)
{
    line("%s(%s): [%s] returned the buffer %s", what, text, qa(r), yesno(r == buf));
}

static void sec_itoa(void)
{
    itoa_fn p_itoa = (itoa_fn)crt_export("_itoa");
    ltoa_fn p_ltoa = (ltoa_fn)crt_export("_ltoa");
    i64toa_fn p_i64toa = (i64toa_fn)crt_export("_i64toa");
    ui64toa_fn p_ui64toa = (ui64toa_fn)crt_export("_ui64toa");
    char buf[48];

    line("msvcrt exports _itoa %s, _ltoa %s, _i64toa %s, _ui64toa %s", yesno(p_itoa != NULL),
         yesno(p_ltoa != NULL), yesno(p_i64toa != NULL), yesno(p_ui64toa != NULL));
    if (p_itoa != NULL) {
        show_itoa("_itoa", p_itoa(0, buf, 10), buf, "0, 10");
        show_itoa("_itoa", p_itoa(-255, buf, 16), buf, "-255, 16");
        show_itoa("_itoa", p_itoa(255, buf, 2), buf, "255, 2");
        show_itoa("_itoa", p_itoa(-2147483647 - 1, buf, 10), buf, "INT_MIN, 10");
    }
    if (p_ltoa != NULL) {
        show_itoa("_ltoa", p_ltoa(-1000000L, buf, 10), buf, "-1000000, 10");
        show_itoa("_ltoa", p_ltoa(255L, buf, 8), buf, "255, 8");
    }
    if (p_i64toa != NULL) {
        show_itoa("_i64toa", p_i64toa(-1, buf, 10), buf, "-1, 10");
        show_itoa("_i64toa", p_i64toa((__int64)4294967296 * 1000, buf, 10), buf, "4294967296000, 10");
    }
    if (p_ui64toa != NULL) {
        show_itoa("_ui64toa", p_ui64toa((unsigned __int64)-1, buf, 10), buf, "2^64-1, 10");
        show_itoa("_ui64toa", p_ui64toa((unsigned __int64)-1, buf, 16), buf, "2^64-1, 16");
    }
}

/* --- case ---------------------------------------------------------- */

typedef char *(__cdecl *strrev_fn)(char *s);
typedef char *(__cdecl *strcase_fn)(char *s);
typedef char *(__cdecl *strset_fn)(char *s, int c);
typedef char *(__cdecl *strnset_fn)(char *s, int c, size_t n);

static void show_inplace(const char *what, char *r, const char *buf, int n)
{
    line("%s: [%s] returned the argument %s", what, bytes_of(buf, n), yesno(r == buf));
}

static void sec_case(void)
{
    strrev_fn p_strrev = (strrev_fn)crt_export("_strrev");
    strcase_fn p_strupr = (strcase_fn)crt_export("_strupr");
    strcase_fn p_strlwr = (strcase_fn)crt_export("_strlwr");
    strset_fn p_strset = (strset_fn)crt_export("_strset");
    strnset_fn p_strnset = (strnset_fn)crt_export("_strnset");
    char buf[16];
    char *r;
    int i;

    line("msvcrt exports _strrev %s, _strupr %s, _strlwr %s, _strset %s, _strnset %s",
         yesno(p_strrev != NULL), yesno(p_strupr != NULL), yesno(p_strlwr != NULL), yesno(p_strset != NULL),
         yesno(p_strnset != NULL));

    if (p_strrev != NULL) {
        strcpy(buf, "abcde");
        r = p_strrev(buf);
        show_inplace("_strrev(\"abcde\")", r, buf, 6);
        strcpy(buf, "abcd");
        r = p_strrev(buf);
        show_inplace("_strrev(\"abcd\")", r, buf, 5);
        strcpy(buf, "");
        r = p_strrev(buf);
        show_inplace("_strrev(\"\")", r, buf, 1);
    }
    if (p_strupr != NULL) {
        strcpy(buf, "aBc\xE9");
        r = p_strupr(buf);
        show_inplace("_strupr(\"aBc\\xE9\")", r, buf, 5);
    }
    if (p_strlwr != NULL) {
        strcpy(buf, "AbC\xC9");
        r = p_strlwr(buf);
        show_inplace("_strlwr(\"AbC\\xC9\")", r, buf, 5);
    }
    if (p_strset != NULL) {
        for (i = 0; i < 8; i++) {
            buf[i] = 'a' + i;
        }
        buf[8] = 0;
        r = p_strset(buf, 'x');
        show_inplace("_strset(buf, 'x')", r, buf, 9);
    }
    if (p_strnset != NULL) {
        for (i = 0; i < 8; i++) {
            buf[i] = 'a' + i;
        }
        buf[8] = 0;
        r = p_strnset(buf, 'y', 3);
        show_inplace("_strnset(buf, 'y', 3)", r, buf, 9);
    }
}

/* --- span ---------------------------------------------------------- */

typedef char *(__cdecl *strpbrk_fn)(const char *s, const char *set);
typedef size_t (__cdecl *strspn_fn)(const char *s, const char *set);
typedef char *(__cdecl *strtok_fn)(char *s, const char *delim);

static void sec_span(void)
{
    strpbrk_fn p_strpbrk = (strpbrk_fn)crt_export("strpbrk");
    strspn_fn p_strspn = (strspn_fn)crt_export("strspn");
    strtok_fn p_strtok = (strtok_fn)crt_export("strtok");
    static char hay[] = "haystack";
    static char nums[] = "123abc";
    static char parts[] = "a,b,,c";
    char *t;

    line("msvcrt exports strpbrk %s, strspn %s, strtok %s", yesno(p_strpbrk != NULL),
         yesno(p_strspn != NULL), yesno(p_strtok != NULL));
    if (p_strpbrk != NULL) {
        line("strpbrk(\"haystack\", \"k\"): %s", off_a(hay, p_strpbrk(hay, "k")));
        line("strpbrk(\"haystack\", \"xyz\"): %s", off_a(hay, p_strpbrk(hay, "xyz")));
        line("strpbrk(\"haystack\", \"\"): %s", off_a(hay, p_strpbrk(hay, "")));
    }
    if (p_strspn != NULL) {
        line("strspn(\"123abc\", \"0123456789\"): %u", (unsigned)p_strspn(nums, "0123456789"));
        line("strspn(\"abc123\", \"0123456789\"): %u", (unsigned)p_strspn("abc123", "0123456789"));
        line("strspn(\"abc\", \"\"): %u", (unsigned)p_strspn("abc", ""));
    }
    if (p_strtok != NULL) {
        t = p_strtok(parts, ",");
        line("strtok(\"a,b,,c\", \",\"): [%s]", t == NULL ? "NULL" : qa(t));
        t = p_strtok(NULL, ",");
        line("strtok(NULL, \",\"): [%s]", t == NULL ? "NULL" : qa(t));
        t = p_strtok(NULL, ",");
        line("strtok(NULL, \",\"): [%s]", t == NULL ? "NULL" : qa(t));
        t = p_strtok(NULL, ",");
        line("strtok(NULL, \",\"): [%s]", t == NULL ? "NULL" : qa(t));
        t = p_strtok(NULL, ",");
        line("strtok(NULL, \",\") at the end: %s", off_a(parts, t));
    }
}

/* --- err ----------------------------------------------------------- */

typedef char *(__cdecl *strerror_fn)(int errnum);
typedef char *(__cdecl *strerror2_fn)(const char *text);

static void sec_err(void)
{
    strerror_fn p_strerror = (strerror_fn)crt_export("strerror");
    strerror2_fn p_strerror2 = (strerror2_fn)crt_export("_strerror");

    line("msvcrt exports strerror %s, _strerror %s", yesno(p_strerror != NULL), yesno(p_strerror2 != NULL));
    if (p_strerror != NULL) {
        line("strerror(0): [%s]", qa(p_strerror(0)));
        line("strerror(ENOENT): [%s]", qa(p_strerror(ENOENT)));
        line("strerror(9999): [%s]", qa(p_strerror(9999)));
    }
    if (p_strerror2 != NULL) {
        line("_strerror(\"custom\"): [%s]", qa(p_strerror2("custom")));
        line("_strerror(NULL): [%s]", qa(p_strerror2(NULL)));
    }
}

static const section_t sections[] = {
    { "itoa", sec_itoa, F2KT_ALWAYS },
    { "case", sec_case, F2KT_ALWAYS },
    { "span", sec_span, F2KT_ALWAYS },
    { "err", sec_err, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("strutil", sections, argc, argv);
}
