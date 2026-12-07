/*
 * memops - msvcrt.dll's memory functions under /MD: memmove over
 * overlapping regions in both directions and memcpy, memcmp's sign
 * over equal, prefix, first- and last-byte differences and embedded
 * NULs, memset's bytes and return; then memchr, _memccpy and _memicmp,
 * which F2K's msvcrt has not implemented: those three are reached
 * through GetProcAddress on msvcrt.dll, so the program still loads
 * where the DLL lacks them and the section prints what it found.
 *
 * Deterministic inputs only. Besides the functions under test, the
 * program calls only exports F2K's msvcrt already has (sprintf) and
 * kernel32's GetModuleHandleA and GetProcAddress. It creates no file.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   move   memcpy of a 16-byte block (the bytes after, the return);
 *          memmove with the destination overlapping the source's start
 *          and its end, and not overlapping at all
 *   cmp    memcmp's sign over equal strings, a prefix difference, a
 *          first-byte and a last-byte difference, embedded NULs, and a
 *          count of 0
 *   set    memset's return and the bytes after, a count of 0 leaving
 *          the buffer alone
 *   find   memchr (found at an offset, not found, a NUL, a count of 0),
 *          _memccpy (the stop byte copied too, absent: the whole count
 *          and a NULL return), _memicmp's sign; each resolved through
 *          GetProcAddress, "no export" where msvcrt.dll lacks it
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat memops):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% memops.c
 */

#include "../common/f2kt.h"
#include <stdlib.h>
#include <string.h>

/* `n` bytes as printed: printable ASCII as itself, NUL as \0, the rest
 * as \xNN. Rotates through four buffers. */
static const char *besc(const char *s, int n)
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

static int sign(int v)
{
    return v < 0 ? -1 : v > 0 ? 1 : 0;
}

/* buf[0..15] as 'a'..'p'. */
static void fill_ab(char *buf)
{
    int i;

    for (i = 0; i < 16; i++) {
        buf[i] = (char)('a' + i);
    }
}

/* --- move ---------------------------------------------------------- */

static void sec_move(void)
{
    char src[16];
    char dst[16];
    char buf[16];
    void *r;
    int i;

    fill_ab(src);
    for (i = 0; i < 16; i++) {
        dst[i] = '#';
    }
    r = memcpy(dst, src, 16);
    line("memcpy(16 bytes): [%s] returned the buffer %s", besc(dst, 16), yesno(r == dst));

    fill_ab(buf);
    r = memmove(buf + 2, buf, 10);
    line("memmove(buf+2, buf, 10) over \"abcdefghijklmnop\": [%s] returned the buffer %s", besc(buf, 16),
         yesno(r == buf + 2));

    fill_ab(buf);
    r = memmove(buf, buf + 6, 10);
    line("memmove(buf, buf+6, 10) over \"abcdefghijklmnop\": [%s] returned the buffer %s", besc(buf, 16),
         yesno(r == buf));

    fill_ab(buf);
    r = memmove(buf + 8, buf, 8);
    line("memmove(buf+8, buf, 8) over \"abcdefghijklmnop\": [%s] returned the buffer %s", besc(buf, 16),
         yesno(r == buf + 8));

    fill_ab(buf);
    r = memmove(buf, buf, 16);
    line("memmove(buf, buf, 16): [%s] returned the buffer %s", besc(buf, 16), yesno(r == buf));
}

/* --- cmp ----------------------------------------------------------- */

static void show_cmp(const char *what, const char *a, const char *b, unsigned n)
{
    line("memcmp(%s, %u): sign %d", what, n, sign(memcmp(a, b, n)));
}

static void sec_cmp(void)
{
    show_cmp("\"abcdef\" = \"abcdef\"", "abcdef", "abcdef", 6);
    show_cmp("\"abc\" vs \"abd\"", "abc", "abd", 3);
    show_cmp("\"xbcdef\" vs \"abcdef\"", "xbcdef", "abcdef", 6);
    show_cmp("\"abcdex\" vs \"abcdef\"", "abcdex", "abcdef", 6);
    show_cmp("\"b\" vs \"a\"", "b", "a", 1);
    show_cmp("\"a\" vs \"b\"", "a", "b", 1);
    show_cmp("NUL-embedded \"\\0abc\" vs \"\\0abd\"", "\0abc", "\0abd", 4);
    show_cmp("count 0", "a", "b", 0);
    show_cmp("\"abc\" vs \"abcdef\", 3", "abc", "abcdef", 3);
    show_cmp("\"abcdef\" vs \"abc\", 6", "abcdef", "abc", 6);
}

/* --- set ----------------------------------------------------------- */

static void sec_set(void)
{
    char buf[16];
    void *r;
    int i;

    fill_ab(buf);
    r = memset(buf, 'Z', 5);
    line("memset(buf, 'Z', 5): [%s] returned the buffer %s", besc(buf, 16), yesno(r == buf));

    fill_ab(buf);
    r = memset(buf, 'Z', 0);
    line("memset(buf, 'Z', 0): [%s] returned the buffer %s", besc(buf, 16), yesno(r == buf));

    fill_ab(buf);
    r = memset(buf, 0, 3);
    line("memset(buf, 0, 3): [%s] returned the buffer %s", besc(buf, 16), yesno(r == buf));
    for (i = 0; i < 16; i++) {
        buf[i] = '#';
    }
}

/* --- find (memchr, _memccpy, _memicmp: not implemented yet) -------- */

typedef void *(__cdecl *memchr_fn)(const void *s, int c, size_t n);
typedef void *(__cdecl *memccpy_fn)(void *dest, const void *src, int c, size_t n);
typedef int (__cdecl *memicmp_fn)(const void *a, const void *b, size_t n);

/* A pointer into `s` as printed: its offset, or NULL. */
static const char *off(const char *s, const void *p)
{
    static char buf[16];

    if (p == NULL) {
        return "NULL";
    }
    sprintf(buf, "+%d", (int)((const char *)p - s));
    return buf;
}

static void sec_find(void)
{
    memchr_fn p_memchr;
    memccpy_fn p_memccpy;
    memicmp_fn p_memicmp;
    HMODULE crt;
    char dst[16];
    void *r;
    int i;

    crt = GetModuleHandleA("msvcrt.dll");
    p_memchr = (memchr_fn)GetProcAddress(crt, "memchr");
    p_memccpy = (memccpy_fn)GetProcAddress(crt, "_memccpy");
    p_memicmp = (memicmp_fn)GetProcAddress(crt, "_memicmp");
    line("msvcrt exports memchr %s, _memccpy %s, _memicmp %s", yesno(p_memchr != NULL),
         yesno(p_memccpy != NULL), yesno(p_memicmp != NULL));
    if (p_memchr == NULL || p_memccpy == NULL || p_memicmp == NULL) {
        return;
    }

    line("memchr(\"abcdef\", 'c', 6): %s", off("abcdef", p_memchr("abcdef", 'c', 6)));
    line("memchr(\"abcdef\", 'z', 6): %s", off("abcdef", p_memchr("abcdef", 'z', 6)));
    line("memchr(\"a\\0c\", 0, 3): %s", off("a\0c", p_memchr("a\0c", 0, 3)));
    line("memchr(\"abc\", 'a', 0): %s", off("abc", p_memchr("abc", 'a', 0)));

    for (i = 0; i < 16; i++) {
        dst[i] = '#';
    }
    r = p_memccpy(dst, "abcxd", 'x', 5);
    line("_memccpy(dst, \"abcxd\", 'x', 5): [%s] returned %s", besc(dst, 8), off(dst, r));
    for (i = 0; i < 16; i++) {
        dst[i] = '#';
    }
    r = p_memccpy(dst, "abcdef", 'x', 6);
    line("_memccpy(dst, \"abcdef\", 'x', 6): [%s] returned %s", besc(dst, 8), r == NULL ? "NULL" : "a pointer");

    line("_memicmp(\"ABC\", \"abc\", 3): %d", p_memicmp("ABC", "abc", 3));
    line("_memicmp(\"aBc\", \"Abd\", 3): sign %d", sign(p_memicmp("aBc", "Abd", 3)));
    line("_memicmp(\"\\xE9\", \"e\", 1): sign %d", sign(p_memicmp("\xE9", "e", 1)));
}

static const section_t sections[] = {
    { "move", sec_move, F2KT_ALWAYS },
    { "cmp", sec_cmp, F2KT_ALWAYS },
    { "set", sec_set, F2KT_ALWAYS },
    { "find", sec_find, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("memops", sections, argc, argv);
}
