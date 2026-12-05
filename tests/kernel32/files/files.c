/*
 * files - the read side of the file API over a known data tree.
 *
 * Reads tests/files/DATA (scripts/gen-files-data.py writes it; every
 * byte is defined by a formula, so the fixture verifies what it reads).
 * Paths are built from the directory of the program's own image, so the
 * same binary finds the tree wherever it runs; nothing machine-specific
 * is printed (no absolute paths, no timestamps, no free space).
 *
 * Capture on a FAT32 volume where possible: F2K's boot volume is FAT32,
 * and the file system name, attribute and timestamp details differ on
 * NTFS. Run setup.bat once first: it sets RDONLY.TXT read-only and
 * HIDDEN.TXT hidden (git cannot carry those attributes).
 *
 * Sections (run all with no argument, or one by name):
 *
 *   open        CreateFileA over path forms (case, forward slashes, . and
 *               .., long and short names, subdirectories, relative to a
 *               SetCurrentDirectoryA directory) and its failures (missing
 *               file or directory, a directory, wildcards, a trailing
 *               backslash, an overlong path, CREATE_NEW on an existing
 *               file, write access to a read-only file);
 *               GetCurrentDirectoryA, GetFullPathNameA, GetShortPathNameA
 *   read        ReadFile in chunks of 1, 7, 511, 512, 513, 4096, 65536
 *               and 200000 bytes; at, across and past end of file; empty
 *               and exactly sector- and page-sized files; a buffer the
 *               process cannot write
 *   seek        SetFilePointer from the start, the current position and
 *               the end; past the end; negative results; the high dword;
 *               bad move methods and handles
 *   meta        GetFileSize, GetFileType, GetFileAttributesA/ExA,
 *               GetFileInformationByHandle, GetFileTime, GetDriveTypeA,
 *               GetDiskFreeSpaceA, GetVolumeInformationA
 *   find        FindFirstFileA/FindNextFileA/FindClose over patterns
 *               (listings are sorted before printing)
 *   handles     64 handles to one file, independent positions, a
 *               duplicated handle sharing its position, share modes,
 *               closed handles
 *   crt         fopen/fread/fseek/ftell/fgets in binary and text modes,
 *               _open/_read/_lseek, _stat, _findfirst, _access, _fullpath
 *   mapping     a read-only file mapping: whole-file and offset views,
 *               view granularity, mapping past the end, an empty file,
 *               a write through a read-only view
 *   concurrent  three threads reading the tree at once
 *   search      SearchPathA over an explicit path (one directory, a
 *               list, a missing one, a relative one), the extension
 *               added only to a name without one, relative and absolute
 *               names, a directory, a missing file; the default search
 *               (lpPath NULL) from DATA\SUB\DEEP: the current directory,
 *               the image's directory, kernel32.dll in the system
 *               directory (relations only); the return with and without
 *               room (the size needed, terminator included) and
 *               lpFilePart
 *   diskfree    GetDiskFreeSpaceExA on the current volume's root, NULL,
 *               directories with and without a trailing backslash, a
 *               file, a missing directory, a drive letter with no
 *               volume: the return, the error and how the sizes relate,
 *               never the sizes
 *   slots       which handle value an open takes after SetCurrentDirectoryA
 *               to the current directory (as GetCurrentDirectoryA spells
 *               it, lower case, with a trailing backslash), to another
 *               directory and back: a fresh slot, or one the call freed;
 *               and which freed slot the next opens take (relations
 *               only, never the values)
 *   flags       GetHandleInformation and SetHandleInformation on files:
 *               inheritable and not, the masks, HANDLE_FLAG_PROTECT_FROM_
 *               CLOSE (CloseHandle refused, a duplicate's flags,
 *               DUPLICATE_CLOSE_SOURCE), pseudo and NULL handles; then
 *               ntdll's NtQueryObject and NtSetInformationObject on
 *               ObjectHandleFlagInformation (class 4): lengths and
 *               statuses
 *   dupshare    a handle and its duplicate (one file object, one
 *               position): one thread reads BIG.BIN through the first in
 *               30000-byte reads while another queries the position
 *               (ntdll's NtQueryInformationFile, FilePositionInformation:
 *               SetFilePointer's FILE_CURRENT is a query then a set, and
 *               a read between the two would be undone by the set), the
 *               size and the file information through the duplicate, as
 *               relations; then a seek through the duplicate and a read
 *               through the first
 *   imagesec    an image section of the program's own file
 *               (CreateFileMappingA, SEC_IMAGE) outliving the file's
 *               handle: a view mapped after the close, its headers
 *               against the loaded image's; then thirty image sections
 *               made while another thread closes the file's handle: each
 *               a section or ERROR_INVALID_HANDLE
 *   devpath     GetFullPathNameA/W over forms that need no current
 *               directory: UNC paths (a share with and without its trailing
 *               separator, .. above the share, a server alone, forward
 *               slashes), \\.\ and \\?\ forms, device names (CON, nul,
 *               nul.txt, C:\x\CON, C:\x\con.txt, C:\x\COM1:) and one that
 *               is not (CONX); the size a short buffer is told (0, 4, the
 *               length, the length and the terminator), and a 1112-
 *               character path with a MAX_PATH buffer and a large one. Then
 *               devices opened by name: NUL, nul.txt, \\.\NUL and DATA\NUL
 *               (a write and a read each), and CON for reading, writing and
 *               both (opened, never written)
 *   pagefile    the paging file, pagefile.sys at the system drive's root,
 *               which the memory manager holds open: the drive's file
 *               system, CreateFileA for reading, writing, attributes only,
 *               no access and an overwrite, GetFileAttributesA/ExA,
 *               FindFirstFileA (its attributes; the size never printed),
 *               DeleteFileA and MoveFileA
 *
 * The opens, paths, metadata, listings and mappings run twice: through
 * the A calls, then through their W twins on the same paths (converted
 * through the ANSI code page, as the A calls convert theirs); the W lines
 * carry the W names, or "(W)". The open, find and mapping blocks run whole
 * twice; meta, handles, search and diskfree add each W observation after
 * its A one; devpath runs its paths, then its devices, both ways.
 *
 * Build (real Windows 2000 machine, MSVC 6):
 *   cl /nologo files.c
 */

#include "../common/f2kt.h"
#include <stdlib.h>
#include <errno.h>
#include <io.h>
#include <fcntl.h>
#include <sys/types.h>
#include <sys/stat.h>
#include <ctype.h>

#define BIG_SIZE 150000

static char base[MAX_PATH];         /* the image's directory, with its trailing backslash */
static WCHAR wbase[MAX_PATH];       /* the same, through the ANSI code page */

static void init_base(void)
{
    char *p;

    GetModuleFileNameA(NULL, base, sizeof base);
    p = strrchr(base, '\\');
    if (p != NULL) {
        p[1] = 0;
    } else {
        base[0] = 0;
    }
    MultiByteToWideChar(CP_ACP, 0, base, -1, wbase, MAX_PATH);
}

/* `rel` under the image's directory; rotating buffers. */
static const char *at(const char *rel)
{
    static char bufs[4][2 * MAX_PATH];
    static int next;
    char *b = bufs[next++ & 3];

    sprintf(b, "%s%s", base, rel);
    return b;
}

/* The same for the W calls (it calls no API). */
static const WCHAR *wat(const WCHAR *rel)
{
    static WCHAR bufs[4][2 * MAX_PATH];
    static int next;
    WCHAR *b = bufs[next++ & 3];

    wcscpy(b, wbase);
    wcscat(b, rel);
    return b;
}

/* `s` through the ANSI code page, as the A calls convert their strings;
 * rotating buffers. It calls MultiByteToWideChar: call it before arm(). */
static const WCHAR *widen(const char *s)
{
    static WCHAR bufs[4][2 * MAX_PATH];
    static int next;
    WCHAR *b = bufs[next++ & 3];

    if (MultiByteToWideChar(CP_ACP, 0, s, -1, b, 2 * MAX_PATH) == 0) {
        b[0] = 0;
    }
    return b;
}

static BYTE big_byte(DWORD i)
{
    return (BYTE)(i % 251);
}

static int big_ok(const BYTE *p, DWORD offset, DWORD n)
{
    DWORD i;

    for (i = 0; i < n; i++) {
        if (p[i] != big_byte(offset + i)) {
            return 0;
        }
    }
    return 1;
}

static HANDLE open_read(const char *rel)
{
    return CreateFileA(at(rel), GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, 0, NULL);
}

static HANDLE open_read_w(const WCHAR *rel)
{
    return CreateFileW(wat(rel), GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, 0, NULL);
}

static DWORD position(HANDLE h)
{
    return SetFilePointer(h, 0, NULL, FILE_CURRENT);
}

/* --- open ---------------------------------------------------------- */

static void try_open(int wide, const char *label, const char *path, DWORD access, DWORD disposition,
                     DWORD flags)
{
    const char *tag = wide ? " (W)" : "";
    const WCHAR *wpath = wide ? widen(path) : NULL;
    const char *p1;
    HANDLE h;
    char first = 0;
    DWORD got = 0;

    arm();
    h = wide ? CreateFileW(wpath, access, FILE_SHARE_READ, NULL, disposition, flags, NULL)
             : CreateFileA(path, access, FILE_SHARE_READ, NULL, disposition, flags, NULL);
    p1 = leif(h == INVALID_HANDLE_VALUE);
    if (h == INVALID_HANDLE_VALUE) {
        line("%s%s: INVALID_HANDLE_VALUE err=%s", label, tag, p1);
        return;
    }
    line("%s%s: opened err=%s", label, tag, p1);
    if (!(flags & FILE_FLAG_BACKUP_SEMANTICS)) {
        ReadFile(h, &first, 1, &got, NULL);
        line("%s%s: first byte %02X (%lu read)", label, tag, (unsigned)(BYTE)first, got);
    }
    CloseHandle(h);
}

/* The path forms and the current directory, through the A calls or (wide) their W twins. */
static void open_paths(int wide)
{
    const char *aw = wide ? "W" : "A";
    char longpath[400];
    char buf[MAX_PATH];
    WCHAR wbuf[MAX_PATH];
    char *file_part;
    WCHAR *wfile_part;
    const WCHAR *wpath;
    const char *p1;
    DWORD n;
    BOOL r;
    int i, ok;

    try_open(wide, "DATA\\SMALL.TXT", at("DATA\\SMALL.TXT"), GENERIC_READ, OPEN_EXISTING, 0);
    try_open(wide, "lower case", at("data\\small.txt"), GENERIC_READ, OPEN_EXISTING, 0);
    try_open(wide, "forward slash", at("DATA/SMALL.TXT"), GENERIC_READ, OPEN_EXISTING, 0);
    try_open(wide, "dot components", at("DATA\\.\\SUB\\..\\SMALL.TXT"), GENERIC_READ, OPEN_EXISTING, 0);
    try_open(wide, "long name", at("DATA\\Long File Name.txt"), GENERIC_READ, OPEN_EXISTING, 0);
    try_open(wide, "long name, other case", at("DATA\\LONG FILE NAME.TXT"), GENERIC_READ, OPEN_EXISTING, 0);
    try_open(wide, "short name", at("DATA\\LONGFI~1.TXT"), GENERIC_READ, OPEN_EXISTING, 0);
    try_open(wide, "subdirectories", at("DATA\\SUB\\DEEP\\LEAF.TXT"), GENERIC_READ, OPEN_EXISTING, 0);
    try_open(wide, "OPEN_ALWAYS on an existing file", at("DATA\\SMALL.TXT"), GENERIC_READ, OPEN_ALWAYS, 0);
    try_open(wide, "missing file", at("DATA\\NOSUCH.TXT"), GENERIC_READ, OPEN_EXISTING, 0);
    try_open(wide, "missing directory", at("NODIR\\SMALL.TXT"), GENERIC_READ, OPEN_EXISTING, 0);
    try_open(wide, "a directory", at("DATA\\SUB"), GENERIC_READ, OPEN_EXISTING, 0);
    try_open(wide, "a directory, backup semantics", at("DATA\\SUB"), GENERIC_READ, OPEN_EXISTING,
             FILE_FLAG_BACKUP_SEMANTICS);
    try_open(wide, "a wildcard", at("DATA\\SMA*.TXT"), GENERIC_READ, OPEN_EXISTING, 0);
    try_open(wide, "a trailing backslash", at("DATA\\SMALL.TXT\\"), GENERIC_READ, OPEN_EXISTING, 0);
    try_open(wide, "a file used as a directory", at("DATA\\SMALL.TXT\\X"), GENERIC_READ, OPEN_EXISTING, 0);
    try_open(wide, "an empty path", "", GENERIC_READ, OPEN_EXISTING, 0);
    strcpy(longpath, base);
    for (i = strlen(longpath); i < 300; i++) {
        longpath[i] = 'A';
    }
    longpath[300] = 0;
    try_open(wide, "a 300-character path", longpath, GENERIC_READ, OPEN_EXISTING, 0);
    try_open(wide, "CREATE_NEW on an existing file", at("DATA\\SMALL.TXT"), GENERIC_READ | GENERIC_WRITE,
             CREATE_NEW, 0);
    try_open(wide, "write access to a read-only file", at("DATA\\RDONLY.TXT"), GENERIC_WRITE, OPEN_EXISTING, 0);
    /* FS-15: Win32 strips trailing dots and spaces from a path's last component; whether from the
       others too, and what a `...` component does, is what these capture. */
    try_open(wide, "a trailing dot on a directory", at("DATA.\\SMALL.TXT"), GENERIC_READ, OPEN_EXISTING, 0);
    try_open(wide, "a trailing space on a directory", at("DATA \\SMALL.TXT"), GENERIC_READ, OPEN_EXISTING, 0);
    try_open(wide, "trailing dots and spaces on the file", at("DATA\\SMALL.TXT. ."), GENERIC_READ, OPEN_EXISTING,
             0);
    try_open(wide, "a ... component", at("DATA\\...\\SMALL.TXT"), GENERIC_READ, OPEN_EXISTING, 0);

    arm();
    r = wide ? SetCurrentDirectoryW(wbase) : SetCurrentDirectoryA(base);
    line("SetCurrentDirectory%s(image directory): ret=%d err=%s", aw, r, leif(r == 0));
    if (wide) {
        n = GetCurrentDirectoryW(MAX_PATH, wbuf);
        wcscat(wbuf, n > 0 && wbuf[n - 1] == L'\\' ? L"" : L"\\");
        ok = n > 0 && _wcsicmp(wbuf, wbase) == 0;
    } else {
        n = GetCurrentDirectoryA(sizeof buf, buf);
        strcat(buf, n > 0 && buf[n - 1] == '\\' ? "" : "\\");
        ok = n > 0 && _stricmp(buf, base) == 0;
    }
    line("GetCurrentDirectory%s matches: %s", aw, yesno(ok));
    arm();
    n = wide ? GetCurrentDirectoryW(2, wbuf) : GetCurrentDirectoryA(2, buf);
    line("GetCurrentDirectory%s into 2 %s: returns the size needed %s err=%s", aw, wide ? "characters" : "bytes",
         yesno(n > 2), leif(n == 0));
    try_open(wide, "relative to the current directory", "DATA\\SMALL.TXT", GENERIC_READ, OPEN_EXISTING, 0);
    try_open(wide, "relative with a leading .\\", ".\\DATA\\SUB\\DEEP\\LEAF.TXT", GENERIC_READ, OPEN_EXISTING, 0);
    arm();
    r = wide ? SetCurrentDirectoryW(wat(L"DATA\\SUB")) : SetCurrentDirectoryA(at("DATA\\SUB"));
    line("SetCurrentDirectory%s(DATA\\SUB): ret=%d err=%s", aw, r, leif(r == 0));
    try_open(wide, "..\\SMALL.TXT from DATA\\SUB", "..\\SMALL.TXT", GENERIC_READ, OPEN_EXISTING, 0);
    arm();
    r = wide ? SetCurrentDirectoryW(wat(L"NODIR")) : SetCurrentDirectoryA(at("NODIR"));
    line("SetCurrentDirectory%s(missing): ret=%d err=%s", aw, r, leif(r == 0));
    if (wide) {
        SetCurrentDirectoryW(wbase);
    } else {
        SetCurrentDirectoryA(base);
    }

    if (wide) {
        n = GetFullPathNameW(L"DATA. \\SUB\\...\\X. .", MAX_PATH, wbuf, &wfile_part);
        line("GetFullPathNameW(DATA. \\SUB\\...\\X. .) under the image directory: [%s]",
             n > wcslen(wbase) && _wcsnicmp(wbuf, wbase, wcslen(wbase)) == 0 ? ws(wbuf + wcslen(wbase)) : "");
    } else {
        n = GetFullPathNameA("DATA. \\SUB\\...\\X. .", sizeof buf, buf, &file_part);
        line("GetFullPathNameA(DATA. \\SUB\\...\\X. .) under the image directory: [%s]",
             n > strlen(base) && _strnicmp(buf, base, strlen(base)) == 0 ? buf + strlen(base) : "");
    }

    if (wide) {
        wfile_part = NULL;
        arm();
        n = GetFullPathNameW(L"DATA\\SUB\\..\\SMALL.TXT", MAX_PATH, wbuf, &wfile_part);
        p1 = leif(n == 0);
        line("GetFullPathNameW: length matches %s, under the image directory %s, file part [%s] err=%s",
             yesno(n == wcslen(wbuf)), yesno(_wcsicmp(wbuf, wat(L"DATA\\SMALL.TXT")) == 0),
             n != 0 ? ws(wfile_part) : "", p1);
        wpath = wat(L"DATA\\Long File Name.txt");
        arm();
        n = GetShortPathNameW(wpath, wbuf, MAX_PATH);
        p1 = leif(n == 0);
        wfile_part = wcsrchr(wbuf, L'\\');
        line("GetShortPathNameW(long name): final component [%s] err=%s",
             n != 0 ? ws(wfile_part != NULL ? wfile_part + 1 : wbuf) : "", p1);
    } else {
        arm();
        n = GetFullPathNameA("DATA\\SUB\\..\\SMALL.TXT", sizeof buf, buf, &file_part);
        line("GetFullPathNameA: length matches %s, under the image directory %s, file part [%s] err=%s",
             yesno(n == strlen(buf)), yesno(_stricmp(buf, at("DATA\\SMALL.TXT")) == 0),
             n != 0 ? file_part : "", leif(n == 0));
        arm();
        n = GetShortPathNameA(at("DATA\\Long File Name.txt"), buf, sizeof buf);
        file_part = strrchr(buf, '\\');
        line("GetShortPathNameA(long name): final component [%s] err=%s",
             n != 0 ? (file_part != NULL ? file_part + 1 : buf) : "", leif(n == 0));
    }
}

static void sec_open(void)
{
    open_paths(0);
    open_paths(1);
}

/* --- read ---------------------------------------------------------- */

static BYTE chunk_buf[200000];

/* Read BIG.BIN from the start in `chunk`-byte reads up to `limit` bytes. */
static void read_in_chunks(DWORD chunk, DWORD limit)
{
    HANDLE h = open_read("DATA\\BIG.BIN");
    DWORD total = 0;
    DWORD calls = 0;
    DWORD got;
    int ok = h != INVALID_HANDLE_VALUE;

    while (ok && total < limit) {
        DWORD want = chunk < limit - total ? chunk : limit - total;

        if (!ReadFile(h, chunk_buf, want, &got, NULL)) {
            ok = 0;
            break;
        }
        calls++;
        if (got == 0) {
            break;
        }
        ok = big_ok(chunk_buf, total, got);
        total += got;
    }
    line("chunks of %lu up to %lu: %s, %lu bytes in %lu reads", chunk, limit, ok ? "ok" : "failed", total, calls);
    CloseHandle(h);
}

static void sec_read(void)
{
    HANDLE h;
    BYTE buf[1024];
    BYTE *guarded;
    const char *e;
    DWORD got;
    BOOL r;
    int i, ok;

    read_in_chunks(1, 2048);
    read_in_chunks(7, 16384);
    read_in_chunks(511, BIG_SIZE);
    read_in_chunks(512, BIG_SIZE);
    read_in_chunks(513, BIG_SIZE);
    read_in_chunks(4096, BIG_SIZE);
    read_in_chunks(65536, BIG_SIZE);
    read_in_chunks(200000, 200000);

    h = open_read("DATA\\BIG.BIN");
    SetFilePointer(h, BIG_SIZE - 10, NULL, FILE_BEGIN);
    r = ReadFile(h, buf, 100, &got, NULL);
    line("read across the end: ret=%d got %lu, bytes %s", r, got, yesno(big_ok(buf, BIG_SIZE - 10, got)));
    got = 7;
    arm();
    r = ReadFile(h, buf, 100, &got, NULL);
    line("read at the end: ret=%d got %lu err=%s", r, got, leif(r == 0));
    got = 7;
    r = ReadFile(h, buf, 0, &got, NULL);
    line("zero-byte read: ret=%d got %lu", r, got);
    SetFilePointer(h, BIG_SIZE + 5000, NULL, FILE_BEGIN);
    got = 7;
    r = ReadFile(h, buf, 100, &got, NULL);
    line("read past the end: ret=%d got %lu", r, got);

    guarded = (BYTE *)VirtualAlloc(NULL, 4096, MEM_RESERVE | MEM_COMMIT, PAGE_READONLY);
    SetFilePointer(h, 0, NULL, FILE_BEGIN);
    got = 7;
    arm();
    r = ReadFile(h, guarded, 100, &got, NULL);
    e = leif(r == 0);
    line("read into a read-only buffer: ret=%d got %lu err=%s, position after %lu", r, got, e, position(h));
    VirtualFree(guarded, 0, MEM_RELEASE);
    CloseHandle(h);

    h = open_read("DATA\\EMPTY.DAT");
    got = 7;
    r = ReadFile(h, buf, 100, &got, NULL);
    line("empty file: ret=%d got %lu", r, got);
    CloseHandle(h);

    h = open_read("DATA\\EXACT512.BIN");
    r = ReadFile(h, buf, 1024, &got, NULL);
    ok = got == 512;
    for (i = 0; ok && i < 512; i++) {
        ok = buf[i] == (BYTE)(i * 7);
    }
    line("512-byte file read with 1024: got %lu, bytes %s", got, yesno(ok));
    r = ReadFile(h, buf, 1024, &got, NULL);
    line("then: ret=%d got %lu", r, got);
    CloseHandle(h);

    h = open_read("DATA\\EXACT4K.BIN");
    ok = 1;
    for (i = 0; i < 4; i++) {
        r = ReadFile(h, buf, 1024, &got, NULL);
        ok &= r && got == 1024;
        for (got = 0; ok && got < 1024; got++) {
            ok = buf[got] == (BYTE)((i * 1024 + got) * 13);
        }
    }
    r = ReadFile(h, buf, 1024, &got, NULL);
    line("4096-byte file in four 1024-byte reads: %s, then got %lu", ok ? "ok" : "failed", got);
    CloseHandle(h);

    h = open_read("DATA\\SMALL.TXT");
    r = ReadFile(h, buf, sizeof buf, &got, NULL);
    buf[got < sizeof buf ? got : sizeof buf - 1] = 0;
    line("SMALL.TXT: got %lu, text matches %s", got, yesno(strcmp((char *)buf, "F2K files fixture: small text\r\n") == 0));
    CloseHandle(h);
}

/* --- seek ---------------------------------------------------------- */

static void sec_seek(void)
{
    HANDLE h = open_read("DATA\\BIG.BIN");
    BYTE buf[16];
    const char *e;
    DWORD r, got;
    LONG hi;

    r = SetFilePointer(h, 100, NULL, FILE_BEGIN);
    line("FILE_BEGIN 100: %lu", r);
    r = SetFilePointer(h, 50, NULL, FILE_CURRENT);
    ReadFile(h, buf, 4, &got, NULL);
    line("FILE_CURRENT +50: %lu, bytes there %s", r, yesno(got == 4 && big_ok(buf, 150, 4)));
    r = SetFilePointer(h, -20, NULL, FILE_CURRENT);
    line("FILE_CURRENT -20: %lu", r);
    r = SetFilePointer(h, -10, NULL, FILE_END);
    ReadFile(h, buf, 16, &got, NULL);
    line("FILE_END -10: %lu, read %lu bytes %s", r, got, yesno(big_ok(buf, BIG_SIZE - 10, got)));
    r = SetFilePointer(h, 0, NULL, FILE_END);
    line("FILE_END 0: %lu", r);
    r = SetFilePointer(h, 1000, NULL, FILE_END);
    got = 7;
    ReadFile(h, buf, 16, &got, NULL);
    line("FILE_END +1000: %lu, read there got %lu", r, got);

    arm();
    r = SetFilePointer(h, -1, NULL, FILE_BEGIN);
    e = leif(r == (DWORD)-1);
    line("FILE_BEGIN -1: 0x%08lX err=%s, position kept %lu", r, e, position(h));
    arm();
    r = SetFilePointer(h, -200000, NULL, FILE_CURRENT);
    e = leif(r == (DWORD)-1);
    line("FILE_CURRENT -200000: 0x%08lX err=%s, position kept %lu", r, e, position(h));

    hi = 0;
    arm();
    r = SetFilePointer(h, 5, &hi, FILE_BEGIN);
    line("with a high dword of 0: %lu high %ld err=%s", r, hi, leif(r == (DWORD)-1));
    hi = 1;
    arm();
    r = SetFilePointer(h, 0, &hi, FILE_BEGIN);
    line("to 4 GiB (high dword 1): 0x%08lX high %ld err=%s", r, hi, leif(r == (DWORD)-1));
    hi = 0;
    r = SetFilePointer(h, 0, &hi, FILE_CURRENT);
    line("read back: 0x%08lX high %ld", r, hi);
    hi = -1;
    r = SetFilePointer(h, -5, &hi, FILE_END);
    line("FILE_END -5 as a 64-bit distance: %lu high %ld", r, hi);

    arm();
    r = SetFilePointer(h, 0, NULL, 5);
    line("bad move method: 0x%08lX err=%s", r, leif(r == (DWORD)-1));
    CloseHandle(h);
    arm();
    r = SetFilePointer(h, 0, NULL, FILE_BEGIN);
    line("closed handle: 0x%08lX err=%s", r, leif(r == (DWORD)-1));
}

/* --- meta ---------------------------------------------------------- */

static void attrs(const char *rel)
{
    const WCHAR *wpath = widen(at(rel));
    const char *p1;
    DWORD a;

    arm();
    a = GetFileAttributesA(at(rel));
    line("GetFileAttributesA(%s): 0x%08lX err=%s", rel, a, leif(a == INVALID_FILE_ATTRIBUTES));
    arm();
    a = GetFileAttributesW(wpath);
    p1 = leif(a == INVALID_FILE_ATTRIBUTES);
    line("GetFileAttributesW(%s): 0x%08lX err=%s", rel, a, p1);
}

static void sec_meta(void)
{
    HANDLE h;
    DWORD lo, hi, spc, bps, freec, totalc, serial, maxlen, fsflags;
    BY_HANDLE_FILE_INFORMATION info;
    WIN32_FILE_ATTRIBUTE_DATA ad;
    FILETIME ct, at_, wt;
    char root[4];
    char fsname[32];
    WCHAR wroot[4];
    WCHAR wfsname[32];
    const char *rootp;
    const WCHAR *wrootp;
    const char *p1;
    BOOL r;

    h = open_read("DATA\\BIG.BIN");
    hi = 7;
    lo = GetFileSize(h, &hi);
    line("GetFileSize(BIG.BIN): %lu high %lu", lo, hi);
    line("GetFileType(file): %lu", GetFileType(h));
    arm();
    r = GetFileInformationByHandle(h, &info);
    line("GetFileInformationByHandle: ret=%d attributes 0x%lX size %lu high %lu links %lu err=%s", r,
         info.dwFileAttributes, info.nFileSizeLow, info.nFileSizeHigh, info.nNumberOfLinks, leif(r == 0));
    r = GetFileTime(h, &ct, &at_, &wt);
    line("GetFileTime: ret=%d write time set %s", r, yesno(wt.dwLowDateTime != 0 || wt.dwHighDateTime != 0));
    CloseHandle(h);
    h = open_read("DATA\\EMPTY.DAT");
    line("GetFileSize(EMPTY.DAT): %lu", GetFileSize(h, NULL));
    CloseHandle(h);
    h = open_read_w(L"DATA\\BIG.BIN");
    hi = 7;
    lo = GetFileSize(h, &hi);
    line("GetFileSize(BIG.BIN) (W): %lu high %lu", lo, hi);
    CloseHandle(h);
    arm();
    lo = GetFileSize((HANDLE)0x1234, NULL);
    line("GetFileSize(bogus): 0x%08lX err=%s", lo, leif(lo == INVALID_FILE_SIZE));

    attrs("DATA\\SMALL.TXT");
    attrs("DATA\\RDONLY.TXT");
    attrs("DATA\\HIDDEN.TXT");
    attrs("DATA");
    attrs("DATA\\SUB\\DEEP");
    attrs("DATA\\Long File Name.txt");
    attrs("DATA\\NOSUCH.TXT");
    attrs("NODIR\\NOSUCH.TXT");

    arm();
    r = GetFileAttributesExA(at("DATA\\SMALL.TXT"), GetFileExInfoStandard, &ad);
    line("GetFileAttributesExA(SMALL.TXT): ret=%d attributes 0x%lX size %lu err=%s", r,
         ad.dwFileAttributes, ad.nFileSizeLow, leif(r == 0));
    memset(&ad, 0, sizeof ad);
    arm();
    r = GetFileAttributesExW(wat(L"DATA\\SMALL.TXT"), GetFileExInfoStandard, &ad);
    p1 = leif(r == 0);
    line("GetFileAttributesExW(SMALL.TXT): ret=%d attributes 0x%lX size %lu err=%s", r,
         ad.dwFileAttributes, ad.nFileSizeLow, p1);

    rootp = NULL;
    wrootp = NULL;
    if (base[0] != 0 && base[1] == ':') {
        root[0] = base[0];
        root[1] = ':';
        root[2] = '\\';
        root[3] = 0;
        rootp = root;
        wroot[0] = wbase[0];
        wroot[1] = L':';
        wroot[2] = L'\\';
        wroot[3] = 0;
        wrootp = wroot;
    }
    line("image directory has a drive letter: %s", yesno(rootp != NULL));
    line("GetDriveTypeA(its root): %u", GetDriveTypeA(rootp));
    line("GetDriveTypeW(its root): %u", GetDriveTypeW(wrootp));
    arm();
    r = GetDiskFreeSpaceA(rootp, &spc, &bps, &freec, &totalc);
    line("GetDiskFreeSpaceA: ret=%d bytes per sector %lu err=%s", r, bps, leif(r == 0));
    bps = 0;
    arm();
    r = GetDiskFreeSpaceW(wrootp, &spc, &bps, &freec, &totalc);
    p1 = leif(r == 0);
    line("GetDiskFreeSpaceW: ret=%d bytes per sector %lu err=%s", r, bps, p1);
    arm();
    r = GetVolumeInformationA(rootp, NULL, 0, &serial, &maxlen, &fsflags, fsname, sizeof fsname);
    line("GetVolumeInformationA: ret=%d max component %lu file system [%s] err=%s", r, maxlen, r ? fsname : "", leif(r == 0));
    maxlen = 0;
    arm();
    r = GetVolumeInformationW(wrootp, NULL, 0, &serial, &maxlen, &fsflags, wfsname,
                              sizeof wfsname / sizeof wfsname[0]);
    p1 = leif(r == 0);
    line("GetVolumeInformationW: ret=%d max component %lu file system [%s] err=%s", r, maxlen, r ? ws(wfsname) : "",
         p1);
}

/* --- find ---------------------------------------------------------- */

typedef struct {
    char name[MAX_PATH];
    char alt[14];
    WCHAR wname[MAX_PATH];
    WCHAR walt[14];
    DWORD attrs;
    DWORD size;
} entry_t;

static entry_t entries[64];

static int cmp_entry(const void *a, const void *b)
{
    return _stricmp(((const entry_t *)a)->name, ((const entry_t *)b)->name);
}

static int cmp_entry_w(const void *a, const void *b)
{
    return _wcsicmp(((const entry_t *)a)->wname, ((const entry_t *)b)->wname);
}

static void listing(int wide, const char *pattern)
{
    const char *tag = wide ? " (W)" : "";
    const WCHAR *wpattern = wide ? widen(at(pattern)) : NULL;
    WIN32_FIND_DATAA fd;
    WIN32_FIND_DATAW wfd;
    HANDLE f;
    const char *p1;
    int n = 0;
    int i;
    BOOL r;

    arm();
    f = wide ? FindFirstFileW(wpattern, &wfd) : FindFirstFileA(at(pattern), &fd);
    p1 = leif(f == INVALID_HANDLE_VALUE);
    if (f == INVALID_HANDLE_VALUE) {
        line("find %s%s: INVALID_HANDLE_VALUE err=%s", pattern, tag, p1);
        return;
    }
    do {
        if (n < 64) {
            if (wide) {
                wcscpy(entries[n].wname, wfd.cFileName);
                wcscpy(entries[n].walt, wfd.cAlternateFileName);
                entries[n].attrs = wfd.dwFileAttributes;
                entries[n].size = wfd.nFileSizeLow;
            } else {
                strcpy(entries[n].name, fd.cFileName);
                strcpy(entries[n].alt, fd.cAlternateFileName);
                entries[n].attrs = fd.dwFileAttributes;
                entries[n].size = fd.nFileSizeLow;
            }
            n++;
        }
        arm();
        r = wide ? FindNextFileW(f, &wfd) : FindNextFileA(f, &fd);
    } while (r);
    line("find %s%s: %d entries, ended with err=%s", pattern, tag, n, leif(r == 0));
    qsort(entries, n, sizeof entries[0], wide ? cmp_entry_w : cmp_entry);
    for (i = 0; i < n; i++) {
        line("  [%s] short [%s] attributes 0x%lX size %lu", wide ? ws(entries[i].wname) : entries[i].name,
             wide ? ws(entries[i].walt) : entries[i].alt, entries[i].attrs,
             (entries[i].attrs & FILE_ATTRIBUTE_DIRECTORY) ? 0 : entries[i].size);
    }
    arm();
    r = FindClose(f);
    line("  FindClose%s: ret=%d err=%s", tag, r, leif(r == 0));
}

/* The listings, through the A calls or (wide) their W twins. */
static void listings(int wide)
{
    listing(wide, "DATA\\*");
    listing(wide, "DATA\\*.*");
    listing(wide, "DATA\\*.TXT");
    listing(wide, "DATA\\S*");
    listing(wide, "DATA\\?????.TXT");
    listing(wide, "DATA\\Long*");
    listing(wide, "DATA\\SUB\\*");
    listing(wide, "DATA");
    listing(wide, "DATA\\*.XYZ");
    listing(wide, "NODIR\\*");
}

static void sec_find(void)
{
    listings(0);
    listings(1);
}

/* --- handles ------------------------------------------------------- */

static void sec_handles(void)
{
    HANDLE hs[64];
    HANDLE a, b, d;
    const char *p1;
    BYTE c;
    DWORD got;
    BOOL r;
    int i, opened;

    opened = 0;
    for (i = 0; i < 64; i++) {
        hs[i] = open_read("DATA\\SMALL.TXT");
        opened += hs[i] != INVALID_HANDLE_VALUE;
    }
    line("64 handles to one file: opened %d", opened);
    for (i = 0; i < 64; i++) {
        if (hs[i] != INVALID_HANDLE_VALUE) {
            CloseHandle(hs[i]);
        }
    }
    opened = 0;
    for (i = 0; i < 64; i++) {
        hs[i] = open_read_w(L"DATA\\SMALL.TXT");
        opened += hs[i] != INVALID_HANDLE_VALUE;
    }
    line("64 handles to one file (W): opened %d", opened);
    for (i = 0; i < 64; i++) {
        if (hs[i] != INVALID_HANDLE_VALUE) {
            CloseHandle(hs[i]);
        }
    }

    a = open_read("DATA\\BIG.BIN");
    b = open_read("DATA\\BIG.BIN");
    ReadFile(a, &c, 1, &got, NULL);
    ReadFile(a, &c, 1, &got, NULL);
    ReadFile(b, &c, 1, &got, NULL);
    line("two opens keep independent positions: %lu and %lu", position(a), position(b));
    DuplicateHandle(GetCurrentProcess(), a, GetCurrentProcess(), &d, 0, FALSE, DUPLICATE_SAME_ACCESS);
    ReadFile(d, &c, 1, &got, NULL);
    line("a duplicated handle shares its position: original now at %lu, byte %s", position(a),
         yesno(c == big_byte(2)));
    CloseHandle(d);
    CloseHandle(b);
    CloseHandle(a);

    a = CreateFileA(at("DATA\\SMALL.TXT"), GENERIC_READ, 0, NULL, OPEN_EXISTING, 0, NULL);
    arm();
    b = CreateFileA(at("DATA\\SMALL.TXT"), GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, 0, NULL);
    line("second open of a file opened without sharing: %s err=%s",
         b == INVALID_HANDLE_VALUE ? "INVALID_HANDLE_VALUE" : "opened", leif(b == INVALID_HANDLE_VALUE));
    if (b != INVALID_HANDLE_VALUE) {
        CloseHandle(b);
    }
    arm();
    b = CreateFileW(wat(L"DATA\\SMALL.TXT"), GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, 0, NULL);
    p1 = leif(b == INVALID_HANDLE_VALUE);
    line("second open of a file opened without sharing (W): %s err=%s",
         b == INVALID_HANDLE_VALUE ? "INVALID_HANDLE_VALUE" : "opened", p1);
    if (b != INVALID_HANDLE_VALUE) {
        CloseHandle(b);
    }
    CloseHandle(a);
    a = open_read("DATA\\SMALL.TXT");
    arm();
    b = CreateFileA(at("DATA\\SMALL.TXT"), GENERIC_READ, 0, NULL, OPEN_EXISTING, 0, NULL);
    line("exclusive open of a file already open: %s err=%s",
         b == INVALID_HANDLE_VALUE ? "INVALID_HANDLE_VALUE" : "opened", leif(b == INVALID_HANDLE_VALUE));
    if (b != INVALID_HANDLE_VALUE) {
        CloseHandle(b);
    }
    arm();
    b = CreateFileW(wat(L"DATA\\SMALL.TXT"), GENERIC_READ, 0, NULL, OPEN_EXISTING, 0, NULL);
    p1 = leif(b == INVALID_HANDLE_VALUE);
    line("exclusive open of a file already open (W): %s err=%s",
         b == INVALID_HANDLE_VALUE ? "INVALID_HANDLE_VALUE" : "opened", p1);
    if (b != INVALID_HANDLE_VALUE) {
        CloseHandle(b);
    }
    arm();
    r = CloseHandle(a);
    line("close: ret=%d err=%s", r, leif(r == 0));
    arm();
    r = CloseHandle(a);
    line("close again: ret=%d err=%s", r, leif(r == 0));
    arm();
    r = ReadFile(a, &c, 1, &got, NULL);
    line("read from the closed handle: ret=%d err=%s", r, leif(r == 0));
}

/* --- crt ----------------------------------------------------------- */

static void sec_crt(void)
{
    FILE *f;
    BYTE buf[1000];
    char text[64];
    char full[MAX_PATH];
    struct _stat st;
    struct _finddata_t fd;
    long fh;
    int fdn, count, r;
    size_t n;
    long pos;

    f = fopen(at("DATA\\BIG.BIN"), "rb");
    n = f != NULL ? fread(buf, 1, sizeof buf, f) : 0;
    line("fopen rb + fread: %u bytes %s", n, yesno(big_ok(buf, 0, n)));
    if (f != NULL) {
        fseek(f, 0, SEEK_END);
        pos = ftell(f);
        fseek(f, -1, SEEK_END);
        r = fgetc(f);
        line("fseek/ftell: size %ld, last byte %s, then EOF %s", pos, yesno(r == big_byte(BIG_SIZE - 1)),
             yesno(fgetc(f) == EOF && feof(f)));
        line("fclose: %d", fclose(f));
    }

    f = fopen(at("DATA\\SMALL.TXT"), "r");
    text[0] = 0;
    if (f != NULL) {
        fgets(text, sizeof text, f);
        fclose(f);
    }
    line("text mode fgets: length %u, ends with a bare newline %s", strlen(text),
         yesno(strlen(text) > 0 && text[strlen(text) - 1] == '\n' && (strlen(text) < 2 || text[strlen(text) - 2] != '\r')));
    f = fopen(at("DATA\\SMALL.TXT"), "rb");
    text[0] = 0;
    if (f != NULL) {
        fgets(text, sizeof text, f);
        fclose(f);
    }
    line("binary mode fgets: length %u", strlen(text));
    errno = 0;
    f = fopen(at("DATA\\NOSUCH.TXT"), "rb");
    line("fopen(missing): null %s errno %d", yesno(f == NULL), errno);

    fdn = _open(at("DATA\\BIG.BIN"), _O_RDONLY | _O_BINARY);
    line("_open: a descriptor above the standard three %s", yesno(fdn > 2));
    if (fdn >= 0) {
        r = _read(fdn, buf, 1000);
        pos = _lseek(fdn, 0, SEEK_END);
        line("_read 1000: %d, _lseek to the end: %ld, _eof %d", r, pos, _eof(fdn));
        line("_close: %d", _close(fdn));
    }

    r = _stat(at("DATA\\SMALL.TXT"), &st);
    line("_stat(SMALL.TXT): %d size %ld regular %s", r, st.st_size, yesno((st.st_mode & _S_IFREG) != 0));
    r = _stat(at("DATA\\SUB"), &st);
    line("_stat(DATA\\SUB): %d directory %s", r, yesno((st.st_mode & _S_IFDIR) != 0));
    errno = 0;
    r = _stat(at("DATA\\NOSUCH.TXT"), &st);
    line("_stat(missing): %d errno %d", r, errno);

    count = 0;
    fh = _findfirst(at("DATA\\*.TXT"), &fd);
    if (fh != -1) {
        do {
            count++;
        } while (_findnext(fh, &fd) == 0);
        _findclose(fh);
    }
    line("_findfirst/_findnext DATA\\*.TXT: %d", count);

    line("_access(SMALL.TXT, 0): %d", _access(at("DATA\\SMALL.TXT"), 0));
    errno = 0;
    r = _access(at("DATA\\RDONLY.TXT"), 2);
    line("_access(RDONLY.TXT, write): %d errno %d", r, errno);
    line("_fullpath folds .. like GetFullPathNameA: %s",
         yesno(_fullpath(full, at("DATA\\SUB\\..\\SMALL.TXT"), sizeof full) != NULL &&
               _stricmp(full, at("DATA\\SMALL.TXT")) == 0));
}

/* --- mapping ------------------------------------------------------- */

/* The read-only mappings, over files opened and mapped through the A calls or (wide) their W twins. */
static void mappings(int wide)
{
    const char *aw = wide ? "W" : "A";
    const char *tag = wide ? " (W)" : "";
    HANDLE f, m, e;
    BYTE *v, *v2;
    int faulted;

    f = wide ? open_read_w(L"DATA\\BIG.BIN") : open_read("DATA\\BIG.BIN");
    arm();
    m = wide ? CreateFileMappingW(f, NULL, PAGE_READONLY, 0, 0, NULL)
             : CreateFileMappingA(f, NULL, PAGE_READONLY, 0, 0, NULL);
    line("CreateFileMapping%s(BIG.BIN, read-only, whole file): created %s err=%s", aw, yesno(m != NULL), leif(m == NULL));
    if (m == NULL) {
        CloseHandle(f);
        return;
    }
    v = (BYTE *)MapViewOfFile(m, FILE_MAP_READ, 0, 0, 0);
    line("whole-file view%s: mapped %s, contents %s", tag, yesno(v != NULL),
         yesno(v != NULL && big_ok(v, 0, BIG_SIZE)));
    v2 = (BYTE *)MapViewOfFile(m, FILE_MAP_READ, 0, 0x10000, 1000);
    line("view at offset 64 KiB%s: contents %s", tag, yesno(v2 != NULL && big_ok(v2, 0x10000, 1000)));
    if (v2 != NULL) {
        UnmapViewOfFile(v2);
    }
    arm();
    v2 = (BYTE *)MapViewOfFile(m, FILE_MAP_READ, 0, 0x1000, 1000);
    line("view at offset 4 KiB%s: null %s err=%s", tag, yesno(v2 == NULL), leif(v2 == NULL));
    arm();
    v2 = (BYTE *)MapViewOfFile(m, FILE_MAP_WRITE, 0, 0, 0);
    line("a writable view of a read-only mapping%s: null %s err=%s", tag, yesno(v2 == NULL), leif(v2 == NULL));

    faulted = 0;
    if (v != NULL) {
        __try {
            v[0] = 1;
        } __except (EXCEPTION_EXECUTE_HANDLER) {
            faulted = (int)GetExceptionCode();
        }
    }
    line("a write through the read-only view%s: faulted with 0x%08X", tag, faulted);
    if (v != NULL) {
        UnmapViewOfFile(v);
    }
    CloseHandle(m);

    arm();
    m = wide ? CreateFileMappingW(f, NULL, PAGE_READONLY, 0, BIG_SIZE + 100000, NULL)
             : CreateFileMappingA(f, NULL, PAGE_READONLY, 0, BIG_SIZE + 100000, NULL);
    line("read-only mapping larger than the file%s: created %s err=%s", tag, yesno(m != NULL), leif(m == NULL));
    if (m != NULL) {
        CloseHandle(m);
    }
    CloseHandle(f);

    e = wide ? open_read_w(L"DATA\\EMPTY.DAT") : open_read("DATA\\EMPTY.DAT");
    arm();
    m = wide ? CreateFileMappingW(e, NULL, PAGE_READONLY, 0, 0, NULL)
             : CreateFileMappingA(e, NULL, PAGE_READONLY, 0, 0, NULL);
    line("mapping an empty file%s: created %s err=%s", tag, yesno(m != NULL), leif(m == NULL));
    if (m != NULL) {
        CloseHandle(m);
    }
    CloseHandle(e);
}

static void sec_mapping(void)
{
    mappings(0);
    mappings(1);
}

/* --- concurrent ---------------------------------------------------- */

typedef struct {
    DWORD chunk;
    DWORD rounds;
    int slot;
    int ok;
} reader_t;

static DWORD WINAPI reader(LPVOID param)
{
    reader_t *r = (reader_t *)param;
    static BYTE bufs[3][8192];
    BYTE *buf = bufs[r->slot];
    DWORD round, total, got;
    HANDLE h;

    r->ok = 1;
    for (round = 0; round < r->rounds; round++) {
        h = open_read("DATA\\BIG.BIN");
        if (h == INVALID_HANDLE_VALUE) {
            r->ok = 0;
            return 0;
        }
        total = 0;
        while (ReadFile(h, buf, r->chunk, &got, NULL) && got != 0) {
            r->ok &= big_ok(buf, total, got);
            total += got;
        }
        r->ok &= total == BIG_SIZE;
        CloseHandle(h);
    }
    return 0;
}

static void sec_concurrent(void)
{
    reader_t rs[3];
    HANDLE hs[3];
    int i;

    rs[0].chunk = 512;
    rs[0].rounds = 1;
    rs[1].chunk = 4093;
    rs[1].rounds = 2;
    rs[2].chunk = 8192;
    rs[2].rounds = 3;
    for (i = 0; i < 3; i++) {
        rs[i].slot = i;
        hs[i] = CreateThread(NULL, 0, reader, &rs[i], 0, NULL);
    }
    for (i = 0; i < 3; i++) {
        if (hs[i] != NULL) {
            WaitForSingleObject(hs[i], 60000);
            CloseHandle(hs[i]);
        }
    }
    line("three threads reading BIG.BIN at once (512 x1, 4093 x2, 8192 x3): %s %s %s",
         rs[0].ok ? "ok" : "failed", rs[1].ok ? "ok" : "failed", rs[2].ok ? "ok" : "failed");
}

/* --- search -------------------------------------------------------- */

static char sysdir[MAX_PATH];       /* GetSystemDirectoryA's answer */
static WCHAR wsysdir[MAX_PATH];     /* the same, through the ANSI code page */

/* Where a found path lies, as printed: below the image directory, relative
   to it; a relative path as returned; "elsewhere" for any other (an
   absolute path outside the image directory is machine-specific). */
static const char *placed(const char *full)
{
    static char bufs[2][2 * MAX_PATH + 40];
    static int next;
    char *b = bufs[next++ & 1];
    size_t n = strlen(base);

    if (_strnicmp(full, base, n) == 0) {
        sprintf(b, "[%s] under the image directory", full + n);
    } else if (full[0] != '\\' && full[0] != '/' && (full[0] == 0 || full[1] != ':')) {
        sprintf(b, "[%s] relative", full);
    } else {
        strcpy(b, "elsewhere");
    }
    return b;
}

/* The same, wide (it calls no API). */
static const char *placed_w(const WCHAR *full)
{
    static char bufs[2][2 * MAX_PATH + 40];
    static int next;
    char *b = bufs[next++ & 1];
    size_t n = wcslen(wbase);

    if (_wcsnicmp(full, wbase, n) == 0) {
        sprintf(b, "[%s] under the image directory", ws(full + n));
    } else if (full[0] != L'\\' && full[0] != L'/' && (full[0] == 0 || full[1] != L':')) {
        sprintf(b, "[%s] relative", ws(full));
    } else {
        strcpy(b, "elsewhere");
    }
    return b;
}

/* SearchPathA on one input, or (wide) SearchPathW on the same input
   through the ANSI code page: the return against the result's length,
   where the result lies, and what lpFilePart points at. */
static void search_one(int wide, const char *label, const char *path, const char *name, const char *ext)
{
    const char *aw = wide ? "W" : "A";
    char buf[MAX_PATH];
    WCHAR wbuf[MAX_PATH];
    char *part = NULL;
    WCHAR *wpart = NULL;
    const WCHAR *wpath = NULL;
    const WCHAR *wname = NULL;
    const WCHAR *wext = NULL;
    const char *p1;
    DWORD n;

    if (wide) {
        wpath = path != NULL ? widen(path) : NULL;
        wname = widen(name);
        wext = ext != NULL ? widen(ext) : NULL;
    }
    arm();
    n = wide ? SearchPathW(wpath, wname, wext, MAX_PATH, wbuf, &wpart)
             : SearchPathA(path, name, ext, MAX_PATH, buf, &part);
    p1 = leif(n == 0);
    if (n == 0 || n >= MAX_PATH) {
        line("SearchPath%s(%s): ret=%s err=%s", aw, label, n == 0 ? "0" : "MAX_PATH or more", p1);
        return;
    }
    if (wide) {
        line("SearchPath%s(%s): length matches %s, %s, file part [%s] err=%s", aw, label,
             yesno(n == wcslen(wbuf)), placed_w(wbuf),
             wpart >= wbuf && wpart <= wbuf + n ? ws(wpart) : "(outside the buffer)", p1);
    } else {
        line("SearchPath%s(%s): length matches %s, %s, file part [%s] err=%s", aw, label,
             yesno(n == strlen(buf)), placed(buf),
             part >= buf && part <= buf + n ? part : "(outside the buffer)", p1);
    }
}

/* The A observation, then its W twin. */
static void search(const char *label, const char *path, const char *name, const char *ext)
{
    search_one(0, label, path, name, ext);
    search_one(1, label, path, name, ext);
}

/* kernel32.dll through the default search (lpPath NULL), A then W: it lies
   in the system directory, above the image directory, so only relations
   print: the name it ends with, the directory it lies in, the file part. */
static void search_system(const char *label, const char *name, const char *ext)
{
    char buf[MAX_PATH];
    WCHAR wbuf[MAX_PATH];
    char *part = NULL;
    WCHAR *wpart = NULL;
    const WCHAR *wname = widen(name);
    const WCHAR *wext = ext != NULL ? widen(ext) : NULL;
    const char *p1;
    DWORD n;
    size_t sl = strlen(sysdir);
    size_t wsl = wcslen(wsysdir);

    arm();
    n = SearchPathA(NULL, name, ext, MAX_PATH, buf, &part);
    p1 = leif(n == 0);
    if (n == 0 || n >= MAX_PATH) {
        line("SearchPathA(NULL, %s): ret=%s err=%s", label, n == 0 ? "0" : "MAX_PATH or more", p1);
    } else {
        line("SearchPathA(NULL, %s): length matches %s, ends with \\KERNEL32.DLL %s, directly in the system"
             " directory %s, file part at the name %s err=%s", label, yesno(n == strlen(buf)),
             yesno(n >= 13 && _stricmp(buf + n - 13, "\\KERNEL32.DLL") == 0),
             yesno(sl > 0 && _strnicmp(buf, sysdir, sl) == 0 && buf[sl] == '\\' && strchr(buf + sl + 1, '\\') == NULL),
             yesno(n >= 12 && part == buf + n - 12), p1);
    }
    arm();
    n = SearchPathW(NULL, wname, wext, MAX_PATH, wbuf, &wpart);
    p1 = leif(n == 0);
    if (n == 0 || n >= MAX_PATH) {
        line("SearchPathW(NULL, %s): ret=%s err=%s", label, n == 0 ? "0" : "MAX_PATH or more", p1);
    } else {
        line("SearchPathW(NULL, %s): length matches %s, ends with \\KERNEL32.DLL %s, directly in the system"
             " directory %s, file part at the name %s err=%s", label, yesno(n == wcslen(wbuf)),
             yesno(n >= 13 && _wcsicmp(wbuf + n - 13, L"\\KERNEL32.DLL") == 0),
             yesno(wsl > 0 && _wcsnicmp(wbuf, wsysdir, wsl) == 0 && wbuf[wsl] == L'\\'
                   && wcschr(wbuf + wsl + 1, L'\\') == NULL),
             yesno(n >= 12 && wpart == wbuf + n - 12), p1);
    }
}

/* A return against `length` (the found path's, in characters, its
   terminator excluded), as printed: "0", "length", "length+1"... */
static const char *versus(DWORD n, DWORD length)
{
    static char bufs[4][24];
    static int next;
    char *b = bufs[next++ & 3];

    if (n == 0) {
        return "0";
    }
    if (n == length) {
        return "length";
    }
    sprintf(b, "length%+ld", (long)n - (long)length);
    return b;
}

/* The buffer sizes, through SearchPathA or (wide) SearchPathW: the found
   path's length first, then the return into exactly that many characters
   (no room for the terminator), one more, one, and zero with no buffer,
   and the return with no lpFilePart. */
static void search_sizes(int wide)
{
    const char *aw = wide ? "W" : "A";
    static const DWORD offsets[] = { 0, 1 };
    char buf[MAX_PATH];
    WCHAR wbuf[MAX_PATH];
    char *part;
    WCHAR *wpart;
    const char *path = at("DATA");
    const WCHAR *wpath = widen(path);
    DWORD length, n;
    int i;

    length = wide ? SearchPathW(wpath, L"SMALL.TXT", NULL, MAX_PATH, wbuf, &wpart)
                  : SearchPathA(path, "SMALL.TXT", NULL, MAX_PATH, buf, &part);
    line("SearchPath%s(DATA, SMALL.TXT) found: %s", aw, yesno(length != 0 && length < MAX_PATH));
    if (length == 0 || length >= MAX_PATH) {
        return;
    }
    for (i = 0; i < 2; i++) {
        arm();
        n = wide ? SearchPathW(wpath, L"SMALL.TXT", NULL, length + offsets[i], wbuf, &wpart)
                 : SearchPathA(path, "SMALL.TXT", NULL, length + offsets[i], buf, &part);
        line("SearchPath%s into length%s characters: ret=%s err=%s", aw, offsets[i] ? "+1" : "",
             versus(n, length), leif(n == 0));
    }
    arm();
    n = wide ? SearchPathW(wpath, L"SMALL.TXT", NULL, 1, wbuf, &wpart)
             : SearchPathA(path, "SMALL.TXT", NULL, 1, buf, &part);
    line("SearchPath%s into 1 character: ret=%s err=%s", aw, versus(n, length), leif(n == 0));
    arm();
    n = wide ? SearchPathW(wpath, L"SMALL.TXT", NULL, 0, NULL, NULL)
             : SearchPathA(path, "SMALL.TXT", NULL, 0, NULL, NULL);
    line("SearchPath%s into 0, no buffer: ret=%s err=%s", aw, versus(n, length), leif(n == 0));
    arm();
    n = wide ? SearchPathW(wpath, L"SMALL.TXT", NULL, MAX_PATH, wbuf, NULL)
             : SearchPathA(path, "SMALL.TXT", NULL, MAX_PATH, buf, NULL);
    line("SearchPath%s with no lpFilePart: ret=%s err=%s", aw, versus(n, length), leif(n == 0));
}

static void sec_search(void)
{
    char list[3 * MAX_PATH];

    GetSystemDirectoryA(sysdir, sizeof sysdir);
    MultiByteToWideChar(CP_ACP, 0, sysdir, -1, wsysdir, MAX_PATH);
    SetCurrentDirectoryA(base);

    /* An explicit path: one directory, a list, the extension. */
    search("DATA, SMALL.TXT", at("DATA"), "SMALL.TXT", NULL);
    search("DATA with a trailing backslash, SMALL.TXT", at("DATA\\"), "SMALL.TXT", NULL);
    search("DATA, small.txt", at("DATA"), "small.txt", NULL);
    search("DATA, Long File Name.txt", at("DATA"), "Long File Name.txt", NULL);
    sprintf(list, "%sDATA\\SUB\\DEEP;%sDATA", base, base);
    search("DATA\\SUB\\DEEP;DATA, SMALL.TXT (the second has it)", list, "SMALL.TXT", NULL);
    search("DATA\\SUB\\DEEP;DATA, LEAF.TXT (the first has it)", list, "LEAF.TXT", NULL);
    sprintf(list, "%sNODIR;%sDATA", base, base);
    search("NODIR;DATA, SMALL.TXT (a missing directory first)", list, "SMALL.TXT", NULL);
    search("NODIR, SMALL.TXT (a missing directory)", at("NODIR"), "SMALL.TXT", NULL);
    search("DATA relative to the current directory, SMALL.TXT", "DATA", "SMALL.TXT", NULL);
    search("DATA, SMALL + .TXT", at("DATA"), "SMALL", ".TXT");
    search("DATA, SMALL.TXT + .BIN", at("DATA"), "SMALL.TXT", ".BIN");
    search("DATA, BIG.BIN + .TXT", at("DATA"), "BIG.BIN", ".TXT");
    search("DATA, BIG + .TXT", at("DATA"), "BIG", ".TXT");
    search("DATA, SUB\\DEEP\\LEAF.TXT", at("DATA"), "SUB\\DEEP\\LEAF.TXT", NULL);
    search("DATA\\SUB, an absolute name", at("DATA\\SUB"), at("DATA\\SMALL.TXT"), NULL);
    search("DATA, SUB (a directory)", at("DATA"), "SUB", NULL);
    search("DATA, NOSUCH.TXT", at("DATA"), "NOSUCH.TXT", NULL);
    search("DATA, an empty name", at("DATA"), "", NULL);
    search("an empty path, SMALL.TXT", "", "SMALL.TXT", NULL);

    /* The default search (lpPath NULL), from DATA\SUB\DEEP: the current
       directory, the image's directory, the system directory, then none. */
    SetCurrentDirectoryA(at("DATA\\SUB\\DEEP"));
    search("NULL, LEAF.TXT (in the current directory)", NULL, "LEAF.TXT", NULL);
    search("NULL, files.exe (in the image directory)", NULL, "files.exe", NULL);
    search("NULL, files + .exe", NULL, "files", ".exe");
    search("NULL, an absolute name", NULL, at("DATA\\SMALL.TXT"), NULL);
    search_system("kernel32.dll", "kernel32.dll", NULL);
    search_system("kernel32 + .dll", "kernel32", ".dll");
    search("NULL, NOSUCH.F2K (nowhere)", NULL, "NOSUCH.F2K", NULL);
    SetCurrentDirectoryA(base);

    search_sizes(0);
    search_sizes(1);
}

/* --- diskfree ------------------------------------------------------ */

/* GetDiskFreeSpaceExA on one path, or (wide) GetDiskFreeSpaceExW on the
   same path through the ANSI code page: the return, the error, and how
   the sizes relate, never the sizes. With no `total_free`, the third
   pointer is NULL (documented as optional). */
static void free_space(int wide, const char *label, const char *path, int total_free)
{
    const char *aw = wide ? "W" : "A";
    const WCHAR *wpath = wide && path != NULL ? widen(path) : NULL;
    ULARGE_INTEGER caller, total, avail;
    PULARGE_INTEGER availp = total_free ? &avail : NULL;
    const char *p1;
    BOOL r;

    caller.QuadPart = 0;
    total.QuadPart = 0;
    avail.QuadPart = 0;
    arm();
    r = wide ? GetDiskFreeSpaceExW(wpath, &caller, &total, availp)
             : GetDiskFreeSpaceExA(path, &caller, &total, availp);
    p1 = leif(r == 0);
    if (!r) {
        line("GetDiskFreeSpaceEx%s(%s): ret=%d err=%s", aw, label, r, p1);
    } else if (!total_free) {
        line("GetDiskFreeSpaceEx%s(%s): ret=%d err=%s, total nonzero %s, free to caller <= total %s", aw, label,
             r, p1, yesno(total.QuadPart != 0), yesno(caller.QuadPart <= total.QuadPart));
    } else {
        line("GetDiskFreeSpaceEx%s(%s): ret=%d err=%s, total nonzero %s, free to caller <= total %s,"
             " total free <= total %s, free to caller <= total free %s", aw, label, r, p1,
             yesno(total.QuadPart != 0), yesno(caller.QuadPart <= total.QuadPart),
             yesno(avail.QuadPart <= total.QuadPart), yesno(caller.QuadPart <= avail.QuadPart));
    }
}

/* The A observation, then its W twin. */
static void free_spaces(const char *label, const char *path, int total_free)
{
    free_space(0, label, path, total_free);
    free_space(1, label, path, total_free);
}

static void sec_diskfree(void)
{
    char cwd[MAX_PATH];
    char root[4];
    char missing[4];
    DWORD n;
    int c;

    SetCurrentDirectoryA(base);
    n = GetCurrentDirectoryA(sizeof cwd, cwd);
    root[0] = 0;
    if (n >= 3 && n < sizeof cwd && cwd[1] == ':' && cwd[2] == '\\') {
        root[0] = cwd[0];
        root[1] = ':';
        root[2] = '\\';
        root[3] = 0;
    }
    line("the current directory has a drive letter: %s", yesno(root[0] != 0));
    /* A drive letter no volume uses on this machine, from Z down. */
    missing[0] = 0;
    for (c = 'Z'; c >= 'D' && missing[0] == 0; c--) {
        missing[0] = (char)c;
        missing[1] = ':';
        missing[2] = '\\';
        missing[3] = 0;
        if (GetDriveTypeA(missing) != DRIVE_NO_ROOT_DIR) {
            missing[0] = 0;
        }
    }
    line("a drive letter with no volume: found %s", yesno(missing[0] != 0));

    free_spaces("the current directory's root", root, 1);
    free_spaces("NULL", NULL, 1);
    free_spaces("the image directory, its trailing backslash", base, 1);
    free_spaces("DATA, no trailing backslash", at("DATA"), 1);
    free_spaces("DATA\\SUB\\", at("DATA\\SUB\\"), 1);
    free_spaces("DATA\\SUB\\ relative", "DATA\\SUB\\", 1);
    free_spaces("a file", at("DATA\\SMALL.TXT"), 1);
    free_spaces("a missing directory", at("NODIR\\"), 1);
    free_spaces("a drive with no volume", missing, 1);
    free_spaces("an empty string", "", 1);
    free_spaces("the root, no total-free pointer", root, 0);
}

/* --- slots --------------------------------------------------------- */

/* The current directory set by `spelling`, between a handle closed and
 * the next one opened: whether the open takes the slot just freed (the
 * call opened and closed nothing) or another (the call reopened the
 * directory's handle). Handle values never print, only their equality. */
static void same_directory(const char *label, const char *spelling)
{
    HANDLE a, b;
    BOOL r;

    a = open_read("DATA\\SMALL.TXT");
    CloseHandle(a);
    arm();
    r = SetCurrentDirectoryA(spelling);
    b = open_read("DATA\\SMALL.TXT");
    line("SetCurrentDirectoryA(%s): ret=%d err=%s, the next open takes the slot freed before it: %s", label,
         r, leif(r == 0), yesno(b == a));
    CloseHandle(b);
}

static void sec_slots(void)
{
    char current[MAX_PATH];
    char spelled[MAX_PATH];
    HANDLE a, b, c, d, e;
    char *p;

    /* The method first: a close then an open, nothing in between. */
    a = open_read("DATA\\SMALL.TXT");
    CloseHandle(a);
    b = open_read("DATA\\SMALL.TXT");
    line("a close, then an open: the open takes the slot just freed: %s", yesno(b == a));
    CloseHandle(b);

    GetCurrentDirectoryA(sizeof current, current);
    same_directory("the current directory, as GetCurrentDirectoryA spells it", current);
    strcpy(spelled, current);
    for (p = spelled; *p != 0; p++) {
        *p = (char)tolower((unsigned char)*p);
    }
    same_directory("the same, lower case", spelled);
    if (strlen(current) > 3) {
        sprintf(spelled, "%s\\", current);
        same_directory("the same, a trailing backslash", spelled);
    }
    same_directory("DATA, another directory", at("DATA"));
    same_directory("back to the first", current);

    /* Two slots freed: which one each of the next two opens takes. */
    a = open_read("DATA\\SMALL.TXT");
    b = open_read("DATA\\SMALL.TXT");
    c = open_read("DATA\\SMALL.TXT");
    CloseHandle(a);
    CloseHandle(b);
    d = open_read("DATA\\SMALL.TXT");
    e = open_read("DATA\\SMALL.TXT");
    line("three opens, the first closed, then the second, then two more opens:");
    line("  the first of them takes the second's slot %s, the first's %s", yesno(d == b), yesno(d == a));
    line("  the next takes the second's slot %s, the first's %s", yesno(e == b), yesno(e == a));
    CloseHandle(c);
    CloseHandle(d);
    CloseHandle(e);
}

/* --- flags --------------------------------------------------------- */

typedef LONG (WINAPI *object_info_fn)(HANDLE, ULONG, PVOID, ULONG, PULONG);

static const char *flags_text(HANDLE h)
{
    static char bufs[4][32];
    static int next;
    char *b = bufs[next++ & 3];
    DWORD flags = F2KT_UNTOUCHED;
    BOOL r;

    arm();
    r = GetHandleInformation(h, &flags);
    if (!r) {
        sprintf(b, "ret=0 err=%s", leif(r == 0));
    } else {
        sprintf(b, "flags 0x%lX", flags);
    }
    return b;
}

static HANDLE open_flagged(BOOL inheritable)
{
    SECURITY_ATTRIBUTES sa;

    sa.nLength = sizeof sa;
    sa.lpSecurityDescriptor = NULL;
    sa.bInheritHandle = inheritable;
    return CreateFileA(at("DATA\\SMALL.TXT"), GENERIC_READ, FILE_SHARE_READ, &sa, OPEN_EXISTING, 0, NULL);
}

static void sec_flags(void)
{
    object_info_fn query_object, set_object;
    HANDLE f, g, d;
    BYTE info[8];
    ULONG len;
    const char *e;
    LONG st;
    BOOL r;

    f = open_flagged(TRUE);
    g = open_flagged(FALSE);
    line("GetHandleInformation, a file opened inheritable: %s", flags_text(f));
    line("GetHandleInformation, a file opened not inheritable: %s", flags_text(g));
    line("GetHandleInformation, the current process's pseudo-handle: %s", flags_text(GetCurrentProcess()));
    line("GetHandleInformation, NULL: %s", flags_text(NULL));
    __try {
        arm();
        r = GetHandleInformation(f, NULL);
        line("GetHandleInformation, no flags pointer: ret=%d err=%s", r, leif(r == 0));
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        line("GetHandleInformation, no flags pointer: faulted 0x%08lX", GetExceptionCode());
    }

    arm();
    r = SetHandleInformation(g, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
    e = leif(r == 0);
    line("SetHandleInformation(INHERIT, INHERIT), the second: ret=%d err=%s, %s", r, e, flags_text(g));
    arm();
    r = SetHandleInformation(g, HANDLE_FLAG_INHERIT, 0);
    e = leif(r == 0);
    line("SetHandleInformation(INHERIT, 0): ret=%d err=%s, %s", r, e, flags_text(g));
    arm();
    r = SetHandleInformation(g, 0, HANDLE_FLAG_INHERIT);
    e = leif(r == 0);
    line("SetHandleInformation(0, INHERIT), the mask empty: ret=%d err=%s, %s", r, e, flags_text(g));
    arm();
    r = SetHandleInformation(g, 0x80, 0x80);
    e = leif(r == 0);
    line("SetHandleInformation(0x80, 0x80), a flag with no meaning: ret=%d err=%s, %s", r, e,
         flags_text(g));
    arm();
    r = SetHandleInformation(NULL, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
    line("SetHandleInformation, NULL: ret=%d err=%s", r, leif(r == 0));

    arm();
    r = SetHandleInformation(f, HANDLE_FLAG_PROTECT_FROM_CLOSE, HANDLE_FLAG_PROTECT_FROM_CLOSE);
    e = leif(r == 0);
    line("SetHandleInformation(PROTECT_FROM_CLOSE), the first: ret=%d err=%s, %s", r, e, flags_text(f));
    arm();
    r = CloseHandle(f);
    e = leif(r == 0);
    line("CloseHandle, the protected handle: ret=%d err=%s, still open: %s", r, e,
         yesno(GetFileType(f) == FILE_TYPE_DISK));
    d = NULL;
    arm();
    r = DuplicateHandle(GetCurrentProcess(), f, GetCurrentProcess(), &d, 0, TRUE, DUPLICATE_SAME_ACCESS);
    e = leif(r == 0);
    line("DuplicateHandle of it, inheritable: ret=%d err=%s, the duplicate's %s", r, e, flags_text(d));
    if (d != NULL) {
        CloseHandle(d);
    }
    d = NULL;
    arm();
    r = DuplicateHandle(GetCurrentProcess(), f, GetCurrentProcess(), &d, 0, FALSE,
                        DUPLICATE_SAME_ACCESS | DUPLICATE_CLOSE_SOURCE);
    e = leif(r == 0);
    line("DuplicateHandle of it, DUPLICATE_CLOSE_SOURCE: ret=%d err=%s, the source still open: %s", r, e,
         yesno(GetFileType(f) == FILE_TYPE_DISK));
    if (d != NULL) {
        CloseHandle(d);
    }
    arm();
    r = SetHandleInformation(f, HANDLE_FLAG_PROTECT_FROM_CLOSE, 0);
    line("SetHandleInformation(PROTECT_FROM_CLOSE, 0): ret=%d err=%s", r, leif(r == 0));
    arm();
    r = CloseHandle(f);
    line("CloseHandle then: ret=%d err=%s", r, leif(r == 0));
    CloseHandle(g);

    /* The service beneath, ObjectHandleFlagInformation (class 4): two
     * BOOLEANs, Inherit and ProtectFromClose. */
    query_object = (object_info_fn)GetProcAddress(GetModuleHandleA("ntdll.dll"), "NtQueryObject");
    set_object = (object_info_fn)GetProcAddress(GetModuleHandleA("ntdll.dll"), "NtSetInformationObject");
    if (query_object == NULL || set_object == NULL) {
        line("ntdll's NtQueryObject and NtSetInformationObject: not found");
        return;
    }
    f = open_flagged(TRUE);
    memset(info, 0xEE, sizeof info);
    len = F2KT_UNTOUCHED;
    st = query_object(f, 4, info, 2, &len);
    line("NtQueryObject(class 4, 2 bytes): 0x%08lX, inherit %u protect %u, length %lu", st, info[0], info[1],
         len);
    memset(info, 0xEE, sizeof info);
    len = F2KT_UNTOUCHED;
    st = query_object(f, 4, info, 8, &len);
    line("NtQueryObject(class 4, 8 bytes): 0x%08lX, the third byte untouched %s, length %lu", st,
         yesno(info[2] == 0xEE), len);
    len = F2KT_UNTOUCHED;
    st = query_object(f, 4, info, 1, &len);
    line("NtQueryObject(class 4, 1 byte): 0x%08lX, length %lu", st, len);
    st = query_object(f, 4, info, 2, NULL);
    line("NtQueryObject(class 4), no length pointer: 0x%08lX", st);
    info[0] = 0;
    info[1] = 1;
    st = set_object(f, 4, info, 2, NULL);
    line("NtSetInformationObject(class 4, not inherit, protect): 0x%08lX, %s", st, flags_text(f));
    info[1] = 0;
    st = set_object(f, 4, info, 1, NULL);
    line("NtSetInformationObject(class 4, 1 byte): 0x%08lX", st);
    st = set_object(f, 4, info, 8, NULL);
    line("NtSetInformationObject(class 4, 8 bytes): 0x%08lX, %s", st, flags_text(f));
    SetHandleInformation(f, HANDLE_FLAG_PROTECT_FROM_CLOSE, 0);
    CloseHandle(f);
}

/* --- dupshare ----------------------------------------------------- */

/* NtQueryInformationFile(FileHandle, IoStatusBlock, FileInformation, Length,
 * FileInformationClass). */
typedef LONG (WINAPI *query_file_fn)(HANDLE, PVOID, PVOID, ULONG, ULONG);
#define FILE_POSITION_INFORMATION_CLASS 14

static HANDLE dup_first, dup_second;
static DWORD dup_read_total;
static int dup_read_failed;

static DWORD WINAPI dup_reader(LPVOID parameter)
{
    DWORD n;

    (void)parameter;
    for (;;) {
        n = 0;
        if (!ReadFile(dup_first, chunk_buf, 30000, &n, NULL)) {
            dup_read_failed = 1;
            break;
        }
        if (n == 0) {
            break;
        }
        dup_read_total += n;
    }
    return 0;
}

static void sec_dupshare(void)
{
    BY_HANDLE_FILE_INFORMATION info;
    BYTE ten[10];
    HANDLE t;
    DWORD id, at_pos, size, n;
    DWORD io_status[2];
    LARGE_INTEGER position;
    query_file_fn query_file;
    int queries = 0, failures = 0, off_boundary = 0, wrong_size = 0;
    LONG st;
    BOOL r;

    /* The position is queried alone, never set: SetFilePointer(FILE_CURRENT)
     * reads it and then sets it, and a read that moved it in between would
     * be undone by the set. */
    query_file = (query_file_fn)GetProcAddress(GetModuleHandleA("ntdll.dll"), "NtQueryInformationFile");
    if (query_file == NULL) {
        line("ntdll's NtQueryInformationFile: not found");
        return;
    }
    dup_first = open_read("DATA\\BIG.BIN");
    DuplicateHandle(GetCurrentProcess(), dup_first, GetCurrentProcess(), &dup_second, 0, FALSE,
                    DUPLICATE_SAME_ACCESS);
    dup_read_total = 0;
    dup_read_failed = 0;
    t = CreateThread(NULL, 0, dup_reader, NULL, 0, &id);
    while (WaitForSingleObject(t, 0) == WAIT_TIMEOUT && queries < 100000) {
        queries++;
        st = query_file(dup_second, io_status, &position, sizeof position,
                        FILE_POSITION_INFORMATION_CLASS);
        size = GetFileSize(dup_second, NULL);
        if (st != 0 || position.HighPart != 0 || size == (DWORD)-1 ||
            !GetFileInformationByHandle(dup_second, &info)) {
            failures++;
            continue;
        }
        at_pos = position.LowPart;
        /* The reads move the shared position a whole read at a time. */
        if (at_pos % 30000 != 0 && at_pos != 150000) {
            off_boundary++;
        }
        if (size != 150000 || info.nFileSizeLow != 150000) {
            wrong_size++;
        }
    }
    WaitForSingleObject(t, WAIT_MS);
    CloseHandle(t);
    line("reads through the first handle: failed %s, %lu bytes in all", yesno(dup_read_failed),
         dup_read_total);
    line("queries through the duplicate: failures %d, positions between reads %d, wrong sizes %d",
         failures, off_boundary, wrong_size);
    line("the shared position after the reads: %lu",
         SetFilePointer(dup_second, 0, NULL, FILE_CURRENT));
    arm();
    at_pos = SetFilePointer(dup_second, 1000, NULL, FILE_BEGIN);
    line("SetFilePointer(duplicate, 1000) ret=%lu err=%s", at_pos, leif(at_pos == (DWORD)-1));
    n = 0;
    arm();
    r = ReadFile(dup_first, ten, sizeof ten, &n, NULL);
    line("ReadFile(first, 10) ret=%d n=%lu err=%s; bytes 1000..1009: %s", r, n, leif(r == 0),
         yesno(n == sizeof ten && big_ok(ten, 1000, n)));
    CloseHandle(dup_second);
    CloseHandle(dup_first);
}

/* --- imagesec ----------------------------------------------------- */

static HANDLE image_file;
static HANDLE image_go;

static DWORD WINAPI image_closer(LPVOID parameter)
{
    (void)parameter;
    WaitForSingleObject(image_go, WAIT_MS);
    CloseHandle(image_file);
    return 0;
}

static void sec_imagesec(void)
{
    char self[MAX_PATH];
    HANDLE section, t;
    BYTE *view;
    DWORD id, err;
    BOOL closed;
    int i, made = 0, refused = 0, other = 0;

    GetModuleFileNameA(NULL, self, sizeof self);
    image_file = CreateFileA(self, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, 0, NULL);
    arm();
    section = CreateFileMappingA(image_file, NULL, PAGE_READONLY | SEC_IMAGE, 0, 0, NULL);
    line("CreateFileMappingA(SEC_IMAGE): %s err=%s", section != NULL ? "made" : "NULL", leif(section == NULL));
    arm();
    closed = CloseHandle(image_file);
    line("CloseHandle(the file) ret=%d err=%s", closed, leif(closed == 0));
    if (section != NULL) {
        arm();
        view = (BYTE *)MapViewOfFile(section, FILE_MAP_READ, 0, 0, 0);
        line("MapViewOfFile after the file's close: %s err=%s", view != NULL ? "mapped" : "NULL",
             leif(view == NULL));
        if (view != NULL) {
            line("its headers are the loaded image's: %s",
                 yesno(memcmp(view, GetModuleHandleA(NULL), 512) == 0));
            UnmapViewOfFile(view);
        }
        CloseHandle(section);
    }

    for (i = 0; i < 30; i++) {
        image_file = CreateFileA(self, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, 0, NULL);
        image_go = CreateEventA(NULL, TRUE, FALSE, NULL);
        t = CreateThread(NULL, 0, image_closer, NULL, 0, &id);
        SetEvent(image_go);
        SetLastError(F2KT_UNTOUCHED);
        section = CreateFileMappingA(image_file, NULL, PAGE_READONLY | SEC_IMAGE, 0, 0, NULL);
        err = GetLastError();
        WaitForSingleObject(t, WAIT_MS);
        CloseHandle(t);
        CloseHandle(image_go);
        if (section != NULL) {
            made++;
            view = (BYTE *)MapViewOfFile(section, FILE_MAP_READ, 0, 0, 0);
            if (view == NULL || memcmp(view, GetModuleHandleA(NULL), 512) != 0) {
                other++;
            }
            if (view != NULL) {
                UnmapViewOfFile(view);
            }
            CloseHandle(section);
        } else if (err == ERROR_INVALID_HANDLE) {
            refused++;
        } else {
            other++;
        }
    }
    line("thirty sections against a closing handle: each made and mapped or ERROR_INVALID_HANDLE: %s",
         yesno(made + refused == 30 && other == 0));
}

/* --- devpath ------------------------------------------------------- */

/* ASCII `s` widened unit by unit into `out` (no API, any length). */
static void widen_ascii(const char *s, WCHAR *out)
{
    while ((*out++ = (WCHAR)(BYTE)*s++) != 0) {
    }
}

/* GetFullPathNameA, or (wide) GetFullPathNameW, of `in` into a buffer of
   `size` characters: the return and the error; when the path fits, the
   path and its file part, unless `show` is 0 (a long path prints as
   whether it is the input itself). Every input is absolute or a device
   name: nothing depends on the current directory. */
static void full_path(int wide, const char *label, const char *in, DWORD size, int show)
{
    static char buf[1300];
    static WCHAR wbuf[1300];
    static WCHAR win[1300];
    char *part = NULL;
    WCHAR *wpart = NULL;
    const char *aw = wide ? "W" : "A";
    const char *e;
    DWORD n;

    widen_ascii(in, win);
    arm();
    n = wide ? GetFullPathNameW(win, size, wbuf, &wpart) : GetFullPathNameA(in, size, buf, &part);
    e = leif(n == 0);
    if (n == 0 || n >= size) {
        line("GetFullPathName%s(%s, %lu): ret=%lu err=%s", aw, label, size, n, e);
    } else if (!show) {
        line("GetFullPathName%s(%s, %lu): ret=%lu err=%s, the input itself %s", aw, label, size, n, e,
             yesno(wide ? wcscmp(wbuf, win) == 0 : strcmp(buf, in) == 0));
    } else if (wide) {
        line("GetFullPathNameW(%s, %lu): ret=%lu err=%s [%s] file part [%s]", label, size, n, e, ws(wbuf),
             wpart != NULL ? ws(wpart) : "(null)");
    } else {
        line("GetFullPathNameA(%s, %lu): ret=%lu err=%s [%s] file part [%s]", label, size, n, e, buf,
             part != NULL ? part : "(null)");
    }
}

static void full_paths(int wide)
{
    static char long_unc[1200];
    static const char *const forms[] = {
        "\\\\srv\\share", "\\\\srv\\share\\", "\\\\srv\\share\\dir\\..\\..\\x", "\\\\srv", "\\\\srv\\",
        "//srv/share/a", "\\\\.\\COM1", "\\\\.\\NUL", "\\\\?\\C:\\a\\..\\b", "CON", "nul", "nul.txt",
        "C:\\x\\CON", "C:\\x\\con.txt", "C:\\x\\COM1:", "C:\\x\\CONX", NULL
    };
    int i;

    for (i = 0; forms[i] != NULL; i++) {
        full_path(wide, forms[i], forms[i], MAX_PATH, 1);
    }
    /* The size a short buffer is told: 15 characters and the terminator. */
    full_path(wide, "\\\\srv\\share\\abc", "\\\\srv\\share\\abc", 0, 1);
    full_path(wide, "\\\\srv\\share\\abc", "\\\\srv\\share\\abc", 4, 1);
    full_path(wide, "\\\\srv\\share\\abc", "\\\\srv\\share\\abc", 15, 1);
    full_path(wide, "\\\\srv\\share\\abc", "\\\\srv\\share\\abc", 16, 1);
    /* A path of 1112 characters: past MAX_PATH, and past 4 * MAX_PATH. */
    strcpy(long_unc, "\\\\srv\\share\\");
    for (i = 0; i < 1100; i++) {
        long_unc[12 + i] = (char)('a' + i % 26);
    }
    long_unc[1112] = 0;
    full_path(wide, "a 1112-character UNC path", long_unc, MAX_PATH, 0);
    full_path(wide, "a 1112-character UNC path", long_unc, 1300, 0);
}

/* A device opened by name through CreateFileA or (wide) CreateFileW,
   OPEN_EXISTING: opened or not, its file type, and for the null device a
   5-byte write and a read. The console is opened, never written. */
static void open_device(int wide, const char *label, const char *name, DWORD access, int null_device)
{
    static WCHAR wname[2 * MAX_PATH];
    HANDLE h;
    DWORD type, n;
    BOOL r;
    const char *e;
    BYTE b[4];

    widen_ascii(name, wname);
    arm();
    h = wide ? CreateFileW(wname, access, FILE_SHARE_READ | FILE_SHARE_WRITE, NULL, OPEN_EXISTING, 0, NULL)
             : CreateFileA(name, access, FILE_SHARE_READ | FILE_SHARE_WRITE, NULL, OPEN_EXISTING, 0, NULL);
    e = leif(h == INVALID_HANDLE_VALUE);
    if (h == INVALID_HANDLE_VALUE) {
        line("CreateFile%s(%s): INVALID_HANDLE_VALUE err=%s", wide ? "W" : "A", label, e);
        return;
    }
    type = GetFileType(h);
    line("CreateFile%s(%s): opened err=%s, file type %lu", wide ? "W" : "A", label, e, type);
    if (null_device) {
        n = 99;
        arm();
        r = WriteFile(h, "hello", 5, &n, NULL);
        e = leif(r == 0);
        line("  WriteFile 5 bytes: ret=%d put %lu err=%s", r, n, e);
        n = 99;
        arm();
        r = ReadFile(h, b, sizeof b, &n, NULL);
        e = leif(r == 0);
        line("  ReadFile 4 bytes: ret=%d got %lu err=%s", r, n, e);
    }
    CloseHandle(h);
}

static void devices(int wide)
{
    open_device(wide, "NUL", "NUL", GENERIC_READ | GENERIC_WRITE, 1);
    open_device(wide, "nul.txt", "nul.txt", GENERIC_READ | GENERIC_WRITE, 1);
    open_device(wide, "\\\\.\\NUL", "\\\\.\\NUL", GENERIC_READ | GENERIC_WRITE, 1);
    open_device(wide, "DATA\\NUL under the image directory", at("DATA\\NUL"), GENERIC_READ | GENERIC_WRITE, 1);
    open_device(wide, "CON, GENERIC_READ", "CON", GENERIC_READ, 0);
    open_device(wide, "CON, GENERIC_WRITE", "CON", GENERIC_WRITE, 0);
    open_device(wide, "CON, GENERIC_READ|GENERIC_WRITE", "CON", GENERIC_READ | GENERIC_WRITE, 0);
}

static void sec_devpath(void)
{
    full_paths(0);
    full_paths(1);
    devices(0);
    devices(1);
}

static char pagefile[MAX_PATH];     /* X:\pagefile.sys on the system drive */

static void open_pagefile(const char *label, DWORD access, DWORD disposition)
{
    HANDLE h;
    const char *e;

    arm();
    h = CreateFileA(pagefile, access, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    NULL, disposition, FILE_ATTRIBUTE_NORMAL, NULL);
    e = leif(h == INVALID_HANDLE_VALUE);
    if (h == INVALID_HANDLE_VALUE) {
        line("CreateFileA(pagefile.sys, %s): INVALID_HANDLE_VALUE err=%s", label, e);
    } else {
        line("CreateFileA(pagefile.sys, %s): opened err=%s", label, e);
        CloseHandle(h);
    }
}

static void sec_pagefile(void)
{
    char root[4];
    char fsname[32];
    char moved[MAX_PATH];
    WIN32_FILE_ATTRIBUTE_DATA ad;
    WIN32_FIND_DATAA fd;
    HANDLE f;
    DWORD a;
    BOOL r;

    GetWindowsDirectoryA(pagefile, sizeof pagefile);
    sprintf(root, "%c:\\", pagefile[0]);
    sprintf(pagefile, "%spagefile.sys", root);
    sprintf(moved, "%sf2kpf.sys", root);
    fsname[0] = 0;
    GetVolumeInformationA(root, NULL, 0, NULL, NULL, NULL, fsname, sizeof fsname);
    line("system drive's file system: %s", fsname);

    open_pagefile("GENERIC_READ", GENERIC_READ, OPEN_EXISTING);
    open_pagefile("GENERIC_WRITE", GENERIC_WRITE, OPEN_EXISTING);
    open_pagefile("FILE_READ_ATTRIBUTES", FILE_READ_ATTRIBUTES, OPEN_EXISTING);
    open_pagefile("no access", 0, OPEN_EXISTING);
    open_pagefile("DELETE", DELETE, OPEN_EXISTING);
    open_pagefile("TRUNCATE_EXISTING", GENERIC_WRITE, TRUNCATE_EXISTING);

    arm();
    a = GetFileAttributesA(pagefile);
    line("GetFileAttributesA: 0x%08lX err=%s", a, leif(a == INVALID_FILE_ATTRIBUTES));
    arm();
    r = GetFileAttributesExA(pagefile, GetFileExInfoStandard, &ad);
    line("GetFileAttributesExA: ret=%d err=%s%s", r, leif(r == 0),
         r && ad.dwFileAttributes != a ? " (attributes differ)" : "");

    arm();
    f = FindFirstFileA(pagefile, &fd);
    if (f == INVALID_HANDLE_VALUE) {
        line("FindFirstFileA: INVALID_HANDLE_VALUE err=%s", leif(f == INVALID_HANDLE_VALUE));
    } else {
        line("FindFirstFileA: [%s] attributes 0x%lX, size %s", fd.cFileName, fd.dwFileAttributes,
             fd.nFileSizeLow || fd.nFileSizeHigh ? "nonzero" : "zero");
        FindClose(f);
    }

    arm();
    r = DeleteFileA(pagefile);
    line("DeleteFileA: ret=%d err=%s", r, leif(r == 0));
    arm();
    r = MoveFileA(pagefile, moved);
    line("MoveFileA: ret=%d err=%s", r, leif(r == 0));
}

static const section_t sections[] = {
    { "open", sec_open, 0 },
    { "read", sec_read, 0 },
    { "seek", sec_seek, 0 },
    { "meta", sec_meta, 0 },
    { "find", sec_find, 0 },
    { "handles", sec_handles, 0 },
    { "crt", sec_crt, 0 },
    { "mapping", sec_mapping, 0 },
    { "concurrent", sec_concurrent, 0 },
    { "search", sec_search, 0 },
    { "diskfree", sec_diskfree, 0 },
    { "slots", sec_slots, 0 },
    { "flags", sec_flags, 0 },
    { "dupshare", sec_dupshare, 0 },
    { "imagesec", sec_imagesec, 0 },
    { "devpath", sec_devpath, 0 },
    { "pagefile", sec_pagefile, 0 },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    init_base();
    return run_sections("files", sections, argc, argv);
}
