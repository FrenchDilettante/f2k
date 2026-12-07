/*
 * stdio - msvcrt.dll's stdio calls a typical program makes that
 * F2K's msvcrt has not implemented: the character stream calls fgetc,
 * getc, fputc, putc, getchar, putchar, fgetwc, fputwc, getwchar and
 * putwchar, the line calls gets, puts, _getw and _putw, the stream
 * state calls feof, ferror, rewind, setbuf, fgetpos and fsetpos, and
 * the file calls remove, rename, tmpnam, freopen and perror.
 *
 * Every one is reached through GetProcAddress on msvcrt.dll, so the
 * program still loads where the DLL lacks the export and prints "no
 * export" for it: on F2K each block fails until the export lands.
 *
 * Works inside SCRATCH, a directory next to the program's image, whose
 * fixed file names each section deletes first, so every run starts
 * from the same state. getchar and gets read a line the section
 * itself wrote into a pipe _dup2'd onto descriptor 0.
 *
 * Deterministic inputs only. Besides the functions under test, the
 * program calls only exports F2K's msvcrt already has (fopen, fclose,
 * fread, fwrite, fseek, ftell, fflush, clearerr, strlen, sprintf,
 * _pipe, _dup, _dup2, _close, _read, _write) and kernel32's
 * GetModuleHandleA, GetProcAddress, DeleteFileA and
 * GetFileAttributesA.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   char     fgetc and getc over a file's bytes, fputc and putc into
 *            one, putchar to stdout, getchar from the piped stdin,
 *            fgetwc and fputwc over wide characters in a file,
 *            getwchar from the piped stdin, putwchar to stdout
 *   line     gets from the piped stdin, puts to stdout, _putw and
 *            _getw over a file
 *   state    feof and ferror at the end of a file and after rewind,
 *            setbuf with NULL, fgetpos and fsetpos around a read
 *   fileops  remove and rename of a SCRATCH file (the attributes
 *            before and after), tmpnam's answer's shape, freopen of
 *            an open stream, perror to stderr
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat stdio):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% stdio.c
 */

#include "../common/f2kt.h"
#include <stdlib.h>
#include <string.h>
#include <errno.h>
#include <io.h>
#include <fcntl.h>

static char base[MAX_PATH];         /* SCRATCH\ under the image's directory */

/* An msvcrt.dll export's address, or NULL. */
static FARPROC crt_export(const char *name)
{
    HMODULE crt = GetModuleHandleA("msvcrt.dll");

    if (crt == NULL) {
        return NULL;
    }
    return GetProcAddress(crt, name);
}

static const char *at(const char *rel)
{
    static char bufs[4][2 * MAX_PATH];
    static int next;
    char *b = bufs[next++ & 3];

    sprintf(b, "%s%s", base, rel);
    return b;
}

/* Create SCRATCH if need be; delete the fixed file names in it. */
static void scratch(void)
{
    char *p;
    char *q;

    GetModuleFileNameA(NULL, base, sizeof base);
    p = NULL;
    for (q = base; *q != 0; q++) {
        if (*q == '\\') {
            p = q;
        }
    }
    p = p != NULL ? p + 1 : base;
    sprintf(p, "SCRATCH");
    CreateDirectoryA(base, NULL);
    sprintf(p, "SCRATCH\\");
    DeleteFileA(at("in.txt"));
    DeleteFileA(at("out.txt"));
    DeleteFileA(at("ren.txt"));
    DeleteFileA(at("new.txt"));
}

/* A narrow string as printed: printable ASCII as itself, any other
 * byte as \xHH. */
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

/* Write `text` into SCRATCH\in.txt with fopen (an export F2K's
 * msvcrt has). */
static void make_input(const char *text)
{
    FILE *f = fopen(at("in.txt"), "w");

    if (f != NULL) {
        fputs(text, f);
        fclose(f);
    }
}

/* A file's bytes, read back with fread, as printed. */
static const char *slurp(const char *rel)
{
    static char bufs[4][256];
    static int next;
    char *b = bufs[next++ & 3];
    char buf[128];
    FILE *f;
    size_t got;
    int len = 0;
    size_t i;

    f = fopen(at(rel), "rb");
    if (f == NULL) {
        return "(cannot open)";
    }
    got = fread(buf, 1, sizeof buf, f);
    fclose(f);
    for (i = 0; i < got && len < (int)sizeof bufs[0] - 5; i++) {
        unsigned char c = (unsigned char)buf[i];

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

/* Pipe `text` onto descriptor 0: returns the saved descriptor, or -1. */
static int stdin_from(const char *text)
{
    int fds[2];
    int saved;

    if (_pipe(fds, 256, _O_TEXT) == -1) {
        return -1;
    }
    _write(fds[1], text, (unsigned)strlen(text));
    _close(fds[1]);
    saved = _dup(0);
    _dup2(fds[0], 0);
    _close(fds[0]);
    return saved;
}

static void stdin_restore(int saved)
{
    if (saved != -1) {
        _dup2(saved, 0);
        _close(saved);
    }
}

/* --- char ---------------------------------------------------------- */

typedef int (__cdecl *fgetc_fn)(FILE *f);
typedef int (__cdecl *fputc_fn)(int c, FILE *f);
typedef int (__cdecl *getchar_fn)(void);
typedef int (__cdecl *putchar_fn)(int c);
typedef int (__cdecl *fgetwc_fn)(FILE *f);
typedef int (__cdecl *fputwc_fn)(WCHAR c, FILE *f);
typedef int (__cdecl *getwchar_fn)(void);
typedef int (__cdecl *putwchar_fn)(WCHAR c);

static void sec_char(void)
{
    fgetc_fn p_fgetc = (fgetc_fn)crt_export("fgetc");
    fgetc_fn p_getc = (fgetc_fn)crt_export("getc");
    fputc_fn p_fputc = (fputc_fn)crt_export("fputc");
    fputc_fn p_putc = (fputc_fn)crt_export("putc");
    getchar_fn p_getchar = (getchar_fn)crt_export("getchar");
    putchar_fn p_putchar = (putchar_fn)crt_export("putchar");
    fgetwc_fn p_fgetwc = (fgetwc_fn)crt_export("fgetwc");
    fputwc_fn p_fputwc = (fputwc_fn)crt_export("fputwc");
    getwchar_fn p_getwchar = (getwchar_fn)crt_export("getwchar");
    putwchar_fn p_putwchar = (putwchar_fn)crt_export("putwchar");
    FILE *f;
    int c;
    int saved;

    line("msvcrt exports fgetc %s, getc %s, fputc %s, putc %s, getchar %s, putchar %s, fgetwc %s, fputwc %s, getwchar %s, putwchar %s",
         yesno(p_fgetc != NULL), yesno(p_getc != NULL), yesno(p_fputc != NULL), yesno(p_putc != NULL),
         yesno(p_getchar != NULL), yesno(p_putchar != NULL), yesno(p_fgetwc != NULL),
         yesno(p_fputwc != NULL), yesno(p_getwchar != NULL), yesno(p_putwchar != NULL));

    scratch();
    make_input("ab\ncd");
    f = fopen(at("in.txt"), "r");
    if (f != NULL && p_fgetc != NULL && p_getc != NULL) {
        c = p_fgetc(f);
        line("fgetc at the start: 0x%02X ('%c')", c < 0 ? 0 : c, c < 0 ? '?' : (char)c);
        c = p_getc(f);
        line("getc next: 0x%02X ('%c')", c < 0 ? 0 : c, c < 0 ? '?' : (char)c);
        fseek(f, 0, SEEK_END);
        c = p_fgetc(f);
        line("fgetc at the end: %d", c);
        fclose(f);
    }

    f = fopen(at("out.txt"), "w");
    if (f != NULL && p_fputc != NULL && p_putc != NULL) {
        line("fputc('x', f): %d, putc('y', f): %d", p_fputc('x', f), p_putc('y', f));
        fclose(f);
        line("out.txt after fputc and putc: [%s]", slurp("out.txt"));
    }

    if (p_putchar != NULL) {
        line("putchar('P') returned %d", p_putchar('P'));
        fflush(stdout);
    }
    if (p_putwchar != NULL) {
        line("putwchar(L'a') returned %d", p_putwchar(L'a'));
        fflush(stdout);
    }

    saved = stdin_from("Z\n");
    if (p_getchar != NULL) {
        c = p_getchar();
        line("getchar from the piped stdin: 0x%02X ('%c')", c < 0 ? 0 : c, c < 0 ? '?' : (char)c);
    }
    if (p_getwchar != NULL) {
        c = p_getwchar();
        line("getwchar from the piped stdin: 0x%04X", c < 0 ? 0 : c);
    }
    stdin_restore(saved);

    if (p_fputwc != NULL) {
        f = fopen(at("out.txt"), "w");
        if (f != NULL) {
            line("fputwc(L'a', f): %d, fputwc(U+00E9, f): %d, fputwc(U+03B1, f): %d", p_fputwc(L'a', f),
                 p_fputwc(0x00E9, f), p_fputwc(0x03B1, f));
            fclose(f);
            line("out.txt wide: [%s]", slurp("out.txt"));
        }
    }
    if (p_fgetwc != NULL) {
        f = fopen(at("in.txt"), "r");
        if (f != NULL) {
            c = p_fgetwc(f);
            line("fgetwc at the start: 0x%04X", c < 0 ? 0 : c);
            fclose(f);
        }
    }
}

/* --- line ---------------------------------------------------------- */

typedef char *(__cdecl *gets_fn)(char *buf);
typedef int (__cdecl *puts_fn)(const char *s);
typedef int (__cdecl *putw_fn)(int w, FILE *f);
typedef int (__cdecl *getw_fn)(FILE *f);

static void sec_line(void)
{
    gets_fn p_gets = (gets_fn)crt_export("gets");
    puts_fn p_puts = (puts_fn)crt_export("puts");
    putw_fn p_putw = (putw_fn)crt_export("_putw");
    getw_fn p_getw = (getw_fn)crt_export("_getw");
    char buf[64];
    int saved;
    FILE *f;

    line("msvcrt exports gets %s, puts %s, _putw %s, _getw %s", yesno(p_gets != NULL), yesno(p_puts != NULL),
         yesno(p_putw != NULL), yesno(p_getw != NULL));

    saved = stdin_from("hello line\n");
    if (p_gets != NULL) {
        buf[0] = 0;
        line("gets from the piped stdin: [%s]", p_gets(buf) == NULL ? "NULL" : qa(buf));
    }
    stdin_restore(saved);

    if (p_puts != NULL) {
        line("puts(\"puts line\") returned %d", p_puts("puts line"));
        fflush(stdout);
    }

    scratch();
    f = fopen(at("out.txt"), "w");
    if (f != NULL && p_putw != NULL) {
        line("_putw(12345, f): %d", p_putw(12345, f));
        fclose(f);
    }
    if (p_getw != NULL) {
        f = fopen(at("out.txt"), "r");
        if (f != NULL) {
            line("_getw(f): %d", p_getw(f));
            fclose(f);
        }
    }
}

/* --- state --------------------------------------------------------- */

typedef int (__cdecl *feof_fn)(FILE *f);
typedef int (__cdecl *ferror_fn)(FILE *f);
typedef void (__cdecl *rewind_fn)(FILE *f);
typedef int (__cdecl *setbuf_fn)(FILE *f, char *buf);
typedef int (__cdecl *fgetpos_fn)(FILE *f, fpos_t *pos);
typedef int (__cdecl *fsetpos_fn)(FILE *f, const fpos_t *pos);

static void sec_state(void)
{
    feof_fn p_feof = (feof_fn)crt_export("feof");
    ferror_fn p_ferror = (ferror_fn)crt_export("ferror");
    rewind_fn p_rewind = (rewind_fn)crt_export("rewind");
    setbuf_fn p_setbuf = (setbuf_fn)crt_export("setbuf");
    fgetpos_fn p_fgetpos = (fgetpos_fn)crt_export("fgetpos");
    fsetpos_fn p_fsetpos = (fsetpos_fn)crt_export("fsetpos");
    FILE *f;
    fpos_t pos;
    char b;
    int c;

    line("msvcrt exports feof %s, ferror %s, rewind %s, setbuf %s, fgetpos %s, fsetpos %s",
         yesno(p_feof != NULL), yesno(p_ferror != NULL), yesno(p_rewind != NULL), yesno(p_setbuf != NULL),
         yesno(p_fgetpos != NULL), yesno(p_fsetpos != NULL));

    scratch();
    make_input("ab");
    f = fopen(at("in.txt"), "r");
    if (f == NULL) {
        line("fopen failed");
        return;
    }
    /* Advance with fread (an export F2K's msvcrt has), past the end
       once, to set the stream's end flag. */
    c = (int)fread(&b, 1, 1, f);
    c = (int)fread(&b, 1, 1, f);
    c = (int)fread(&b, 1, 1, f);
    if (p_feof != NULL && p_ferror != NULL) {
        line("after a read past the end: feof %d, ferror %d (the read read %d)", p_feof(f), p_ferror(f), c);
    }
    if (p_rewind != NULL && p_feof != NULL) {
        p_rewind(f);
        line("after rewind: feof %d", p_feof(f));
    }
    if (p_setbuf != NULL) {
        line("setbuf(f, NULL): %d", p_setbuf(f, NULL));
    }
    if (p_fgetpos != NULL && p_fsetpos != NULL) {
        fseek(f, 1, SEEK_SET);
        line("fgetpos at offset 1: %d", p_fgetpos(f, &pos));
        fseek(f, 0, SEEK_SET);
        line("fsetpos back to the stored position: %d", p_fsetpos(f, &pos));
        c = (int)fread(&b, 1, 1, f);
        line("the byte after fsetpos: 0x%02X ('%c')", c == 1 ? (unsigned char)b : 0,
             c == 1 ? b : '?');
    }
    clearerr(f);
    if (p_feof != NULL && p_ferror != NULL) {
        line("after clearerr: feof %d, ferror %d", p_feof(f), p_ferror(f));
    }
    fclose(f);
}

/* --- fileops ------------------------------------------------------- */

typedef int (__cdecl *remove_fn)(const char *path);
typedef int (__cdecl *rename_fn)(const char *old, const char *new);
typedef char *(__cdecl *tmpnam_fn)(char *buf);
typedef FILE *(__cdecl *freopen_fn)(const char *path, const char *mode, FILE *f);
typedef void (__cdecl *perror_fn)(const char *text);

static const char *there(const char *rel)
{
    return GetFileAttributesA(at(rel)) == INVALID_FILE_ATTRIBUTES ? "absent" : "present";
}

static void sec_fileops(void)
{
    remove_fn p_remove = (remove_fn)crt_export("remove");
    rename_fn p_rename = (rename_fn)crt_export("rename");
    tmpnam_fn p_tmpnam = (tmpnam_fn)crt_export("tmpnam");
    freopen_fn p_freopen = (freopen_fn)crt_export("freopen");
    perror_fn p_perror = (perror_fn)crt_export("perror");
    FILE *f;
    char *n;
    int len;
    int printable;
    int i;

    line("msvcrt exports remove %s, rename %s, tmpnam %s, freopen %s, perror %s", yesno(p_remove != NULL),
         yesno(p_rename != NULL), yesno(p_tmpnam != NULL), yesno(p_freopen != NULL), yesno(p_perror != NULL));

    scratch();
    make_input("data");
    if (p_rename != NULL) {
        line("rename(in.txt, ren.txt): %d; ren.txt %s", p_rename(at("in.txt"), at("ren.txt")),
             there("ren.txt"));
    }
    if (p_remove != NULL) {
        line("remove(ren.txt): %d; ren.txt %s", p_remove(at("ren.txt")), there("ren.txt"));
        line("remove(ren.txt) again: %d", p_remove(at("ren.txt")));
    }
    if (p_tmpnam != NULL) {
        n = p_tmpnam(NULL);
        if (n == NULL) {
            line("tmpnam(NULL): NULL");
        } else {
            len = (int)strlen(n);
            printable = 1;
            for (i = 0; i < len; i++) {
                if ((unsigned char)n[i] < 0x20 || (unsigned char)n[i] > 0x7E) {
                    printable = 0;
                }
            }
            line("tmpnam(NULL): %d chars, all printable %s (not printed: its path part)", len, yesno(printable));
        }
    }
    if (p_freopen != NULL) {
        f = fopen(at("out.txt"), "w");
        if (f != NULL) {
            line("freopen(out.txt, \"w\", f) returned f: %s", yesno(p_freopen(at("out.txt"), "w", f) == f));
            fclose(f);
        }
    }
    if (p_perror != NULL) {
        p_perror("perror tag");
        line("perror(\"perror tag\") returned");
    }
}

static const section_t sections[] = {
    { "char", sec_char, F2KT_ALWAYS },
    { "line", sec_line, F2KT_ALWAYS },
    { "state", sec_state, F2KT_ALWAYS },
    { "fileops", sec_fileops, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("stdio", sections, argc, argv);
}
