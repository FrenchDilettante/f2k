/*
 * fd - msvcrt.dll's descriptor layer and stdio streams under /MD, as
 * cmd.exe uses them: descriptors over Win32 handles, duplication and
 * redirection, text and binary modes, _iob's streams, fgets, _getch;
 * and the streams' block reads and writes, seeks and wide lines.
 *
 * Works inside SCRATCH, a directory next to the program's image, which
 * each section that uses it empties silently first, so every run starts
 * from the same state.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   osfhandle  _open_osfhandle over a CreateFileA handle (the lowest
 *              free descriptor), _get_osfhandle on it, on 0-2 and on
 *              descriptors that are not open (-1, errno EBADF), _close
 *              closing the handle too, a second _close failing,
 *              _open_osfhandle of an invalid handle
 *   dup        _dup and _dup2 sharing the file position, their errors;
 *              fd 1 redirected into a file with _dup2 (printf, fflush
 *              and _write land there), restored, the file read back,
 *              and whether GetStdHandle follows fd 1
 *   setmode    _setmode's previous modes, what "a\nb" puts in the file
 *              in text and in binary mode, _write's count and _tell
 *              after each, an invalid mode and descriptor
 *   stdio      _iob's three streams (their FILE fields), fprintf to
 *              &_iob[1] and stderr and printf, buffered in full, against
 *              line()'s direct writes, fflush; a file stream's buffer
 *              against the file's size
 *   fgets      fgets through _fdopen over _open_osfhandle, in text mode
 *              (CR LF read as LF, Ctrl-Z the end) and in binary mode: a
 *              short buffer, an empty line, the last line without its
 *              newline, the end of the file, the descriptor closed by
 *              fclose
 *   streams    fwrite in text and binary mode (items written, ftell
 *              counting the file's bytes, the bytes on disk); fread in
 *              text mode (CR LF as LF, short reads, the end of the
 *              file, partial items, ftell), clearerr, fseek from each
 *              origin and its errors, fseek clearing the end of the
 *              file, Ctrl-Z ending a text read; a "w+" stream switching
 *              from writing to reading and back; fwrite on a stream
 *              opened for reading
 *   wstreams   fputws and fgetws in text mode (a byte per character in
 *              the "C" locale; U+03B1 has none: fputws's answer, errno
 *              and the bytes it leaves) and in binary mode (UTF-16 as
 *              it is): a short buffer, the end of the file, a lone last
 *              byte
 *   getch      _getch over key events the section queues itself
 *              (WriteConsoleInputW on CONIN$): characters, Enter,
 *              Escape, a lone Shift, an arrow key and a function key
 *              (two codes each); each _getch only after _kbhit says a
 *              key is waiting, so nothing ever blocks
 *   textmode   _read stopping at Ctrl-Z in text mode (not in binary);
 *              a file ending in Ctrl-Z appended to through "a", "a+"
 *              and "a+b", and opened by _open _O_RDWR and _O_WRONLY in
 *              text mode (which strip the Ctrl-Z); ftell after each
 *              one-byte fread over CR LF, bare LF and Ctrl-Z files
 *   modes      fopen's mode strings: "rt", "rb", "rtb", "rbt", an
 *              unknown letter ("rzb"), "r+b", "q" and "" (NULL, errno),
 *              "wb+" written and read back; "D" and _O_TEMPORARY
 *              deleting the file at its close, "T" and _O_SHORT_LIVED
 *              keeping it
 *   nfiles     fopen of 40 files at once (how many succeed), then
 *              _flushall's and _fcloseall's counts (reached through
 *              GetProcAddress) and the bytes they flushed
 *   conctrlz   fgets over a CONIN$ stream in text mode, its lines
 *              queued first (WriteConsoleInputW) in line-input mode:
 *              "abc" then Ctrl-Z, a line holding Ctrl-Z alone, then
 *              "xy", two spare lines after so no read waits for the
 *              keyboard
 *   vformat    vprintf, vfprintf (stdout, stderr and a file) and
 *              vsprintf through their va_lists, vwprintf and vfwprintf
 *              beside them: the return counts and the bytes
 *   scan       fscanf and fwscanf over SCRATCH files, scanf and
 *              wscanf over a line piped onto descriptor 0, and the
 *              red path of no digits at all
 *   unget      ungetc and ungetwc pushing back one character (the
 *              reads after, a second pushback at EOF, a write-only
 *              stream refused)
 *   popen      _popen of "cmd /c echo popen-line" read with fgets and
 *              _pclose'd, _pclose's answer after "cmd /c exit 7", and
 *              an unknown mode letter refused (the popen block runs the
 *              command processor, so the boot adds F2K's cmd.exe:
 *              system_programs)
 *   pipe       _isatty of descriptors 0-2 and 9, _pipe with a write
 *              and a read through it, _close twice (the second's
 *              errno, and __doserrno's value after it, the data
 *              export read through GetProcAddress)
 *
 * stdout's buffering depends on what it is (a console: flushed at each
 * call; a file, as on the real machine: when full): the stdio section
 * sets the standard streams' buffers itself (setvbuf, _IOFBF), so the
 * order of its lines is the same either way.
 *
 * The streams and wstreams sections open their file with fopen, for
 * its modes ("w+" among them); feof and ferror are stdio.h's macros,
 * reading the stream's flags.
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat fd):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% fd.c
 */

#include "../common/f2kt.h"
#include <stdlib.h>
#include <errno.h>
#include <io.h>
#include <fcntl.h>
#include <conio.h>
#include <sys/types.h>
#include <sys/stat.h>

static char base[MAX_PATH];         /* SCRATCH\ under the image's directory */

static const char *at(const char *rel)
{
    static char bufs[4][2 * MAX_PATH];
    static int next;
    char *b = bufs[next++ & 3];

    sprintf(b, "%s%s", base, rel);
    return b;
}

/* Create SCRATCH if need be and delete the files in it, without
   printing. */
static void scratch(void)
{
    char pat[2 * MAX_PATH];
    char path[2 * MAX_PATH];
    WIN32_FIND_DATAA fd;
    HANDLE f;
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

    sprintf(pat, "%s*", base);
    f = FindFirstFileA(pat, &fd);
    if (f == INVALID_HANDLE_VALUE) {
        return;
    }
    do {
        if (fd.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) {
            continue;
        }
        sprintf(path, "%s%s", base, fd.cFileName);
        SetFileAttributesA(path, FILE_ATTRIBUTE_NORMAL);
        DeleteFileA(path);
    } while (FindNextFileA(f, &fd));
    FindClose(f);
}

/* strlen's count, without importing it. */
static int str_len(const char *s)
{
    int n = 0;

    while (s[n] != 0) {
        n++;
    }
    return n;
}

static HANDLE create(const char *rel, DWORD access)
{
    return CreateFileA(at(rel), access, FILE_SHARE_READ | FILE_SHARE_WRITE, NULL, CREATE_ALWAYS,
                       FILE_ATTRIBUTE_NORMAL, NULL);
}

/* Write `n` bytes into a new file under SCRATCH. */
static void make_file(const char *rel, const char *bytes, int n)
{
    HANDLE h = create(rel, GENERIC_WRITE);
    DWORD written;

    WriteFile(h, bytes, (DWORD)n, &written, NULL);
    CloseHandle(h);
}

/* Bytes as printed: printable ASCII as itself, the rest escaped. */
static const char *esc(const char *s, int n)
{
    static char bufs[4][512];
    static int next;
    char *b = bufs[next++ & 3];
    int len = 0;
    int i;

    for (i = 0; i < n && len < (int)sizeof bufs[0] - 5; i++) {
        unsigned char c = (unsigned char)s[i];

        if (c == '\r') {
            len += sprintf(b + len, "\\r");
        } else if (c == '\n') {
            len += sprintf(b + len, "\\n");
        } else if (c == '\\') {
            len += sprintf(b + len, "\\\\");
        } else if (c >= 0x20 && c < 0x7F) {
            b[len++] = (char)c;
        } else {
            len += sprintf(b + len, "\\x%02X", c);
        }
    }
    b[len] = 0;
    return b;
}

/* A file's bytes, read back through ReadFile, as printed. */
static const char *contents(const char *rel)
{
    char buf[256];
    DWORD got = 0;
    HANDLE h = CreateFileA(at(rel), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, NULL,
                           OPEN_EXISTING, 0, NULL);

    if (h == INVALID_HANDLE_VALUE) {
        return "(cannot open)";
    }
    ReadFile(h, buf, sizeof buf, &got, NULL);
    CloseHandle(h);
    return esc(buf, (int)got);
}

/* A stream over a file under SCRATCH: CreateFileA, then _open_osfhandle
   with `flags` (the descriptor's mode), then _fdopen with `mode`, as
   cmd.exe opens its streams (it does not call fopen). */
static FILE *open_stream(const char *rel, DWORD access, DWORD disposition, int flags, const char *mode)
{
    HANDLE h = CreateFileA(at(rel), access, FILE_SHARE_READ | FILE_SHARE_WRITE, NULL, disposition,
                           FILE_ATTRIBUTE_NORMAL, NULL);
    int fd;

    if (h == INVALID_HANDLE_VALUE) {
        return NULL;
    }
    fd = _open_osfhandle((long)h, flags);
    if (fd == -1) {
        CloseHandle(h);
        return NULL;
    }
    return _fdopen(fd, mode);
}

static const char *opened(long oh)
{
    return oh != -1 ? "valid" : "-1";
}

/* --- osfhandle ----------------------------------------------------- */

static void sec_osfhandle(void)
{
    HANDLE h;
    int fd;
    int r;
    long oh;
    DWORD type;

    scratch();
    h = create("os.txt", GENERIC_READ | GENERIC_WRITE);
    line("CreateFileA: %s", yesno(h != INVALID_HANDLE_VALUE));
    errno = 0;
    fd = _open_osfhandle((long)h, 0);
    line("_open_osfhandle(the handle, 0): fd %d errno %d", fd, errno);
    oh = _get_osfhandle(fd);
    line("_get_osfhandle(fd): the handle given: %s", yesno((HANDLE)oh == h));
    line("_get_osfhandle(0), (1), (2): %s %s %s", opened(_get_osfhandle(0)), opened(_get_osfhandle(1)),
         opened(_get_osfhandle(2)));
    line("_get_osfhandle(1) is GetStdHandle(STD_OUTPUT_HANDLE): %s",
         yesno((HANDLE)_get_osfhandle(1) == GetStdHandle(STD_OUTPUT_HANDLE)));
    errno = 0;
    oh = _get_osfhandle(-1);
    line("_get_osfhandle(-1): %ld errno %d", oh, errno);
    errno = 0;
    oh = _get_osfhandle(fd + 1);
    line("_get_osfhandle(fd + 1, never opened): %ld errno %d", oh, errno);
    errno = 0;
    oh = _get_osfhandle(5000);
    line("_get_osfhandle(5000): %ld errno %d", oh, errno);

    errno = 0;
    r = _close(fd);
    line("_close(fd): %d errno %d", r, errno);
    arm();
    type = GetFileType(h);
    line("GetFileType(the handle after _close): %lu err=%s", type, leif(type == FILE_TYPE_UNKNOWN));
    errno = 0;
    oh = _get_osfhandle(fd);
    line("_get_osfhandle(fd) after _close: %ld errno %d", oh, errno);
    errno = 0;
    r = _close(fd);
    line("_close(fd) again: %d errno %d", r, errno);

    errno = 0;
    fd = _open_osfhandle((long)INVALID_HANDLE_VALUE, 0);
    line("_open_osfhandle(INVALID_HANDLE_VALUE, 0): %d errno %d", fd, errno);

    h = create("os2.txt", GENERIC_READ | GENERIC_WRITE);
    fd = _open_osfhandle((long)h, _O_RDONLY);
    line("_open_osfhandle(a second handle, _O_RDONLY): fd %d", fd);
    errno = 0;
    r = _write(fd, "x", 1);
    line("_write to it: %d errno %d", r, errno);
    _close(fd);
}

/* --- dup ----------------------------------------------------------- */

static void sec_dup(void)
{
    HANDLE h;
    int fd, d, saved;
    int r, r2, w, n;
    int follows, follows_after;

    scratch();
    h = create("dup.txt", GENERIC_READ | GENERIC_WRITE);
    fd = _open_osfhandle((long)h, 0);
    errno = 0;
    d = _dup(fd);
    line("_dup(fd %d): fd %d errno %d, another handle: %s", fd, d, errno,
         yesno(_get_osfhandle(d) != -1 && _get_osfhandle(d) != _get_osfhandle(fd)));
    w = _write(fd, "ab", 2);
    r = _write(d, "cd", 2);
    line("_write(fd): %d, _write(the duplicate): %d, _tell(fd) %ld", w, r, _tell(fd));
    errno = 0;
    r = _dup2(fd, 10);
    line("_dup2(fd, 10): %d errno %d, fd 10 %s", r, errno, opened(_get_osfhandle(10)));
    w = _write(10, "ef", 2);
    line("_write(10): %d", w);
    errno = 0;
    r = _dup(-1);
    line("_dup(-1): %d errno %d", r, errno);
    errno = 0;
    r = _dup(77);
    line("_dup(77, not open): %d errno %d", r, errno);
    errno = 0;
    r = _dup2(77, 11);
    line("_dup2(77, 11): %d errno %d", r, errno);
    errno = 0;
    r = _dup2(fd, 5000);
    line("_dup2(fd, 5000): %d errno %d", r, errno);
    _close(10);
    _close(d);
    _close(fd);
    line("dup.txt: [%s]", contents("dup.txt"));

    /* fd 1 into a file. While fd 1 is the file, line() writes through a
       duplicate of the original standard output (_dup2 closes fd 1's
       handle, which line() would otherwise still hold). */
    h = create("out.txt", GENERIC_WRITE);
    fd = _open_osfhandle((long)h, _O_TEXT);
    fflush(stdout);
    saved = _dup(1);
    line("_dup(1): fd %d", saved);
    f2kt_stdout = (HANDLE)_get_osfhandle(saved);
    errno = 0;
    r = _dup2(fd, 1);
    follows = GetStdHandle(STD_OUTPUT_HANDLE) == (HANDLE)_get_osfhandle(1);
    n = printf("printf into fd 1\n");
    r2 = fflush(stdout);
    w = _write(1, "_write(1)\n", 10);
    line("_dup2(fd, 1): %d errno %d; GetStdHandle(STD_OUTPUT_HANDLE) is fd 1's handle: %s",
         r, errno, yesno(follows));
    line("printf: %d, fflush: %d, _write(1): %d", n, r2, w);
    r = _dup2(saved, 1);
    f2kt_stdout = (HANDLE)_get_osfhandle(1);
    follows_after = GetStdHandle(STD_OUTPUT_HANDLE) == f2kt_stdout;
    line("_dup2(saved, 1): %d; GetStdHandle(STD_OUTPUT_HANDLE) is fd 1's handle: %s", r, yesno(follows_after));
    _close(saved);
    _close(fd);
    line("out.txt: [%s]", contents("out.txt"));
    line("line() after the restore");
}

/* --- setmode ------------------------------------------------------- */

static void sec_setmode(void)
{
    HANDLE h;
    int fd;
    int prev, w;

    scratch();
    h = create("mode.txt", GENERIC_READ | GENERIC_WRITE);
    fd = _open_osfhandle((long)h, 0);
    line("_tell(new fd): %ld", _tell(fd));
    prev = _setmode(fd, _O_TEXT);
    line("_setmode(fd opened with 0, _O_TEXT): previous 0x%X", prev);
    w = _write(fd, "a\nb", 3);
    line("text: _write(\"a\\nb\") %d, _tell %ld", w, _tell(fd));
    w = _write(fd, "x\r\ny\n\n", 6);
    line("text: _write(\"x\\r\\ny\\n\\n\") %d, _tell %ld", w, _tell(fd));
    prev = _setmode(fd, _O_BINARY);
    line("_setmode(fd, _O_BINARY): previous 0x%X", prev);
    w = _write(fd, "a\nb", 3);
    line("binary: _write(\"a\\nb\") %d, _tell %ld", w, _tell(fd));
    prev = _setmode(fd, _O_BINARY);
    line("_setmode(fd, _O_BINARY) again: previous 0x%X", prev);
    errno = 0;
    prev = _setmode(fd, 0x1234);
    line("_setmode(fd, 0x1234): %d errno %d", prev, errno);
    errno = 0;
    prev = _setmode(77, _O_TEXT);
    line("_setmode(77, not open): %d errno %d", prev, errno);
    _close(fd);
    line("mode.txt: [%s]", contents("mode.txt"));

    h = create("mode2.txt", GENERIC_READ | GENERIC_WRITE);
    fd = _open_osfhandle((long)h, _O_TEXT);
    prev = _setmode(fd, _O_BINARY);
    line("_setmode(fd opened with _O_TEXT, _O_BINARY): previous 0x%X", prev);
    _close(fd);
}

/* --- stdio --------------------------------------------------------- */

static char out_buffer[256];
static char err_buffer[256];

static void show_stream(const char *what, FILE *f)
{
    line("%s: _file %d, _flag 0x%X, _cnt %d, buffered bytes %d, _bufsiz %d", what, f->_file, f->_flag,
         f->_cnt, f->_base != NULL ? (int)(f->_ptr - f->_base) : -1, f->_bufsiz);
}

static void sec_stdio(void)
{
    int r1, r2, n1, n2, n3;
    FILE *f;
    HANDLE h;

    scratch();
    line("sizeof(FILE): %d", (int)sizeof(FILE));
    show_stream("_iob[0]", &_iob[0]);
    show_stream("_iob[1]", &_iob[1]);
    show_stream("_iob[2]", &_iob[2]);
    line("stdin, stdout and stderr are &_iob[0], [1] and [2]: %s",
         yesno(stdin == &_iob[0] && stdout == &_iob[1] && stderr == &_iob[2]));

    r1 = setvbuf(stdout, out_buffer, _IOFBF, sizeof out_buffer);
    r2 = setvbuf(stderr, err_buffer, _IOFBF, sizeof err_buffer);
    line("setvbuf(stdout), setvbuf(stderr), _IOFBF %d bytes: %d %d", (int)sizeof out_buffer, r1, r2);
    n1 = fprintf(&_iob[1], "stdio: fprintf(&_iob[1]) %d\n", 1);
    show_stream("stdout after fprintf", stdout);
    n2 = fprintf(stderr, "stdio: fprintf(stderr) %s\n", "two");
    n3 = printf("stdio: printf %d|%s|%5.2f|%c\n", 3, "three", 2.5, 'z');
    show_stream("stderr after fprintf", stderr);
    line("stdio: line() after fprintf %d, fprintf(stderr) %d, printf %d", n1, n2, n3);
    r1 = fflush(stderr);
    line("fflush(stderr): %d", r1);
    r1 = fflush(&_iob[1]);
    line("fflush(&_iob[1]): %d", r1);
    show_stream("stdout after fflush", stdout);
    n1 = fprintf(stdout, "stdio: fprintf(stdout), then fflush(NULL)\n");
    r1 = fflush(NULL);
    line("fflush(NULL): %d", r1);

    f = open_stream("buf.txt", GENERIC_WRITE, CREATE_ALWAYS, _O_TEXT, "w");
    line("_fdopen(_open_osfhandle(a new file, _O_TEXT), \"w\"): %s", yesno(f != NULL));
    if (f == NULL) {
        return;
    }
    h = (HANDLE)_get_osfhandle(f->_file);
    n1 = fprintf(f, "abc\n");
    line("fprintf to the file: %d; the file's size before fflush %lu", n1, GetFileSize(h, NULL));
    show_stream("the file's stream", f);
    r1 = fflush(f);
    line("fflush: %d; the file's size after %lu", r1, GetFileSize(h, NULL));
    r1 = fclose(f);
    line("fclose: %d; buf.txt: [%s]", r1, contents("buf.txt"));
}

/* --- fgets --------------------------------------------------------- */

/* Read a stream to its end with fgets into `size` bytes (`short_size`
   for the third call), printing each result. */
static void read_lines(const char *what, FILE *f, int short_size)
{
    char buf[64];
    char *r;
    int i, j;

    for (i = 0; i < 10; i++) {
        for (j = 0; j < (int)sizeof buf; j++) {
            buf[j] = '#';
        }
        r = fgets(buf, i == 2 ? short_size : (int)sizeof buf, f);
        if (r == NULL) {
            line("%s: fgets %d: NULL, feof %s", what, i + 1, yesno(feof(f) != 0));
            return;
        }
        line("%s: fgets %d: [%s] the buffer returned: %s", what, i + 1, esc(buf, str_len(buf)),
             yesno(r == buf));
    }
}

static void sec_fgets(void)
{
    static const char lines_txt[] = "one\r\ntwo\nthree-is-long\r\n\r\nlast";
    static const char eof_txt[] = "a\r\nb\x1A" "c\r\n";
    FILE *f;
    int fd;

    scratch();
    make_file("lines.txt", lines_txt, sizeof lines_txt - 1);
    make_file("eof.txt", eof_txt, sizeof eof_txt - 1);

    f = open_stream("lines.txt", GENERIC_READ, OPEN_EXISTING, _O_RDONLY | _O_TEXT, "r");
    line("_fdopen(_open_osfhandle(lines.txt, _O_RDONLY | _O_TEXT), \"r\"): %s", yesno(f != NULL));
    if (f != NULL) {
        read_lines("text", f, 6);
        fclose(f);
    }

    f = open_stream("lines.txt", GENERIC_READ, OPEN_EXISTING, _O_RDONLY, "rb");
    line("_fdopen(_open_osfhandle(lines.txt, _O_RDONLY), \"rb\"): %s", yesno(f != NULL));
    if (f != NULL) {
        fd = f->_file;
        read_lines("binary", f, 6);
        fclose(f);
        line("the descriptor after fclose: %s", opened(_get_osfhandle(fd)));
    }

    f = open_stream("eof.txt", GENERIC_READ, OPEN_EXISTING, _O_RDONLY | _O_TEXT, "r");
    if (f != NULL) {
        read_lines("text with Ctrl-Z", f, 64);
        fclose(f);
    }
    f = open_stream("eof.txt", GENERIC_READ, OPEN_EXISTING, _O_RDONLY, "rb");
    if (f != NULL) {
        read_lines("binary with Ctrl-Z", f, 64);
        fclose(f);
    }
}

/* --- streams ------------------------------------------------------- */

/* The file the streams and wstreams sections work on, under SCRATCH. */
#define STREAM_FILE "stream.txt"

/* STREAM_FILE's bytes as printed, with their count. */
static void on_disk(const char *what)
{
    char buf[256];
    DWORD got = 0;
    HANDLE h = CreateFileA(at(STREAM_FILE), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, NULL,
                           OPEN_EXISTING, 0, NULL);

    if (h == INVALID_HANDLE_VALUE) {
        line("%s: cannot open", what);
        return;
    }
    ReadFile(h, buf, sizeof buf, &got, NULL);
    CloseHandle(h);
    line("%s: %lu bytes [%s]", what, got, esc(buf, (int)got));
}

/* fopen of STREAM_FILE in `mode`: the C runtime's own reading of the
   mode, the "+" streams included. */
static FILE *open_file(const char *mode)
{
    FILE *f = fopen(at(STREAM_FILE), mode);

    if (f == NULL) {
        line("fopen(\"%s\") failed", mode);
    }
    return f;
}

/* fread(buf, size, count) as printed, with ftell and the flags after. */
static void show_fread(const char *what, FILE *f, size_t size, size_t count)
{
    char buf[128];
    size_t n;
    long where;
    int bytes;

    n = fread(buf, size, count, f);
    where = ftell(f);
    bytes = (int)(n * size);
    line("%s: fread(%u, %u) %u [%s], ftell %ld, feof %s, ferror %s", what, (unsigned)size,
         (unsigned)count, (unsigned)n, esc(buf, bytes), where, yesno(feof(f) != 0),
         yesno(ferror(f) != 0));
}

static void show_fseek(const char *what, FILE *f, long offset, int origin)
{
    int r;
    int e;

    errno = 0;
    r = fseek(f, offset, origin);
    e = errno;
    line("%s: fseek(%ld, %d) %d errno %d, ftell %ld, feof %s", what, offset, origin, r, e,
         ftell(f), yesno(feof(f) != 0));
}

/* fwrite(text, size, count) as printed, with ftell after. */
static void show_fwrite(const char *what, FILE *f, const char *text, size_t size, size_t count)
{
    size_t n = fwrite(text, size, count, f);

    line("%s: fwrite(\"%s\", %u, %u) %u, ftell %ld, ferror %s", what, esc(text, (int)(size * count)),
         (unsigned)size, (unsigned)count, (unsigned)n, ftell(f), yesno(ferror(f) != 0));
}

static void sec_streams(void)
{
    FILE *f;

    scratch();

    /* Writing in text mode, then in binary mode. */
    f = open_file("w");
    if (f == NULL) {
        return;
    }
    line("\"w\": ftell at the start %ld", ftell(f));
    show_fwrite("\"w\"", f, "ab\ncd\n", 1, 6);
    show_fwrite("\"w\"", f, "xy\nz", 2, 2);
    show_fwrite("\"w\"", f, "q", 1, 0);
    show_fwrite("\"w\"", f, "q", 0, 1);
    show_fwrite("\"w\"", f, "abc", 2, 1);
    fclose(f);
    on_disk("\"w\" on disk");

    f = open_file("wb");
    if (f == NULL) {
        return;
    }
    show_fwrite("\"wb\"", f, "ab\ncd\n", 1, 6);
    show_fwrite("\"wb\"", f, "xy\nz", 2, 2);
    fclose(f);
    on_disk("\"wb\" on disk");

    /* Reading in text mode. */
    make_file(STREAM_FILE, "ab\r\ncd\r\nef", 10);
    f = open_file("r");
    if (f == NULL) {
        return;
    }
    line("\"r\": ftell at the start %ld", ftell(f));
    show_fread("\"r\"", f, 1, 4);
    show_fread("\"r\" short", f, 1, 100);
    show_fread("\"r\" at the end", f, 1, 100);
    clearerr(f);
    line("\"r\": clearerr, feof %s, ferror %s", yesno(feof(f) != 0), yesno(ferror(f) != 0));
    show_fseek("\"r\"", f, 0, SEEK_SET);
    show_fread("\"r\" items", f, 3, 2);
    show_fread("\"r\" a partial item", f, 3, 1);
    show_fseek("\"r\"", f, 4, SEEK_SET);
    show_fread("\"r\" from 4", f, 1, 2);
    show_fseek("\"r\"", f, 3, SEEK_SET);
    show_fread("\"r\" from 3, the LF of a CR LF", f, 1, 2);
    show_fseek("\"r\"", f, -2, SEEK_END);
    show_fread("\"r\" from the end", f, 1, 100);
    show_fseek("\"r\" at the end", f, 0, SEEK_END);
    show_fseek("\"r\"", f, 2, SEEK_SET);
    show_fseek("\"r\"", f, 2, SEEK_CUR);
    show_fread("\"r\" after SEEK_CUR", f, 1, 2);
    show_fseek("\"r\"", f, -1, SEEK_CUR);
    show_fread("\"r\" one back", f, 1, 2);
    show_fseek("\"r\" before the start", f, -1, SEEK_SET);
    show_fseek("\"r\" a bad origin", f, 0, 7);
    show_fwrite("\"r\"", f, "x", 1, 1);
    clearerr(f);
    line("\"r\": clearerr, feof %s, ferror %s", yesno(feof(f) != 0), yesno(ferror(f) != 0));
    fclose(f);

    /* Ctrl-Z ends a text read; binary reads past it. */
    make_file(STREAM_FILE, "ab\r\ncd\x1A" "ef", 9);
    f = open_file("r");
    if (f == NULL) {
        return;
    }
    show_fread("Ctrl-Z \"r\"", f, 1, 100);
    show_fread("Ctrl-Z \"r\" again", f, 1, 100);
    show_fseek("Ctrl-Z \"r\"", f, 0, SEEK_SET);
    show_fread("Ctrl-Z \"r\" from the start", f, 1, 100);
    fclose(f);
    f = open_file("rb");
    if (f == NULL) {
        return;
    }
    show_fread("Ctrl-Z \"rb\"", f, 1, 100);
    fclose(f);

    /* A "w+" stream: written, read back, written again at the end. */
    DeleteFileA(at(STREAM_FILE));
    f = open_file("w+");
    if (f == NULL) {
        return;
    }
    show_fwrite("\"w+\"", f, "hello\nworld", 1, 11);
    show_fseek("\"w+\"", f, 0, SEEK_SET);
    show_fread("\"w+\"", f, 1, 100);
    show_fseek("\"w+\"", f, 0, SEEK_END);
    show_fwrite("\"w+\"", f, "!\n", 1, 2);
    fclose(f);
    on_disk("\"w+\" on disk");
}

/* --- wstreams ------------------------------------------------------ */

/* A wide string as printed, to its terminator: printable ASCII as
   itself, CR and LF escaped so a line stays one line, any other unit
   as <U+XXXX>. */
static const char *wesc(const WCHAR *s)
{
    static char bufs[4][512];
    static int next;
    char *b = bufs[next++ & 3];
    int len = 0;
    int i;

    for (i = 0; s[i] != 0 && len < (int)sizeof bufs[0] - 10; i++) {
        if (s[i] == '\r') {
            len += sprintf(b + len, "\\r");
        } else if (s[i] == '\n') {
            len += sprintf(b + len, "\\n");
        } else if (s[i] >= 0x20 && s[i] < 0x7F) {
            b[len++] = (char)s[i];
        } else {
            len += sprintf(b + len, "<U+%04X>", (unsigned)s[i]);
        }
    }
    b[len] = 0;
    return b;
}

static void show_fgetws(const char *what, FILE *f, int n)
{
    WCHAR buf[32];
    WCHAR *r;

    r = fgetws(buf, n, f);
    if (r == NULL) {
        line("%s: fgetws(%d) NULL, feof %s, ferror %s", what, n, yesno(feof(f) != 0),
             yesno(ferror(f) != 0));
        return;
    }
    line("%s: fgetws(%d) [%s] returns the buffer %s, feof %s", what, n, wesc(buf),
         yesno(r == buf), yesno(feof(f) != 0));
}

static void show_fputws(const char *what, FILE *f, const WCHAR *s)
{
    int r;
    int e;

    errno = 0;
    r = fputws(s, f);
    e = errno;
    line("%s: fputws(\"%s\") %d errno %d, ferror %s", what, wesc(s), r, e, yesno(ferror(f) != 0));
}

static void sec_wstreams(void)
{
    FILE *f;

    scratch();

    /* Written in text mode, then in binary mode. */
    f = open_file("w");
    if (f == NULL) {
        return;
    }
    show_fputws("\"w\"", f, L"a\x00E9z\n");
    show_fputws("\"w\"", f, L"[\x03B1]");
    show_fputws("\"w\"", f, L"");
    fclose(f);
    on_disk("fputws \"w\" on disk");

    f = open_file("wb");
    if (f == NULL) {
        return;
    }
    show_fputws("\"wb\"", f, L"a\n");
    show_fputws("\"wb\"", f, L"[\x03B1]");
    fclose(f);
    on_disk("fputws \"wb\" on disk");

    /* Read in text mode, then in binary mode. */
    make_file(STREAM_FILE, "a\xE9z\r\nline2", 10);
    f = open_file("r");
    if (f == NULL) {
        return;
    }
    show_fgetws("\"r\"", f, 32);
    show_fgetws("\"r\"", f, 32);
    show_fgetws("\"r\" at the end", f, 32);
    show_fseek("\"r\"", f, 0, SEEK_SET);
    show_fgetws("\"r\" short", f, 3);
    show_fgetws("\"r\" the rest", f, 32);
    fclose(f);

    make_file(STREAM_FILE, "a\0\n\0b\0", 6);
    f = open_file("rb");
    if (f == NULL) {
        return;
    }
    show_fgetws("\"rb\"", f, 32);
    show_fgetws("\"rb\"", f, 32);
    show_fgetws("\"rb\" at the end", f, 32);
    fclose(f);

    make_file(STREAM_FILE, "a\0b", 3);
    f = open_file("rb");
    if (f == NULL) {
        return;
    }
    show_fgetws("\"rb\" an odd byte", f, 32);
    show_fgetws("\"rb\" an odd byte, again", f, 32);
    fclose(f);
}

/* --- getch --------------------------------------------------------- */

static void key(INPUT_RECORD *r, BOOL down, WORD vk, WORD scan, WCHAR ch, DWORD state)
{
    char *b = (char *)r;
    int i;

    for (i = 0; i < (int)sizeof *r; i++) {
        b[i] = 0;
    }
    r->EventType = KEY_EVENT;
    r->Event.KeyEvent.bKeyDown = down;
    r->Event.KeyEvent.wRepeatCount = 1;
    r->Event.KeyEvent.wVirtualKeyCode = vk;
    r->Event.KeyEvent.wVirtualScanCode = scan;
    r->Event.KeyEvent.uChar.UnicodeChar = ch;
    r->Event.KeyEvent.dwControlKeyState = state;
}

/* Each key pressed and released: 'a', a lone Shift, Shift+'Z', '1',
   Enter, Escape, Up (an enhanced key) and F1. */
static int queue_keys(INPUT_RECORD *rec)
{
    static const struct {
        WORD vk;
        WORD scan;
        WCHAR ch;
        DWORD state;
    } keys[] = {
        { 0x41, 0x1E, L'a', 0 },
        { VK_SHIFT, 0x2A, 0, SHIFT_PRESSED },
        { 0x5A, 0x2C, L'Z', SHIFT_PRESSED },
        { 0x31, 0x02, L'1', 0 },
        { VK_RETURN, 0x1C, L'\r', 0 },
        { VK_ESCAPE, 0x01, 0x1B, 0 },
        { VK_UP, 0x48, 0, ENHANCED_KEY },
        { VK_F1, 0x3B, 0, 0 },
    };
    int n = 0;
    int i;

    for (i = 0; i < (int)(sizeof keys / sizeof keys[0]); i++) {
        key(&rec[n++], TRUE, keys[i].vk, keys[i].scan, keys[i].ch, keys[i].state);
        key(&rec[n++], FALSE, keys[i].vk, keys[i].scan, keys[i].ch, keys[i].state);
    }
    return n;
}

static void sec_getch(void)
{
    INPUT_RECORD rec[32];
    HANDLE in;
    DWORD written = 0;
    BOOL r;
    int n, i, c;
    char codes[256];
    int len = 0;

    in = CreateFileA("CONIN$", GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, NULL,
                     OPEN_EXISTING, 0, NULL);
    line("CreateFileA(CONIN$): %s", yesno(in != INVALID_HANDLE_VALUE));
    if (in == INVALID_HANDLE_VALUE) {
        return;
    }
    arm();
    r = FlushConsoleInputBuffer(in);
    line("FlushConsoleInputBuffer: ret=%d err=%s", r, leif(r == 0));
    n = queue_keys(rec);
    arm();
    r = WriteConsoleInputW(in, rec, (DWORD)n, &written);
    line("WriteConsoleInputW(%d key events): ret=%d written=%lu err=%s", n, r, written, leif(r == 0));

    /* Never _getch without a key waiting: on the real machine it would
       wait for the keyboard. */
    codes[0] = 0;
    for (i = 0; i < 16 && _kbhit(); i++) {
        c = _getch();
        len += sprintf(codes + len, " 0x%02X", c);
    }
    line("_getch:%s", codes[0] != 0 ? codes : " nothing waiting");
    line("_getch calls: %d, then _kbhit: %d", i, _kbhit() != 0);

    FlushConsoleInputBuffer(in);
    CloseHandle(in);
}

/* --- textmode ------------------------------------------------------ */

/* Whether a file under SCRATCH exists. */
static const char *exists(const char *rel)
{
    return yesno(GetFileAttributesA(at(rel)) != INVALID_FILE_ATTRIBUTES);
}

/* ftell after each one-byte fread of a file holding `bytes`, opened in
   `mode`, to the end of the file and one read past it. */
static void ftell_trace(const char *what, const char *bytes, int n, const char *mode)
{
    char trace[256];
    char c;
    int len = 0;
    int i;
    FILE *f;

    make_file(STREAM_FILE, bytes, n);
    f = open_file(mode);
    if (f == NULL) {
        return;
    }
    for (i = 0; i < 16; i++) {
        size_t got = fread(&c, 1, 1, f);

        len += sprintf(trace + len, " %ld", ftell(f));
        if (got == 0) {
            break;
        }
    }
    fclose(f);
    line("ftell %s \"%s\":%s", what, mode, trace);
}

/* `mode`'s stream appending "def" to a file holding "abc" and Ctrl-Z. */
static void append_ctrlz(const char *mode)
{
    FILE *f;

    make_file(STREAM_FILE, "abc\x1A", 4);
    f = open_file(mode);
    if (f == NULL) {
        return;
    }
    fputs("def", f);
    fclose(f);
    on_disk(mode);
}

static void sec_textmode(void)
{
    char buf[16];
    int fd;
    int r1, r2;

    scratch();

    /* _read in text mode stops at Ctrl-Z, and stays there. */
    make_file(STREAM_FILE, "ab\x1A" "cd", 5);
    fd = _open(at(STREAM_FILE), _O_RDONLY | _O_TEXT);
    r1 = _read(fd, buf, sizeof buf);
    r2 = _read(fd, buf + 8, 8);
    line("_read _O_TEXT of \"ab^Zcd\": %d [%s], then %d", r1, esc(buf, r1 > 0 ? r1 : 0), r2);
    _close(fd);
    fd = _open(at(STREAM_FILE), _O_RDONLY | _O_BINARY);
    r1 = _read(fd, buf, sizeof buf);
    line("_read _O_BINARY of \"ab^Zcd\": %d [%s]", r1, esc(buf, r1 > 0 ? r1 : 0));
    _close(fd);

    /* A trailing Ctrl-Z, and the modes that open for appending. */
    append_ctrlz("a");
    append_ctrlz("a+");
    append_ctrlz("a+b");
    make_file(STREAM_FILE, "abc\x1A", 4);
    fd = _open(at(STREAM_FILE), _O_RDWR | _O_TEXT);
    _close(fd);
    on_disk("_open _O_RDWR | _O_TEXT, closed");
    make_file(STREAM_FILE, "abc\x1A", 4);
    fd = _open(at(STREAM_FILE), _O_WRONLY | _O_TEXT);
    _close(fd);
    on_disk("_open _O_WRONLY | _O_TEXT, closed");

    /* ftell in text mode: CR LF, bare LF, Ctrl-Z; and binary. */
    ftell_trace("CR LF", "ab\r\ncd\r\n", 8, "r");
    ftell_trace("bare LF", "a\nb\nc\n", 6, "r");
    ftell_trace("Ctrl-Z", "a\r\nb\x1A" "cd", 7, "r");
    ftell_trace("CR LF", "ab\r\ncd\r\n", 8, "rb");
}

/* --- modes --------------------------------------------------------- */

/* "ab\r\ncd" read whole through fopen in `mode`. */
static void read_mode(const char *mode)
{
    char buf[32];
    size_t n;
    FILE *f;

    make_file(STREAM_FILE, "ab\r\ncd", 6);
    errno = 0;
    f = fopen(at(STREAM_FILE), mode);
    if (f == NULL) {
        line("fopen(\"%s\"): NULL errno %d", mode, errno);
        return;
    }
    n = fread(buf, 1, sizeof buf, f);
    fclose(f);
    line("fopen(\"%s\") reads [%s]", mode, esc(buf, (int)n));
}

static void sec_modes(void)
{
    char buf[32];
    size_t n;
    FILE *f;
    int fd;

    scratch();
    read_mode("r");
    read_mode("rt");
    read_mode("rb");
    read_mode("rtb");
    read_mode("rbt");
    read_mode("rzb");
    read_mode("r+b");
    read_mode("q");
    read_mode("");

    DeleteFileA(at(STREAM_FILE));
    f = fopen(at(STREAM_FILE), "wb+");
    if (f != NULL) {
        fwrite("a\nb", 1, 3, f);
        fseek(f, 0, SEEK_SET);
        n = fread(buf, 1, sizeof buf, f);
        line("\"wb+\": written then read back [%s]", esc(buf, (int)n));
        fclose(f);
        on_disk("\"wb+\" on disk");
    }

    /* "D" and _O_TEMPORARY delete the file at its last close; "T" and
       _O_SHORT_LIVED keep it. */
    f = fopen(at("d.txt"), "w+D");
    line("fopen(\"w+D\"): %s, the file while open: %s", yesno(f != NULL), exists("d.txt"));
    if (f != NULL) {
        fputs("x", f);
        fclose(f);
    }
    line("\"w+D\" after fclose: the file exists %s", exists("d.txt"));
    f = fopen(at("t.txt"), "w+T");
    if (f != NULL) {
        fputs("x", f);
        fclose(f);
    }
    line("fopen(\"w+T\"): %s, after fclose: the file exists %s", yesno(f != NULL), exists("t.txt"));
    fd = _open(at("o.txt"), _O_CREAT | _O_RDWR | _O_TEMPORARY, _S_IREAD | _S_IWRITE);
    line("_open(_O_TEMPORARY): %s, the file while open: %s", yesno(fd != -1), exists("o.txt"));
    _close(fd);
    line("_O_TEMPORARY after _close: the file exists %s", exists("o.txt"));
    fd = _open(at("s.txt"), _O_CREAT | _O_RDWR | _O_SHORT_LIVED, _S_IREAD | _S_IWRITE);
    _close(fd);
    line("_open(_O_SHORT_LIVED): %s, after _close: the file exists %s", yesno(fd != -1),
         exists("s.txt"));
}

/* --- nfiles -------------------------------------------------------- */

/* _flushall and _fcloseall, through GetProcAddress: the program still
   loads where msvcrt.dll lacks them. */
typedef int (__cdecl *count_fn)(void);

#define NFILES 40

static void sec_nfiles(void)
{
    FILE *files[NFILES];
    char name[16];
    count_fn p_flushall;
    count_fn p_fcloseall;
    int opened_ok = 0;
    int first_failure = -1;
    int failure_errno = 0;
    int i;

    scratch();
    p_flushall = (count_fn)GetProcAddress(GetModuleHandleA("msvcrt.dll"), "_flushall");
    p_fcloseall = (count_fn)GetProcAddress(GetModuleHandleA("msvcrt.dll"), "_fcloseall");
    for (i = 0; i < NFILES; i++) {
        sprintf(name, "n%02d.txt", i);
        errno = 0;
        files[i] = fopen(at(name), "w");
        if (files[i] != NULL) {
            opened_ok++;
            fputs("x", files[i]);
        } else if (first_failure < 0) {
            first_failure = i + 1;
            failure_errno = errno;
        }
    }
    line("fopen of %d files: %d opened, first failure %d errno %d", NFILES, opened_ok, first_failure,
         failure_errno);
    if (p_flushall == NULL || p_fcloseall == NULL) {
        line("_flushall: %s, _fcloseall: %s", p_flushall ? "yes" : "no export",
             p_fcloseall ? "yes" : "no export");
        for (i = 0; i < NFILES; i++) {
            if (files[i] != NULL) {
                fclose(files[i]);
            }
        }
        return;
    }
    line("n00.txt before _flushall: [%s]", contents("n00.txt"));
    line("_flushall: %d", p_flushall());
    line("n00.txt and n39.txt after: [%s] [%s]", contents("n00.txt"), contents("n39.txt"));
    line("_fcloseall: %d", p_fcloseall());
    line("_fcloseall again: %d", p_fcloseall());
    files[0] = fopen(at("n00.txt"), "r");
    line("fopen after _fcloseall: %s", yesno(files[0] != NULL));
    if (files[0] != NULL) {
        fclose(files[0]);
    }
}

/* --- conctrlz ------------------------------------------------------ */

/* Lines typed at the console, queued on its input (WriteConsoleInputW)
   before anything reads them: "abc^Z", "^Z", "xy", and two spare lines
   so no read ever waits for the keyboard. */
static int queue_line(INPUT_RECORD *rec, int n, const char *text)
{
    static const WORD scans[26] = {
        0x1E, 0x30, 0x2E, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32,
        0x31, 0x18, 0x19, 0x10, 0x13, 0x1F, 0x14, 0x16, 0x2F, 0x11, 0x2D, 0x15, 0x2C
    };
    int i;

    for (i = 0; text[i] != 0; i++) {
        if (text[i] == '^') {
            key(&rec[n++], TRUE, VK_CONTROL, 0x1D, 0, LEFT_CTRL_PRESSED);
            key(&rec[n++], TRUE, 0x5A, 0x2C, 0x1A, LEFT_CTRL_PRESSED);
            key(&rec[n++], FALSE, 0x5A, 0x2C, 0x1A, LEFT_CTRL_PRESSED);
            key(&rec[n++], FALSE, VK_CONTROL, 0x1D, 0, 0);
        } else {
            WORD vk = (WORD)(text[i] - 'a' + 'A');
            WORD scan = scans[text[i] - 'a'];

            key(&rec[n++], TRUE, vk, scan, (WCHAR)text[i], 0);
            key(&rec[n++], FALSE, vk, scan, (WCHAR)text[i], 0);
        }
    }
    key(&rec[n++], TRUE, VK_RETURN, 0x1C, L'\r', 0);
    key(&rec[n++], FALSE, VK_RETURN, 0x1C, L'\r', 0);
    return n;
}

/* fgets over a console stream, as printed. */
static void console_fgets(const char *what, FILE *f)
{
    char buf[32];
    char *r;
    int i;

    for (i = 0; i < (int)sizeof buf; i++) {
        buf[i] = 0;
    }
    r = fgets(buf, sizeof buf, f);
    line("%s: %s [%s], feof %s", what, r != NULL ? "a line" : "NULL", esc(buf, str_len(buf)),
         yesno(feof(f) != 0));
}

static void sec_conctrlz(void)
{
    INPUT_RECORD rec[96];
    HANDLE in;
    HANDLE flush;
    DWORD mode = 0;
    DWORD written = 0;
    FILE *f;
    int fd;
    int n = 0;

    in = CreateFileA("CONIN$", GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, NULL,
                     OPEN_EXISTING, 0, NULL);
    line("CreateFileA(CONIN$): %s", yesno(in != INVALID_HANDLE_VALUE));
    if (in == INVALID_HANDLE_VALUE) {
        return;
    }
    flush = CreateFileA("CONIN$", GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE,
                        NULL, OPEN_EXISTING, 0, NULL);
    GetConsoleMode(in, &mode);
    SetConsoleMode(in, ENABLE_LINE_INPUT | ENABLE_PROCESSED_INPUT);
    FlushConsoleInputBuffer(in);
    n = queue_line(rec, n, "abc^");
    n = queue_line(rec, n, "^");
    n = queue_line(rec, n, "xy");
    n = queue_line(rec, n, "spare");
    n = queue_line(rec, n, "spare");
    WriteConsoleInputW(in, rec, (DWORD)n, &written);
    line("queued: %s", yesno(written == (DWORD)n));

    fd = _open_osfhandle((long)in, _O_RDONLY | _O_TEXT);
    f = fd != -1 ? _fdopen(fd, "r") : NULL;
    if (f == NULL) {
        line("_fdopen over CONIN$: failed");
        CloseHandle(in);
    } else {
        console_fgets("fgets \"abc^Z\", \"^Z\"", f);
        clearerr(f);
        console_fgets("clearerr, fgets \"xy\"", f);
        fclose(f);
    }
    SetConsoleMode(flush, mode);
    FlushConsoleInputBuffer(flush);
    CloseHandle(flush);
}

/* --- vformat ------------------------------------------------------- */

static int vpr(const char *fmt, ...)
{
    va_list ap;
    int n;

    va_start(ap, fmt);
    n = vprintf(fmt, ap);
    va_end(ap);
    fflush(stdout);
    return n;
}

static int vfpr(FILE *f, const char *fmt, ...)
{
    va_list ap;
    int n;

    va_start(ap, fmt);
    n = vfprintf(f, fmt, ap);
    va_end(ap);
    return n;
}

static int vspr(char *b, const char *fmt, ...)
{
    va_list ap;
    int n;

    va_start(ap, fmt);
    n = vsprintf(b, fmt, ap);
    va_end(ap);
    return n;
}

static int vwpr(const WCHAR *fmt, ...)
{
    va_list ap;
    int n;

    va_start(ap, fmt);
    n = vwprintf(fmt, ap);
    va_end(ap);
    fflush(stdout);
    return n;
}

static int vfwpr(FILE *f, const WCHAR *fmt, ...)
{
    va_list ap;
    int n;

    va_start(ap, fmt);
    n = vfwprintf(f, fmt, ap);
    va_end(ap);
    return n;
}

static void sec_vformat(void)
{
    char b[128];
    FILE *f;
    int n;

    scratch();
    n = vspr(b, "%d|%s|%5.2f", 42, "x", 3.14159);
    line("vsprintf(\"%%d|%%s|%%5.2f\", 42, \"x\", 3.14159): ret=%d [%s]", n, esc(b, n));
    n = vspr(b, "");
    line("vsprintf(\"\"): ret=%d [%s]", n, esc(b, n > 0 ? n : 0));

    n = vpr("vprintf: %d [%s]\n", 42, "x");
    line("vprintf returned %d", n);
    n = vfpr(stderr, "vfprintf(stderr): %d\n", 7);
    line("vfprintf(stderr) returned %d", n);

    f = open_stream("vf.txt", GENERIC_READ | GENERIC_WRITE, CREATE_ALWAYS, _O_BINARY, "w+");
    if (f != NULL) {
        n = vfpr(f, "%d|%s", 42, "x");
        fclose(f);
        line("vfprintf(file, \"%%d|%%s\", 42, \"x\"): ret=%d; the file: [%s]", n, contents("vf.txt"));
    }

    n = vwpr(L"vwprintf: %d [%s]\n", 42, L"wide");
    line("vwprintf returned %d", n);
    f = open_stream("vfw.txt", GENERIC_READ | GENERIC_WRITE, CREATE_ALWAYS, _O_BINARY, "w+");
    if (f != NULL) {
        n = vfwpr(f, L"%d|%s", 42, L"wide");
        fclose(f);
        line("vfwprintf(file, L\"%%d|%%s\", 42, L\"wide\"): ret=%d; the file: [%s]", n, contents("vfw.txt"));
    }
}

/* --- scan ---------------------------------------------------------- */

/* Pipe `text` onto descriptor 0: the saved descriptor, or -1. */
static int stdin_from(const char *text)
{
    int fds[2];
    int saved;

    if (_pipe(fds, 256, _O_TEXT) == -1) {
        return -1;
    }
    _write(fds[1], text, (unsigned)str_len(text));
    _close(fds[1]);
    saved = _dup(0);
    _dup2(fds[0], 0);
    _close(fds[0]);
    return saved;
}

static void stdin_back(int saved)
{
    if (saved != -1) {
        _dup2(saved, 0);
        _close(saved);
    }
}

static void sec_scan(void)
{
    FILE *f;
    char s[32];
    WCHAR wbuf[32];
    int i;
    int r;
    int saved;

    scratch();
    make_file("sc.txt", "42 abc 3.5\n", 11);
    f = open_stream("sc.txt", GENERIC_READ, OPEN_EXISTING, _O_TEXT, "r");
    if (f != NULL) {
        i = 0;
        s[0] = 0;
        r = fscanf(f, "%d %s", &i, s);
        line("fscanf(f, \"%%d %%s\") over \"42 abc 3.5\": ret=%d i=%d s=[%s]", r, i, s);
        fclose(f);
    }

    make_file("scw.txt", "7 xy\n", 5);
    f = open_stream("scw.txt", GENERIC_READ, OPEN_EXISTING, _O_TEXT, "r");
    if (f != NULL) {
        i = 0;
        wbuf[0] = 0;
        r = fwscanf(f, L"%d %s", &i, wbuf);
        line("fwscanf(f, L\"%%d %%s\") over \"7 xy\": ret=%d i=%d s=[%s]", r, i, ws(wbuf));
        fclose(f);
    }

    saved = stdin_from("9 zz\n");
    if (saved != -1) {
        i = 0;
        s[0] = 0;
        r = scanf("%d %s", &i, s);
        line("scanf(\"%%d %%s\") from the piped stdin \"9 zz\": ret=%d i=%d s=[%s]", r, i, s);
        i = 0;
        wbuf[0] = 0;
        r = wscanf(L"%d %s", &i, wbuf);
        line("wscanf(L\"%%d %%s\") from the same stdin: ret=%d i=%d s=[%s]", r, i, ws(wbuf));
        stdin_back(saved);
    }

    /* The red path: no digits at all. */
    saved = stdin_from("zz\n");
    if (saved != -1) {
        i = -1;
        r = scanf("%d", &i);
        line("scanf(\"%%d\") over \"zz\": ret=%d i=%d", r, i);
        stdin_back(saved);
    }
}

/* --- unget --------------------------------------------------------- */

/* Read one byte through fread (an export F2K's msvcrt has): the
   character, or EOF. */
static int read1(FILE *f)
{
    char c;

    return fread(&c, 1, 1, f) == 1 ? (unsigned char)c : -1;
}

static void sec_unget(void)
{
    FILE *f;
    int c;

    scratch();
    make_file("ug.txt", "ab", 2);
    f = open_stream("ug.txt", GENERIC_READ, OPEN_EXISTING, _O_TEXT, "r");
    if (f != NULL) {
        c = ungetc('z', f);
        line("ungetc('z', f): ret=0x%02X; then read1: 0x%02X, 0x%02X, 0x%02X, EOF %s", c, read1(f), read1(f),
             read1(f), yesno(read1(f) == -1));
        c = ungetc('y', f);
        line("ungetc('y', f) at EOF: ret=0x%02X; read1: 0x%02X", c, read1(f));
        fclose(f);
    }

    f = open_stream("ug.txt", GENERIC_READ | GENERIC_WRITE, CREATE_ALWAYS, _O_TEXT, "w+");
    if (f != NULL) {
        fputs("ab", f);
        fseek(f, 0, SEEK_SET);
        c = ungetwc(L'z', f);
        line("ungetwc(L'z', f): ret=0x%04X; then read1: 0x%02X, 0x%02X", c, read1(f), read1(f));
        fclose(f);
    }

    /* The red path: a stream opened for writing only. */
    f = open_stream("ugw.txt", GENERIC_WRITE, CREATE_ALWAYS, _O_TEXT, "w");
    if (f != NULL) {
        errno = 0;
        c = ungetc('x', f);
        line("ungetc('x', a write-only stream): ret=0x%02X errno %d", c, errno);
        fclose(f);
    }
}

/* --- popen --------------------------------------------------------- */

static void sec_popen(void)
{
    FILE *f;
    char buf[64];
    int r;
    int e;

    scratch();
    errno = 0;
    f = _popen("cmd /c echo popen-line", "r");
    e = errno;
    line("_popen(\"cmd /c echo popen-line\", \"r\"): a stream %s errno %d", yesno(f != NULL), e);
    if (f != NULL) {
        buf[0] = 0;
        line("fgets over the pipe: [%s]", fgets(buf, sizeof buf, f) == NULL ? "NULL" : esc(buf, str_len(buf)));
        errno = 0;
        r = _pclose(f);
        e = errno;
        line("_pclose: ret=%d errno %d", r, e);
    }

    errno = 0;
    f = _popen("cmd /c exit 7", "r");
    e = errno;
    if (f != NULL) {
        line("_popen(\"cmd /c exit 7\", \"r\"): a stream %s errno %d", yesno(f != NULL), e);
        errno = 0;
        r = _pclose(f);
        e = errno;
        line("_pclose after \"exit 7\": ret=%d errno %d", r, e);
    }

    /* The red path: an unknown mode letter. */
    errno = 0;
    f = _popen("cmd /c echo x", "q");
    e = errno;
    line("_popen(..., \"q\"): a stream %s errno %d", yesno(f != NULL), e);
    if (f != NULL) {
        _pclose(f);
    }
}

/* --- pipe ---------------------------------------------------------- */

/* __doserrno is a data export: its address is the variable's own. */
static DWORD *doserrno_var(void)
{
    return (DWORD *)GetProcAddress(GetModuleHandleA("msvcrt.dll"), "__doserrno");
}

static void sec_pipe(void)
{
    DWORD *doserrno = doserrno_var();
    int fds[2];
    char buf[8];
    int r;
    int e;
    int got;

    line("msvcrt exports __doserrno %s", yesno(doserrno != NULL));
    line("_isatty(0) %s, _isatty(1) %s, _isatty(2) %s, _isatty(9) %s", yesno(_isatty(0)), yesno(_isatty(1)),
         yesno(_isatty(2)), yesno(_isatty(9)));

    errno = 0;
    r = _pipe(fds, 256, _O_TEXT);
    e = errno;
    line("_pipe(fds, 256, _O_TEXT): ret=%d errno %d, fds %d %d", r, e, fds[0], fds[1]);
    if (r == 0) {
        _write(fds[1], "hi", 2);
        got = _read(fds[0], buf, sizeof buf);
        line("_write(\"hi\") then _read: got=%d [%s]", got, esc(buf, got));
        errno = 0;
        r = _close(fds[0]);
        e = errno;
        line("_close(fds[0]): ret=%d errno %d", r, e);
        errno = 0;
        r = _close(fds[0]);
        e = errno;
        line("_close(fds[0]) again: ret=%d errno %d", r, e);
        if (doserrno != NULL) {
            line("__doserrno after the failed _close: %lu", *doserrno);
        }
        _close(fds[1]);
    }
}

static const section_t sections[] = {
    { "osfhandle", sec_osfhandle, F2KT_ALWAYS },
    { "dup", sec_dup, F2KT_ALWAYS },
    { "setmode", sec_setmode, F2KT_ALWAYS },
    { "stdio", sec_stdio, F2KT_ALWAYS },
    { "fgets", sec_fgets, F2KT_ALWAYS },
    { "streams", sec_streams, F2KT_ALWAYS },
    { "wstreams", sec_wstreams, F2KT_ALWAYS },
    { "getch", sec_getch, F2KT_ALWAYS },
    { "textmode", sec_textmode, F2KT_ALWAYS },
    { "modes", sec_modes, F2KT_ALWAYS },
    { "nfiles", sec_nfiles, F2KT_ALWAYS },
    { "conctrlz", sec_conctrlz, F2KT_ALWAYS },
    { "vformat", sec_vformat, F2KT_ALWAYS },
    { "scan", sec_scan, F2KT_ALWAYS },
    { "unget", sec_unget, F2KT_ALWAYS },
    { "popen", sec_popen, F2KT_ALWAYS },
    { "pipe", sec_pipe, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("fd", sections, argc, argv);
}
