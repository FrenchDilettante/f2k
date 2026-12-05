/*
 * fscache - what the file-system cache makes visible from user mode: one
 * file's mapped views, ReadFile and WriteFile all see the same bytes (one
 * data control area per file), a view never changes the file's size or
 * last-write time, when FAT's directory entry takes a file's new size and
 * time, the refusals around mapped and noncached files, and the flushes.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   viewsee      WriteFile of 100 bytes at 5000: a FILE_MAP_READ view mapped
 *                before the write sees them
 *   viewwrite    a FILE_MAP_WRITE view's write: ReadFile through another
 *                handle sees it before the unmap, and after
 *   twoviews     two write views of one mapping see each other's writes; a
 *                PAGE_READONLY mapping of the same file, made beside the
 *                PAGE_READWRITE one, sees them through its FILE_MAP_READ view
 *   twoproc      a child opens the file by name and maps it itself: it sees
 *                the parent's view write, writes a page and ends with its
 *                view still mapped; the parent's view and ReadFile see it
 *   copyview     a FILE_MAP_COPY view's write stays its own: the write view
 *                and ReadFile do not see it, nor the file after its unmap
 *   viewsize     a view's write leaves GetFileSize and the last-write time
 *                alone, while mapped and after the unmap and the close
 *   sizes        an extending WriteFile: the size by the handle, by
 *                GetFileAttributesEx, and by a child's FindFirstFile before
 *                and after the close (FAT's directory entry)
 *   times        the last-write time after a write: the handle's, at once
 *                and 3 s later, FindFirstFile's while it is open, and the
 *                file's after the close
 *   truncmapped  SetEndOfFile shrinking a file with a view mapped, then once
 *                the view and the mapping are gone
 *   growmapped   SetEndOfFile growing a mapped file; the view still reads,
 *                the new part reads zeros
 *   nobuffer     FILE_FLAG_NO_BUFFERING: an unaligned offset, length and
 *                buffer; an aligned read after a cached WriteFile through
 *                another handle
 *   writethrough FILE_FLAG_WRITE_THROUGH: written, read back
 *   flush        FlushFileBuffers on a read-write and a read-only handle and
 *                on a mapped file after a view's write; FlushViewOfFile of a
 *                whole view, a part, and an address in no view
 *   temp         FILE_ATTRIBUTE_TEMPORARY with FILE_FLAG_DELETE_ON_CLOSE:
 *                written, read back, gone after the close
 *   vdl          a file grown to 1 MiB by SetEndOfFile reads zeros; a write
 *                in it and one past its end, and the gaps before each
 *   seqscan      a 1 MiB file read in 4 KiB reads through
 *                FILE_FLAG_SEQUENTIAL_SCAN and FILE_FLAG_RANDOM_ACCESS opens
 *   imageafter   CopyFile of this program, then the copy run at once
 *
 * The files are made beside the program (FSC*.TMP, FSCIMAGE.EXE) and
 * deleted. The child process is this program, `fscache kid <part>`: not a
 * section, it prints nothing, its exit code says what it saw.
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat fscache):
 *   cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% fscache.c
 */

#include "../common/f2kt.h"

#define FSC_PAGE 0x1000u
#define FSC_SMALL 0x4000u         /* the view sections' files: 4 pages */
#define FSC_MIB 0x100000u

/* The program's own directory, with its trailing backslash. */
static char g_dir[MAX_PATH];

/* A scratch buffer for the patterns and reads: 64 KiB. */
static BYTE g_buf[0x10000];
static BYTE g_back[0x10000];

/* The byte at `offset` of every file the sections make. */
static BYTE pat(DWORD offset)
{
    return (BYTE)(offset % 251 + 1);
}

static void find_dir(void)
{
    char *slash;

    GetModuleFileNameA(NULL, g_dir, MAX_PATH);
    slash = strrchr(g_dir, '\\');
    if (slash != NULL) {
        slash[1] = '\0';
    } else {
        g_dir[0] = '\0';
    }
}

/* `name` beside the program, into `out` (MAX_PATH). */
static char *path_of(char *out, const char *name)
{
    _snprintf(out, MAX_PATH - 1, "%s%s", g_dir, name);
    out[MAX_PATH - 1] = '\0';
    return out;
}

static HANDLE open_rw(const char *path, DWORD disposition, DWORD flags)
{
    return CreateFileA(path, GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, NULL,
                       disposition, flags, NULL);
}

static HANDLE open_read(const char *path, DWORD flags)
{
    return CreateFileA(path, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, NULL, OPEN_EXISTING, flags,
                       NULL);
}

/* Write `n` bytes at `offset`; whether all of them went. */
static int write_at(HANDLE f, DWORD offset, const void *bytes, DWORD n)
{
    DWORD done = 0;

    SetFilePointer(f, (LONG)offset, NULL, FILE_BEGIN);
    return WriteFile(f, bytes, n, &done, NULL) && done == n;
}

/* Read `n` bytes at `offset` into `out`; how many came. */
static DWORD read_at(HANDLE f, DWORD offset, void *out, DWORD n)
{
    DWORD done = 0;

    SetFilePointer(f, (LONG)offset, NULL, FILE_BEGIN);
    if (!ReadFile(f, out, n, &done, NULL)) {
        return 0;
    }
    return done;
}

/* Whether `n` bytes at `p` hold the pattern from file offset `offset`. */
static int is_pat(const BYTE *p, DWORD offset, DWORD n)
{
    DWORD i;

    for (i = 0; i < n; i++) {
        if (p[i] != pat(offset + i)) {
            return 0;
        }
    }
    return 1;
}

/* Whether ReadFile of `n` bytes at `offset` reads `byte` throughout. */
static int reads_byte(HANDLE f, DWORD offset, BYTE byte, DWORD n)
{
    DWORD i;

    if (read_at(f, offset, g_back, n) != n) {
        return 0;
    }
    for (i = 0; i < n; i++) {
        if (g_back[i] != byte) {
            return 0;
        }
    }
    return 1;
}

/* Make `path` `size` bytes long, the pattern throughout, and return its
 * read-write handle (INVALID_HANDLE_VALUE, said, when it cannot). */
static HANDLE make_file(const char *path, const char *name, DWORD size)
{
    HANDLE f;
    DWORD at, chunk, i;

    DeleteFileA(path);
    arm();
    f = open_rw(path, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL);
    if (f == INVALID_HANDLE_VALUE) {
        line("CreateFile(%s): failed err=%s", name, leif(f == INVALID_HANDLE_VALUE));
        return f;
    }
    for (at = 0; at < size; at += chunk) {
        chunk = size - at < sizeof g_buf ? size - at : sizeof g_buf;
        for (i = 0; i < chunk; i++) {
            g_buf[i] = pat(at + i);
        }
        if (!write_at(f, at, g_buf, chunk)) {
            line("WriteFile(%s): failed", name);
            CloseHandle(f);
            DeleteFileA(path);
            return INVALID_HANDLE_VALUE;
        }
    }
    return f;
}

/* The whole file mapped with `protect` and viewed with `access`; NULL, said,
 * when either fails (the mapping closed again). */
static BYTE *map_whole(HANDLE f, DWORD protect, DWORD access, HANDLE *mapping)
{
    BYTE *v;

    *mapping = CreateFileMappingA(f, NULL, protect, 0, 0, NULL);
    if (*mapping == NULL) {
        arm();
        line("CreateFileMapping: failed err=%s", leif(*mapping == NULL));
        return NULL;
    }
    v = (BYTE *)MapViewOfFile(*mapping, access, 0, 0, 0);
    if (v == NULL) {
        arm();
        line("MapViewOfFile: failed err=%s", leif(v == NULL));
        CloseHandle(*mapping);
        *mapping = NULL;
    }
    return v;
}

/* Run this program as `fscache kid <part>` and wait for it: whether it
 * started, and its exit code. */
static int run_kid(const char *program, const char *part, DWORD *code)
{
    char path[MAX_PATH];
    char command[MAX_PATH + 64];
    STARTUPINFOA si;
    PROCESS_INFORMATION pi;

    if (program == NULL) {
        GetModuleFileNameA(NULL, path, MAX_PATH);
    } else {
        lstrcpynA(path, program, MAX_PATH);
    }
    _snprintf(command, sizeof command - 1, "\"%s\" kid %s", path, part);
    command[sizeof command - 1] = '\0';
    memset(&si, 0, sizeof si);
    si.cb = sizeof si;
    if (!CreateProcessA(path, command, NULL, NULL, FALSE, 0, NULL, NULL, &si, &pi)) {
        return 0;
    }
    *code = 0xFFFFFFFFu;
    if (WaitForSingleObject(pi.hProcess, WAIT_MS) == WAIT_OBJECT_0) {
        GetExitCodeProcess(pi.hProcess, code);
    } else {
        TerminateProcess(pi.hProcess, 0xFFFFFFFFu);
        WaitForSingleObject(pi.hProcess, WAIT_MS);
    }
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);
    return 1;
}

/* An open's answer: "opened", or its failure with the error (its success's
 * last error is left unprinted: CreateFile sets it by disposition). */
static void say_open(const char *what, HANDLE h)
{
    const char *e = leif(h == INVALID_HANDLE_VALUE);

    if (h != INVALID_HANDLE_VALUE) {
        line("%s: opened", what);
    } else {
        line("%s: failed err=%s", what, e);
    }
}

static void say_kid(const char *what, int started, DWORD code)
{
    if (started) {
        line("%s: exit code %lu", what, code);
    } else {
        arm();
        line("%s: CreateProcess failed err=%s", what, leif(started == 0));
    }
}

/* 2000-01-01 12:00:00 UTC, the last-write time the time sections set. */
static void y2k(FILETIME *ft)
{
    SYSTEMTIME st;

    memset(&st, 0, sizeof st);
    st.wYear = 2000;
    st.wMonth = 1;
    st.wDay = 1;
    st.wHour = 12;
    SystemTimeToFileTime(&st, ft);
}

static int is_y2k(const FILETIME *ft)
{
    FILETIME want;

    y2k(&want);
    return CompareFileTime(ft, &want) == 0;
}

/* Set `path`'s last-write time to 2000's through a handle of its own;
 * whether it took. */
static int set_y2k(const char *path)
{
    HANDLE f;
    FILETIME ft;
    BOOL ok;

    f = open_rw(path, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL);
    if (f == INVALID_HANDLE_VALUE) {
        return 0;
    }
    y2k(&ft);
    ok = SetFileTime(f, NULL, NULL, &ft);
    CloseHandle(f);
    return ok;
}

/* The last-write time and size GetFileAttributesEx gives `path`. */
static int attrs_of(const char *path, FILETIME *written, DWORD *size)
{
    WIN32_FILE_ATTRIBUTE_DATA data;

    if (!GetFileAttributesExA(path, GetFileExInfoStandard, &data)) {
        return 0;
    }
    *written = data.ftLastWriteTime;
    *size = data.nFileSizeLow;
    return 1;
}

/* --- the child ------------------------------------------------------------- */

/* twoproc's child: FSCPROC.TMP opened by name and mapped by a mapping of its
 * own; 0 when it saw the parent's write (and wrote its own, then ends with
 * the view still mapped), 1-4 for the step that failed. */
static int kid_twoproc(void)
{
    char path[MAX_PATH];
    HANDLE f, m;
    BYTE *v;

    f = open_rw(path_of(path, "FSCPROC.TMP"), OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL);
    if (f == INVALID_HANDLE_VALUE) {
        return 1;
    }
    m = CreateFileMappingA(f, NULL, PAGE_READWRITE, 0, 0, NULL);
    if (m == NULL) {
        return 2;
    }
    v = (BYTE *)MapViewOfFile(m, FILE_MAP_WRITE, 0, 0, 0);
    if (v == NULL) {
        return 3;
    }
    if (v[0x100] != 'P') {
        return 4;
    }
    v[0x3100] = 'K';
    /* Ends with the view mapped and both handles open: the process's end
     * unmaps and closes them. */
    return 0;
}

/* sizes' child: FindFirstFile's size of FSCSIZES.TMP, or 0xFFFFFFFF. */
static int kid_size(void)
{
    char path[MAX_PATH];
    WIN32_FIND_DATAA fd;
    HANDLE h;

    h = FindFirstFileA(path_of(path, "FSCSIZES.TMP"), &fd);
    if (h == INVALID_HANDLE_VALUE) {
        return (int)0xFFFFFFFFu;
    }
    FindClose(h);
    return (int)fd.nFileSizeLow;
}

static int kid(const char *part)
{
    if (strcmp(part, "twoproc") == 0) {
        return kid_twoproc();
    }
    if (strcmp(part, "size") == 0) {
        return kid_size();
    }
    if (strcmp(part, "exit") == 0) {
        return 42;
    }
    return 99;
}

/* --- viewsee --------------------------------------------------------------- */

static void sec_viewsee(void)
{
    char path[MAX_PATH];
    HANDLE f, m;
    BYTE *v;

    f = make_file(path_of(path, "FSCVSEE.TMP"), "FSCVSEE.TMP", FSC_SMALL);
    if (f == INVALID_HANDLE_VALUE) {
        return;
    }
    v = map_whole(f, PAGE_READONLY, FILE_MAP_READ, &m);
    if (v != NULL) {
        line("a FILE_MAP_READ view of the file: mapped");
        memset(g_buf, 'V', 100);
        line("WriteFile of 100 bytes at 5000: %s", write_at(f, 5000, g_buf, 100) ? "done" : "failed");
        line("the view, mapped before, sees them: %s", yesno(memcmp(v + 5000, g_buf, 100) == 0));
        line("the bytes beside them unchanged: %s",
             yesno(is_pat(v + 4900, 4900, 100) && is_pat(v + 5100, 5100, 100)));
        UnmapViewOfFile(v);
        CloseHandle(m);
    }
    CloseHandle(f);
    DeleteFileA(path);
}

/* --- viewwrite ------------------------------------------------------------- */

static void sec_viewwrite(void)
{
    char path[MAX_PATH];
    HANDLE f, g, m;
    BYTE *v;

    f = make_file(path_of(path, "FSCVWRIT.TMP"), "FSCVWRIT.TMP", FSC_SMALL);
    if (f == INVALID_HANDLE_VALUE) {
        return;
    }
    g = open_read(path, FILE_ATTRIBUTE_NORMAL);
    v = map_whole(f, PAGE_READWRITE, FILE_MAP_WRITE, &m);
    if (v != NULL && g != INVALID_HANDLE_VALUE) {
        memset(v + 0x2100, 'W', 64);
        line("a FILE_MAP_WRITE view's write of 64 bytes at 0x2100: done");
        line("ReadFile through another handle, the view still mapped, sees it: %s",
             yesno(reads_byte(g, 0x2100, 'W', 64)));
        line("ReadFile through the mapped handle sees it: %s", yesno(reads_byte(f, 0x2100, 'W', 64)));
        UnmapViewOfFile(v);
        CloseHandle(m);
        line("after the unmap, through the other handle: %s", yesno(reads_byte(g, 0x2100, 'W', 64)));
    } else if (v != NULL) {
        UnmapViewOfFile(v);
        CloseHandle(m);
    }
    if (g != INVALID_HANDLE_VALUE) {
        CloseHandle(g);
    }
    CloseHandle(f);
    DeleteFileA(path);
}

/* --- twoviews -------------------------------------------------------------- */

static void sec_twoviews(void)
{
    char path[MAX_PATH];
    HANDLE f, m, ro;
    BYTE *a, *b, *r;

    f = make_file(path_of(path, "FSCTWOV.TMP"), "FSCTWOV.TMP", FSC_SMALL);
    if (f == INVALID_HANDLE_VALUE) {
        return;
    }
    a = map_whole(f, PAGE_READWRITE, FILE_MAP_WRITE, &m);
    if (a == NULL) {
        CloseHandle(f);
        DeleteFileA(path);
        return;
    }
    b = (BYTE *)MapViewOfFile(m, FILE_MAP_WRITE, 0, 0, 0);
    line("a second FILE_MAP_WRITE view of the one mapping: %s", b != NULL ? "mapped" : "failed");
    if (b != NULL) {
        a[0x10] = 'A';
        line("the second view sees the first's write: %s", yesno(b[0x10] == 'A'));
        b[0x1010] = 'B';
        line("the first view sees the second's write: %s", yesno(a[0x1010] == 'B'));
    }
    r = map_whole(f, PAGE_READONLY, FILE_MAP_READ, &ro);
    line("a PAGE_READONLY mapping of the file beside it, a FILE_MAP_READ view: %s",
         r != NULL ? "mapped" : "failed");
    if (r != NULL) {
        line("its view sees both writes: %s", yesno(r[0x10] == 'A' && (b == NULL || r[0x1010] == 'B')));
        a[0x2020] = 'C';
        line("and a write through the first view made after it: %s", yesno(r[0x2020] == 'C'));
        line("the pages no view wrote read the file's bytes: %s", yesno(is_pat(r + 0x3000, 0x3000, FSC_PAGE)));
        UnmapViewOfFile(r);
        CloseHandle(ro);
    }
    if (b != NULL) {
        UnmapViewOfFile(b);
    }
    UnmapViewOfFile(a);
    CloseHandle(m);
    CloseHandle(f);
    DeleteFileA(path);
}

/* --- twoproc --------------------------------------------------------------- */

static void sec_twoproc(void)
{
    char path[MAX_PATH];
    HANDLE f, m;
    BYTE *v;
    DWORD code;
    int started;

    f = make_file(path_of(path, "FSCPROC.TMP"), "FSCPROC.TMP", FSC_SMALL);
    if (f == INVALID_HANDLE_VALUE) {
        return;
    }
    v = map_whole(f, PAGE_READWRITE, FILE_MAP_WRITE, &m);
    if (v != NULL) {
        v[0x100] = 'P';
        line("the parent's FILE_MAP_WRITE view wrote at 0x100");
        started = run_kid(NULL, "twoproc", &code);
        say_kid("a child's own mapping of the file, opened by name, saw it (0)", started, code);
        line("the parent's view sees the child's write: %s", yesno(v[0x3100] == 'K'));
        line("ReadFile after the child's end, its view never unmapped, sees it: %s",
             yesno(reads_byte(f, 0x3100, 'K', 1)));
        UnmapViewOfFile(v);
        CloseHandle(m);
    }
    CloseHandle(f);
    DeleteFileA(path);
}

/* --- copyview -------------------------------------------------------------- */

static void sec_copyview(void)
{
    char path[MAX_PATH];
    HANDLE f, m;
    BYTE *w, *c;

    f = make_file(path_of(path, "FSCCOPY.TMP"), "FSCCOPY.TMP", FSC_SMALL);
    if (f == INVALID_HANDLE_VALUE) {
        return;
    }
    w = map_whole(f, PAGE_READWRITE, FILE_MAP_WRITE, &m);
    if (w != NULL) {
        c = (BYTE *)MapViewOfFile(m, FILE_MAP_COPY, 0, 0, 0);
        line("a FILE_MAP_COPY view beside a FILE_MAP_WRITE view: %s", c != NULL ? "mapped" : "failed");
        if (c != NULL) {
            c[0x200] = 'C';
            line("the copy view reads its own write: %s", yesno(c[0x200] == 'C'));
            line("the write view does not see it: %s", yesno(w[0x200] == pat(0x200)));
            line("ReadFile does not see it: %s", yesno(reads_byte(f, 0x200, pat(0x200), 1)));
            UnmapViewOfFile(c);
            line("after the copy view's unmap: the file unchanged %s",
                 yesno(reads_byte(f, 0x200, pat(0x200), 1) && w[0x200] == pat(0x200)));
        }
        UnmapViewOfFile(w);
        CloseHandle(m);
    }
    CloseHandle(f);
    DeleteFileA(path);
}

/* --- viewsize -------------------------------------------------------------- */

static void sec_viewsize(void)
{
    char path[MAX_PATH];
    HANDLE f, m;
    BYTE *w;
    FILETIME written;
    DWORD size;

    f = make_file(path_of(path, "FSCVSIZE.TMP"), "FSCVSIZE.TMP", FSC_SMALL);
    if (f == INVALID_HANDLE_VALUE) {
        return;
    }
    CloseHandle(f);
    line("the last-write time set to 2000-01-01: %s", yesno(set_y2k(path)));
    f = open_rw(path, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL);
    w = map_whole(f, PAGE_READWRITE, FILE_MAP_WRITE, &m);
    if (w != NULL) {
        w[0x300] = 'S';
        w[FSC_SMALL - 1] = 'E';
        line("a FILE_MAP_WRITE view wrote its first and last pages");
        line("GetFileSize: %lu", GetFileSize(f, NULL));
        GetFileTime(f, NULL, NULL, &written);
        line("GetFileTime's last write still 2000-01-01's: %s", yesno(is_y2k(&written)));
        UnmapViewOfFile(w);
        CloseHandle(m);
    }
    CloseHandle(f);
    if (attrs_of(path, &written, &size)) {
        line("after the unmap and the close: size %lu, last write still 2000-01-01's %s",
             size, yesno(is_y2k(&written)));
    }
    f = open_read(path, FILE_ATTRIBUTE_NORMAL);
    line("the view's writes are in the file: %s",
         yesno(reads_byte(f, 0x300, 'S', 1) && reads_byte(f, FSC_SMALL - 1, 'E', 1)));
    CloseHandle(f);
    DeleteFileA(path);
}

/* --- sizes ----------------------------------------------------------------- */

static void sec_sizes(void)
{
    char path[MAX_PATH];
    HANDLE f;
    FILETIME written;
    DWORD size, code, i;
    int started;

    f = make_file(path_of(path, "FSCSIZES.TMP"), "FSCSIZES.TMP", 1000);
    if (f == INVALID_HANDLE_VALUE) {
        return;
    }
    CloseHandle(f);
    f = open_rw(path, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL);
    for (i = 0; i < 8000; i++) {
        g_buf[i] = pat(1000 + i);
    }
    line("a 1000-byte file, closed, opened again; WriteFile of 8000 bytes at its end: %s",
         write_at(f, 1000, g_buf, 8000) ? "done" : "failed");
    line("GetFileSize: %lu", GetFileSize(f, NULL));
    if (attrs_of(path, &written, &size)) {
        line("GetFileAttributesEx by name: %lu", size);
    }
    started = run_kid(NULL, "size", &code);
    say_kid("a child's FindFirstFile, the handle still open", started, code);
    CloseHandle(f);
    started = run_kid(NULL, "size", &code);
    say_kid("a child's FindFirstFile after the close", started, code);
    DeleteFileA(path);
}

/* --- times ----------------------------------------------------------------- */

static void sec_times(void)
{
    char path[MAX_PATH];
    HANDLE f, h;
    FILETIME written, before;
    ULARGE_INTEGER at, then;
    WIN32_FIND_DATAA fd;
    DWORD size;

    f = make_file(path_of(path, "FSCTIMES.TMP"), "FSCTIMES.TMP", FSC_PAGE);
    if (f == INVALID_HANDLE_VALUE) {
        return;
    }
    CloseHandle(f);
    line("the last-write time set to 2000-01-01: %s", yesno(set_y2k(path)));
    f = open_rw(path, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL);
    memset(g_buf, 'T', 100);
    GetSystemTimeAsFileTime(&before);
    line("opened again, WriteFile of 100 bytes: %s", write_at(f, 0, g_buf, 100) ? "done" : "failed");
    GetFileTime(f, NULL, NULL, &written);
    line("GetFileTime on the handle at once: still 2000-01-01's %s", yesno(is_y2k(&written)));
    Sleep(3000);
    GetFileTime(f, NULL, NULL, &written);
    line("3 s later: still 2000-01-01's %s", yesno(is_y2k(&written)));
    h = FindFirstFileA(path, &fd);
    if (h != INVALID_HANDLE_VALUE) {
        FindClose(h);
        line("FindFirstFile's, the handle still open: still 2000-01-01's %s", yesno(is_y2k(&fd.ftLastWriteTime)));
    }
    CloseHandle(f);
    if (attrs_of(path, &written, &size)) {
        /* Not before the write, to FAT's 2 s. */
        at.u.LowPart = before.dwLowDateTime;
        at.u.HighPart = before.dwHighDateTime;
        then.u.LowPart = written.dwLowDateTime;
        then.u.HighPart = written.dwHighDateTime;
        line("after the close: still 2000-01-01's %s, not before the write %s", yesno(is_y2k(&written)),
             yesno(then.QuadPart + 20000000 >= at.QuadPart));
    }
    DeleteFileA(path);
}

/* --- truncmapped ----------------------------------------------------------- */

static void sec_truncmapped(void)
{
    char path[MAX_PATH];
    HANDLE f, m;
    BYTE *v;
    BOOL ok;

    f = make_file(path_of(path, "FSCTRUNC.TMP"), "FSCTRUNC.TMP", FSC_SMALL);
    if (f == INVALID_HANDLE_VALUE) {
        return;
    }
    v = map_whole(f, PAGE_READONLY, FILE_MAP_READ, &m);
    if (v != NULL) {
        SetFilePointer(f, FSC_PAGE, NULL, FILE_BEGIN);
        arm();
        ok = SetEndOfFile(f);
        line("SetEndOfFile to 4096, a view mapped: ret=%d err=%s", ok, leif(ok == 0));
        line("GetFileSize: %lu", GetFileSize(f, NULL));
        line("the view still reads its last page: %s", yesno(is_pat(v + 0x3000, 0x3000, FSC_PAGE)));
        UnmapViewOfFile(v);
        CloseHandle(m);
        SetFilePointer(f, FSC_PAGE, NULL, FILE_BEGIN);
        arm();
        ok = SetEndOfFile(f);
        line("again, the view unmapped and the mapping closed: ret=%d err=%s", ok, leif(ok == 0));
        line("GetFileSize: %lu", GetFileSize(f, NULL));
    }
    CloseHandle(f);
    DeleteFileA(path);
}

/* --- growmapped ------------------------------------------------------------ */

static void sec_growmapped(void)
{
    char path[MAX_PATH];
    HANDLE f, m;
    BYTE *v;
    BOOL ok;

    f = make_file(path_of(path, "FSCGROW.TMP"), "FSCGROW.TMP", FSC_SMALL);
    if (f == INVALID_HANDLE_VALUE) {
        return;
    }
    v = map_whole(f, PAGE_READWRITE, FILE_MAP_WRITE, &m);
    if (v != NULL) {
        SetFilePointer(f, 2 * FSC_SMALL, NULL, FILE_BEGIN);
        arm();
        ok = SetEndOfFile(f);
        line("SetEndOfFile to 32768, a view of the first 16384 mapped: ret=%d err=%s", ok, leif(ok == 0));
        line("GetFileSize: %lu", GetFileSize(f, NULL));
        line("the view still reads the file: %s", yesno(is_pat(v, 0, FSC_SMALL)));
        line("ReadFile of the new part: zeros %s", yesno(reads_byte(f, FSC_SMALL, 0, FSC_SMALL)));
        UnmapViewOfFile(v);
        CloseHandle(m);
    }
    CloseHandle(f);
    DeleteFileA(path);
}

/* --- nobuffer -------------------------------------------------------------- */

/* A noncached ReadFile of `n` bytes at `offset` into `buf`, through an
 * OVERLAPPED's offset (the handle is synchronous: the call waits). */
static void nb_read(const char *label, HANDLE n, BYTE *buf, DWORD offset, DWORD count)
{
    OVERLAPPED ov;
    DWORD done = 0;
    BOOL ok;

    memset(&ov, 0, sizeof ov);
    ov.Offset = offset;
    arm();
    ok = ReadFile(n, buf, count, &done, &ov);
    line("ReadFile, %s: ret=%d err=%s read %lu", label, ok, leif(ok == 0), done);
}

static void sec_nobuffer(void)
{
    char path[MAX_PATH];
    HANDLE f, n;
    BYTE *buf;
    OVERLAPPED ov;
    DWORD done = 0;
    BOOL ok;

    f = make_file(path_of(path, "FSCNOBUF.TMP"), "FSCNOBUF.TMP", FSC_SMALL);
    if (f == INVALID_HANDLE_VALUE) {
        return;
    }
    arm();
    n = open_rw(path, OPEN_EXISTING, FILE_FLAG_NO_BUFFERING);
    say_open("CreateFile(FILE_FLAG_NO_BUFFERING)", n);
    buf = (BYTE *)VirtualAlloc(NULL, 2 * FSC_PAGE, MEM_COMMIT, PAGE_READWRITE);
    if (n != INVALID_HANDLE_VALUE && buf != NULL) {
        nb_read("offset 100, 512 bytes", n, buf, 100, 512);
        nb_read("offset 0, 100 bytes", n, buf, 0, 100);
        nb_read("offset 0, 512 bytes, the buffer at an odd address", n, buf + 1, 0, 512);
        memset(&ov, 0, sizeof ov);
        arm();
        ok = WriteFile(n, buf, 100, &done, &ov);
        line("WriteFile, offset 0, 100 bytes: ret=%d err=%s written %lu", ok, leif(ok == 0), done);
        nb_read("offset 512, 512 bytes, aligned", n, buf, 512, 512);
        line("it reads the file's bytes: %s", yesno(is_pat(buf, 512, 512)));
        memset(g_buf, 'N', 16);
        line("a cached WriteFile of 16 bytes at 4096 through the first handle: %s",
             write_at(f, FSC_PAGE, g_buf, 16) ? "done" : "failed");
        nb_read("offset 4096, 512 bytes", n, buf, FSC_PAGE, 512);
        line("it sees the cached write: %s",
             yesno(memcmp(buf, g_buf, 16) == 0 && is_pat(buf + 16, FSC_PAGE + 16, 496)));
    }
    if (buf != NULL) {
        VirtualFree(buf, 0, MEM_RELEASE);
    }
    if (n != INVALID_HANDLE_VALUE) {
        CloseHandle(n);
    }
    CloseHandle(f);
    DeleteFileA(path);
}

/* --- writethrough ---------------------------------------------------------- */

static void sec_writethrough(void)
{
    char path[MAX_PATH];
    HANDLE w, r;
    DWORD i;

    path_of(path, "FSCWRTHR.TMP");
    DeleteFileA(path);
    arm();
    w = open_rw(path, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL | FILE_FLAG_WRITE_THROUGH);
    say_open("CreateFile(FILE_FLAG_WRITE_THROUGH)", w);
    if (w == INVALID_HANDLE_VALUE) {
        return;
    }
    for (i = 0; i < 6000; i++) {
        g_buf[i] = pat(i);
    }
    line("WriteFile of 6000 bytes: %s", write_at(w, 0, g_buf, 6000) ? "done" : "failed");
    line("GetFileSize: %lu", GetFileSize(w, NULL));
    line("read back through the handle: %s",
         yesno(read_at(w, 0, g_back, 6000) == 6000 && is_pat(g_back, 0, 6000)));
    r = open_read(path, FILE_ATTRIBUTE_NORMAL);
    line("read back through another handle: %s",
         yesno(read_at(r, 0, g_back, 6000) == 6000 && is_pat(g_back, 0, 6000)));
    CloseHandle(r);
    CloseHandle(w);
    DeleteFileA(path);
}

/* --- flush ----------------------------------------------------------------- */

static void sec_flush(void)
{
    char path[MAX_PATH];
    HANDLE f, r, m;
    BYTE *v, *priv;
    BOOL ok;

    f = make_file(path_of(path, "FSCFLUSH.TMP"), "FSCFLUSH.TMP", FSC_SMALL);
    if (f == INVALID_HANDLE_VALUE) {
        return;
    }
    memset(g_buf, 'F', 16);
    write_at(f, 0x100, g_buf, 16);
    arm();
    ok = FlushFileBuffers(f);
    line("FlushFileBuffers(read-write handle, after a write): ret=%d err=%s", ok, leif(ok == 0));
    r = open_read(path, FILE_ATTRIBUTE_NORMAL);
    arm();
    ok = FlushFileBuffers(r);
    line("FlushFileBuffers(read-only handle): ret=%d err=%s", ok, leif(ok == 0));
    v = map_whole(f, PAGE_READWRITE, FILE_MAP_WRITE, &m);
    if (v != NULL) {
        memset(v + 0x2000, 'M', 16);
        arm();
        ok = FlushFileBuffers(f);
        line("FlushFileBuffers(the mapped file, after a view's write): ret=%d err=%s", ok, leif(ok == 0));
        arm();
        ok = FlushViewOfFile(v, 0);
        line("FlushViewOfFile(the whole view): ret=%d err=%s", ok, leif(ok == 0));
        arm();
        ok = FlushViewOfFile(v + 0x2000, 0x100);
        line("FlushViewOfFile(256 bytes inside it): ret=%d err=%s", ok, leif(ok == 0));
        priv = (BYTE *)VirtualAlloc(NULL, FSC_PAGE, MEM_COMMIT, PAGE_READWRITE);
        arm();
        ok = FlushViewOfFile(priv, 0);
        line("FlushViewOfFile(a private page, in no view): ret=%d err=%s", ok, leif(ok == 0));
        VirtualFree(priv, 0, MEM_RELEASE);
        line("ReadFile through the read-only handle sees both writes: %s",
             yesno(reads_byte(r, 0x100, 'F', 16) && reads_byte(r, 0x2000, 'M', 16)));
        UnmapViewOfFile(v);
        CloseHandle(m);
    }
    CloseHandle(r);
    CloseHandle(f);
    DeleteFileA(path);
}

/* --- temp ------------------------------------------------------------------ */

static void sec_temp(void)
{
    char path[MAX_PATH];
    HANDLE t;
    DWORD attributes, i;

    path_of(path, "FSCTEMP.TMP");
    DeleteFileA(path);
    arm();
    t = CreateFileA(path, GENERIC_READ | GENERIC_WRITE, 0, NULL, CREATE_ALWAYS,
                    FILE_ATTRIBUTE_TEMPORARY | FILE_FLAG_DELETE_ON_CLOSE, NULL);
    say_open("CreateFile(FILE_ATTRIBUTE_TEMPORARY, FILE_FLAG_DELETE_ON_CLOSE)", t);
    if (t == INVALID_HANDLE_VALUE) {
        return;
    }
    for (i = 0; i < 5000; i++) {
        g_buf[i] = pat(i);
    }
    line("WriteFile of 5000 bytes: %s", write_at(t, 0, g_buf, 5000) ? "done" : "failed");
    line("read back: %s", yesno(read_at(t, 0, g_back, 5000) == 5000 && is_pat(g_back, 0, 5000)));
    CloseHandle(t);
    arm();
    attributes = GetFileAttributesA(path);
    line("after the close, GetFileAttributes: %s err=%s",
         attributes == INVALID_FILE_ATTRIBUTES ? "gone" : "there", leif(attributes == INVALID_FILE_ATTRIBUTES));
    DeleteFileA(path);
}

/* --- vdl ------------------------------------------------------------------- */

static void sec_vdl(void)
{
    char path[MAX_PATH];
    HANDLE f;
    BOOL ok;

    path_of(path, "FSCVDL.TMP");
    DeleteFileA(path);
    f = open_rw(path, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL);
    if (f == INVALID_HANDLE_VALUE) {
        arm();
        line("CreateFile(FSCVDL.TMP): failed err=%s", leif(f == INVALID_HANDLE_VALUE));
        return;
    }
    SetFilePointer(f, FSC_MIB, NULL, FILE_BEGIN);
    arm();
    ok = SetEndOfFile(f);
    line("an empty file, SetEndOfFile to 1 MiB: ret=%d err=%s, size %lu", ok, leif(ok == 0), GetFileSize(f, NULL));
    line("ReadFile of 4096 bytes at 512 KiB: zeros %s", yesno(reads_byte(f, 0x80000, 0, FSC_PAGE)));
    memset(g_buf, 'D', 16);
    line("WriteFile of 16 bytes at 768 KiB: %s", write_at(f, 0xC0000, g_buf, 16) ? "done" : "failed");
    line("the gap before it, 4096 bytes at 640 KiB: zeros %s", yesno(reads_byte(f, 0xA0000, 0, FSC_PAGE)));
    line("its bytes read back: %s, the rest of its page zeros %s", yesno(reads_byte(f, 0xC0000, 'D', 16)),
         yesno(reads_byte(f, 0xC0010, 0, FSC_PAGE - 16)));
    line("WriteFile of 16 bytes at 1.5 MiB, past the end: %s",
         write_at(f, 0x180000, g_buf, 16) ? "done" : "failed");
    line("GetFileSize: %lu", GetFileSize(f, NULL));
    line("the gap past the old end, 4096 bytes at 1.25 MiB: zeros %s",
         yesno(reads_byte(f, 0x140000, 0, FSC_PAGE)));
    line("the last 4096 bytes before the write: zeros %s", yesno(reads_byte(f, 0x17F000, 0, FSC_PAGE)));
    CloseHandle(f);
    f = open_read(path, FILE_ATTRIBUTE_NORMAL);
    line("after the close, through a new handle: the writes %s, the gaps zeros %s",
         yesno(reads_byte(f, 0xC0000, 'D', 16) && reads_byte(f, 0x180000, 'D', 16)),
         yesno(reads_byte(f, 0xA0000, 0, FSC_PAGE) && reads_byte(f, 0x140000, 0, FSC_PAGE)));
    CloseHandle(f);
    DeleteFileA(path);
}

/* --- seqscan --------------------------------------------------------------- */

static void scan(HANDLE f, const char *flag)
{
    DWORD at, total = 0, done;
    int match = 1;

    for (at = 0; at < FSC_MIB; at += FSC_PAGE) {
        done = 0;
        if (!ReadFile(f, g_back, FSC_PAGE, &done, NULL) || done != FSC_PAGE) {
            total += done;
            match = 0;
            break;
        }
        total += done;
        match = match && is_pat(g_back, at, FSC_PAGE);
    }
    line("%s: %lu bytes read in 4096-byte reads, the file's %s", flag, total, yesno(match));
}

static void sec_seqscan(void)
{
    char path[MAX_PATH];
    HANDLE f;

    f = make_file(path_of(path, "FSCSEQ.TMP"), "FSCSEQ.TMP", FSC_MIB);
    if (f == INVALID_HANDLE_VALUE) {
        return;
    }
    CloseHandle(f);
    f = open_read(path, FILE_FLAG_SEQUENTIAL_SCAN);
    if (f != INVALID_HANDLE_VALUE) {
        scan(f, "FILE_FLAG_SEQUENTIAL_SCAN");
        CloseHandle(f);
    }
    f = open_read(path, FILE_FLAG_RANDOM_ACCESS);
    if (f != INVALID_HANDLE_VALUE) {
        scan(f, "FILE_FLAG_RANDOM_ACCESS");
        CloseHandle(f);
    }
    DeleteFileA(path);
}

/* --- imageafter ------------------------------------------------------------ */

static void sec_imageafter(void)
{
    char self[MAX_PATH];
    char copy[MAX_PATH];
    DWORD code;
    BOOL ok;
    int started;

    GetModuleFileNameA(NULL, self, MAX_PATH);
    path_of(copy, "FSCIMAGE.EXE");
    DeleteFileA(copy);
    arm();
    ok = CopyFileA(self, copy, FALSE);
    if (!ok) {
        line("CopyFile(this program, FSCIMAGE.EXE): ret=0 err=%s", leif(ok == 0));
        return;
    }
    line("CopyFile(this program, FSCIMAGE.EXE): ret=1");
    started = run_kid(copy, "exit", &code);
    say_kid("the copy run at once (42)", started, code);
    arm();
    ok = DeleteFileA(copy);
    line("DeleteFile(FSCIMAGE.EXE) after its end: ret=%d err=%s", ok, leif(ok == 0));
}

/* --- main ------------------------------------------------------------------ */

static const section_t sections[] = {
    { "viewsee", sec_viewsee, F2KT_ALWAYS },
    { "viewwrite", sec_viewwrite, F2KT_ALWAYS },
    { "twoviews", sec_twoviews, F2KT_ALWAYS },
    { "twoproc", sec_twoproc, F2KT_ALWAYS },
    { "copyview", sec_copyview, F2KT_ALWAYS },
    { "viewsize", sec_viewsize, F2KT_ALWAYS },
    { "sizes", sec_sizes, F2KT_ALWAYS },
    { "times", sec_times, F2KT_ALWAYS },
    { "truncmapped", sec_truncmapped, F2KT_ALWAYS },
    { "growmapped", sec_growmapped, F2KT_ALWAYS },
    { "nobuffer", sec_nobuffer, F2KT_ALWAYS },
    { "writethrough", sec_writethrough, F2KT_ALWAYS },
    { "flush", sec_flush, F2KT_ALWAYS },
    { "temp", sec_temp, F2KT_ALWAYS },
    { "vdl", sec_vdl, F2KT_ALWAYS },
    { "seqscan", sec_seqscan, F2KT_ALWAYS },
    { "imageafter", sec_imageafter, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    SetErrorMode(SEM_NOGPFAULTERRORBOX | SEM_FAILCRITICALERRORS);
    find_dir();
    if (argc >= 3 && strcmp(argv[1], "kid") == 0) {
        return kid(argv[2]);
    }
    return run_sections("fscache", sections, argc, argv);
}
