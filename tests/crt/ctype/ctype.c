/*
 * ctype - msvcrt.dll's character classification and mapping under
 * /MD, the narrow is* family, _tolower, _toupper, __isascii,
 * __toascii and isleadbyte, and is_wctype over the wide classes:
 * all of them F2K's msvcrt has not implemented.
 *
 * Every one is reached through GetProcAddress on msvcrt.dll, so the
 * program still loads where the DLL lacks the export and prints "no
 * export" for it: on F2K each block fails until the export lands.
 *
 * Deterministic inputs only: the classification runs over the 256
 * byte values (printed as a count, plus a few named probes) and over
 * fixed wide characters against the wctype masks. Besides the
 * functions under test, the program calls only exports F2K's msvcrt
 * already has (sprintf) and kernel32's GetModuleHandleA and
 * GetProcAddress. It creates no file.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   class    each of isalpha, isalnum, iscntrl, isdigit, isgraph,
 *            islower, isprint, ispunct, isspace, isupper, isxdigit:
 *            how many of the 256 byte values it accepts, and its
 *            answer for 'a', '5', ' ', '.', 0x80 and 0xE9
 *   map      _tolower and _toupper of 'A', 'a', '5' and 0xE9 (the
 *            "C" locale maps ASCII only), __isascii of 0x7F and 0x80,
 *            __toascii of 0x141, isleadbyte of 0x81
 *   wclass   is_wctype of L'a', L'5', L' ', L'.', U+00E9 and U+03B1
 *            against _ALPHA, _DIGIT, _SPACE, _PUNCT, _UPPER, _LOWER,
 *            _XDIGIT and _CNTRL, one bit per mask
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat ctype):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% ctype.c
 */

#include "../common/f2kt.h"
#include <stdlib.h>
#include <ctype.h>

/* VC6's ctype.h lacks some of the later mask names; fill them from the bits it
   does define (_UPPER/_LOWER/_DIGIT/...), with the classic values as fallback. */
#ifndef _ALPHA
#define _ALPHA (_UPPER | _LOWER)
#endif
#ifndef _CNTRL
#define _CNTRL 0x0020
#endif
#ifndef _XDIGIT
#ifdef _HEX
#define _XDIGIT _HEX
#else
#define _XDIGIT 0x0080
#endif
#endif

/* An msvcrt.dll export's address, or NULL. */
static FARPROC crt_export(const char *name)
{
    HMODULE crt = GetModuleHandleA("msvcrt.dll");

    if (crt == NULL) {
        return NULL;
    }
    return GetProcAddress(crt, name);
}

typedef int (__cdecl *is1_fn)(int c);
typedef int (__cdecl *wctype_fn)(WCHAR c, unsigned short mask);

/* One is* function over the 256 byte values: the count it accepts,
 * and its answers for the named probes. */
static void show_class(const char *name, is1_fn f)
{
    static const int probes[] = { 'a', '5', ' ', '.', 0x80, 0xE9 };
    int count = 0;
    int c;
    int i;

    if (f == NULL) {
        line("%s: no export", name);
        return;
    }
    for (c = 0; c < 256; c++) {
        if (f(c)) {
            count++;
        }
    }
    line("%s: %d of 256 bytes", name, count);
    for (i = 0; i < (int)(sizeof probes / sizeof probes[0]); i++) {
        line("  %s(0x%02X): %d", name, probes[i], f(probes[i]));
    }
}

/* --- class --------------------------------------------------------- */

static void sec_class(void)
{
    static const char *names[] = {
        "isalpha", "isalnum", "iscntrl", "isdigit", "isgraph", "islower",
        "isprint", "ispunct", "isspace", "isupper", "isxdigit"
    };
    int i;

    for (i = 0; i < (int)(sizeof names / sizeof names[0]); i++) {
        show_class(names[i], (is1_fn)crt_export(names[i]));
    }
}

/* --- map ----------------------------------------------------------- */

static void show_map(const char *name, is1_fn f, int c)
{
    if (f == NULL) {
        line("%s: no export", name);
        return;
    }
    line("%s(0x%02X): 0x%02X", name, c, f(c));
}

static void sec_map(void)
{
    is1_fn p_tolower = (is1_fn)crt_export("_tolower");
    is1_fn p_toupper = (is1_fn)crt_export("_toupper");
    is1_fn p_isascii = (is1_fn)crt_export("__isascii");
    is1_fn p_toascii = (is1_fn)crt_export("__toascii");
    is1_fn p_isleadbyte = (is1_fn)crt_export("isleadbyte");

    line("msvcrt exports _tolower %s, _toupper %s, __isascii %s, __toascii %s, isleadbyte %s",
         yesno(p_tolower != NULL), yesno(p_toupper != NULL), yesno(p_isascii != NULL),
         yesno(p_toascii != NULL), yesno(p_isleadbyte != NULL));
    show_map("_tolower", p_tolower, 'A');
    show_map("_tolower", p_tolower, 'a');
    show_map("_tolower", p_tolower, '5');
    show_map("_tolower", p_tolower, 0xC9);
    show_map("_toupper", p_toupper, 'a');
    show_map("_toupper", p_toupper, 'A');
    show_map("_toupper", p_toupper, 0xE9);
    show_map("__isascii", p_isascii, 0x7F);
    show_map("__isascii", p_isascii, 0x80);
    show_map("__toascii", p_toascii, 0x141);
    show_map("isleadbyte", p_isleadbyte, 0x81);
}

/* --- wclass -------------------------------------------------------- */

static void sec_wclass(void)
{
    wctype_fn p_is_wctype = (wctype_fn)crt_export("is_wctype");
    static const WCHAR probes[] = { L'a', L'5', L' ', L'.', 0x00E9, 0x03B1 };
    static const struct {
        const char *name;
        unsigned short mask;
    } masks[] = {
        { "_ALPHA", _ALPHA }, { "_DIGIT", _DIGIT }, { "_SPACE", _SPACE }, { "_PUNCT", _PUNCT },
        { "_UPPER", _UPPER }, { "_LOWER", _LOWER }, { "_XDIGIT", _XDIGIT }, { "_CNTRL", _CNTRL }
    };
    char bits[16];
    int i;
    int j;

    line("msvcrt exports is_wctype %s", yesno(p_is_wctype != NULL));
    if (p_is_wctype == NULL) {
        return;
    }
    for (i = 0; i < (int)(sizeof probes / sizeof probes[0]); i++) {
        for (j = 0; j < (int)(sizeof masks / sizeof masks[0]); j++) {
            bits[j] = p_is_wctype(probes[i], masks[j].mask) ? '1' : '0';
        }
        bits[j] = 0;
        line("is_wctype(<U+%04X>): %s (%s)", (unsigned)probes[i], bits, "ALPHA DIGIT SPACE PUNCT UPPER LOWER XDIGIT CNTRL");
    }
}

static const section_t sections[] = {
    { "class", sec_class, F2KT_ALWAYS },
    { "map", sec_map, F2KT_ALWAYS },
    { "wclass", sec_wclass, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("ctype", sections, argc, argv);
}
