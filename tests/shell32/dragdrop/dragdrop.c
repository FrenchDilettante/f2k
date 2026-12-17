/*
 * dragdrop - shell32's drag-and-drop and small utilities: DragAcceptFiles,
 * DragQueryFileA/W, DragQueryPoint, DragFinish, CommandLineToArgvW and the
 * She* drive/dir helpers (SheChangeDirExW, SheGetCurDrive, SheFullPathW).
 *
 * shell32.dll is loaded with LoadLibraryA first (a fresh console process does
 * not have it loaded), then every shell32 export is resolved through GetProcAddress: a missing one
 * prints "<Name>: absent" and its section goes on without it.
 *
 * No real drag happens: the HDROPs are fabricated (a GlobalAlloc'd
 * DROPFILES header plus a double-NUL-terminated file list, ANSI or wide),
 * which is all DragQueryFile/DragQueryPoint read and all DragFinish frees.
 * No absolute path, handle or count beyond the fabricated list's is
 * printed: paths print as their leaf, the count query's result as a number.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   query         DragQueryFileA/W on the fabricated HDROP: the 0xFFFFFFFF
 *                 count query, per-index copies, an out-of-range index, a
 *                 NULL buffer, a too-small buffer, a NULL HDROP;
 *                 DragQueryPoint; the wide HDROP through DragQueryFileW
 *   accept-finish DragAcceptFiles on the fixture's own hidden window (TRUE
 *                 then FALSE), DragFinish freeing a fabricated HDROP and
 *                 NULL
 *   argv          CommandLineToArgvW: plain, quoted, backslash-quote, extra
 *                 whitespace, empty and single-quoted-argument command lines
 *   shellextra    SheChangeDirExW into the fixture's SCRATCH directory,
 *                 SheGetCurDrive, SheFullPathW of a relative name (full
 *                 path and too-small buffer), then back out
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat dragdrop):
 *   cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% dragdrop.c user32.lib
 */

#include "../common/f2kt.h"

/* hdrop_t (shellapi.h's, not in windows.h) and DROPFILES' layout, declared
 * here so no SDK shell header is needed. */
typedef void *hdrop_t;
typedef struct {
    DWORD pFiles;
    POINT pt;
    BOOL fNC;
    BOOL fWide;
} dropfiles_t;

typedef void (WINAPI *drag_accept_t)(HWND, BOOL);
typedef UINT (WINAPI *drag_query_a_t)(hdrop_t, UINT, LPSTR, UINT);
typedef UINT (WINAPI *drag_query_w_t)(hdrop_t, UINT, LPWSTR, UINT);
typedef HWND (WINAPI *drag_query_point_t)(hdrop_t, LPPOINT);
typedef void (WINAPI *drag_finish_t)(hdrop_t);
typedef LPWSTR *(WINAPI *argvw_t)(LPCWSTR, int *);
typedef int (WINAPI *she_chdir_ex_w_t)(WCHAR *);
typedef int (WINAPI *she_get_cur_drive_t)(void);
typedef int (WINAPI *she_full_path_w_t)(WCHAR *, DWORD, WCHAR *);

static drag_accept_t daccept;
static drag_query_a_t dq_a;
static drag_query_w_t dq_w;
static drag_query_point_t dq_point;
static drag_finish_t dfinish;
static argvw_t argvw;
static she_chdir_ex_w_t she_chdir;
static she_get_cur_drive_t she_drive;
static she_full_path_w_t she_full;

static char base[MAX_PATH];
static char kid[MAX_PATH];
static char note[MAX_PATH];

/* shell32's export, or NULL (printed as absent). */
/* shell32.dll, loaded once in main: a fresh console process does not have
 * it loaded, so GetModuleHandleA alone can return NULL there. */
static HMODULE shell32_mod;

static FARPROC resolve(const char *name)
{
    FARPROC p = GetProcAddress(shell32_mod, name);

    if (p == NULL) {
        line("%s: absent", name);
    }
    return p;
}

static void wat(const char *s, WCHAR *w)
{
    MultiByteToWideChar(CP_ACP, 0, s, -1, w, MAX_PATH);
}

static const char *leaf(const char *path, char *out, int size)
{
    const char *b = path;
    const char *p;
    int n = 0;

    for (p = path; *p != 0; p++) {
        if (*p == '\\' || *p == '/' || *p == ':') {
            b = p + 1;
        }
    }
    while (*b != 0 && n < size - 1) {
        out[n++] = *b++;
    }
    out[n] = 0;
    return out;
}

static const char *wleaf(const WCHAR *path)
{
    static char out[64];
    const WCHAR *b = path;
    const WCHAR *p;
    int n = 0;

    for (p = path; *p != 0; p++) {
        if (*p == L'\\' || *p == L'/' || *p == L':') {
            b = p + 1;
        }
    }
    while (*b != 0 && n < (int)sizeof out - 1) {
        out[n++] = (char)*b++;
    }
    out[n] = 0;
    return out;
}

static const char *wrooted(const WCHAR *path)
{
    if (path[0] != 0 && path[1] == L':' && path[2] == L'\\') {
        return "yes";
    }
    return "no";
}

static void write_file(const char *path, const char *text)
{
    HANDLE h = CreateFileA(path, GENERIC_WRITE, 0, NULL, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
    DWORD put;

    if (h != INVALID_HANDLE_VALUE) {
        WriteFile(h, text, strlen(text), &put, NULL);
        CloseHandle(h);
    }
}

static void init_scratch(void)
{
    char *p;

    GetModuleFileNameA(NULL, base, sizeof base);
    p = strrchr(base, '\\');
    if (p != NULL) {
        p[1] = 0;
    } else {
        base[0] = 0;
    }
    strcat(base, "SCRATCH\\");
    CreateDirectoryA(base, NULL);
    strcpy(kid, base);
    strcat(kid, "KID.EXE");
    strcpy(note, base);
    strcat(note, "NOTE.TXT");
    write_file(note, "a note\r\n");
}

/* A fabricated HDROP listing KID.EXE and NOTE.TXT, ANSI or wide. */
static hdrop_t make_hdrop(int wide)
{
    dropfiles_t *df;
    char *files;
    WCHAR *wfiles;
    DWORD size;
    void *g;

    if (wide) {
        size = sizeof(dropfiles_t) + (DWORD)((strlen(kid) + 1 + strlen(note) + 1 + 1) * sizeof(WCHAR));
    } else {
        size = sizeof(dropfiles_t) + (DWORD)(strlen(kid) + 1 + strlen(note) + 1 + 1);
    }
    g = (void *)GlobalAlloc(GPTR, size);
    if (g == NULL) {
        return NULL;
    }
    df = (dropfiles_t *)GlobalLock(g);
    df->pFiles = sizeof(dropfiles_t);
    df->pt.x = 0;
    df->pt.y = 0;
    df->fNC = FALSE;
    df->fWide = wide;
    if (wide) {
        wfiles = (WCHAR *)((char *)df + sizeof(dropfiles_t));
        wat(kid, wfiles);
        wat(note, wfiles + wcslen(wfiles) + 1);
        wfiles[wcslen(wfiles) + 1 + wcslen(wfiles + wcslen(wfiles) + 1) + 1] = 0;
    } else {
        files = (char *)df + sizeof(dropfiles_t);
        strcpy(files, kid);
        strcpy(files + strlen(kid) + 1, note);
        files[strlen(kid) + 1 + strlen(note) + 1] = 0;
    }
    GlobalUnlock(g);
    return (hdrop_t)g;
}

static LRESULT CALLBACK plain_proc(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam)
{
    return DefWindowProcA(hwnd, msg, wParam, lParam);
}

/* The fixture's own hidden window. */
static HWND make_window(void)
{
    WNDCLASSA wc;
    HWND h;

    ZeroMemory(&wc, sizeof wc);
    wc.lpfnWndProc = plain_proc;
    wc.hInstance = GetModuleHandleA(NULL);
    wc.lpszClassName = "F2KDragDrop";
    RegisterClassA(&wc);
    h = CreateWindowExA(0, "F2KDragDrop", "f2k", WS_POPUP, 0, 0, 0, 0, NULL, NULL, GetModuleHandleA(NULL), NULL);
    return h;
}

/* --- query ---------------------------------------------------------- */

static void sec_query(void)
{
    hdrop_t h, hw;
    char buf[MAX_PATH];
    WCHAR wbuf[MAX_PATH];
    char lf[64];
    POINT pt;
    HWND hwnd;
    UINT n;

    if (dq_a == NULL || dq_w == NULL || dq_point == NULL || dfinish == NULL) {
        return;
    }
    h = make_hdrop(0);
    hw = make_hdrop(1);
    if (h == NULL || hw == NULL) {
        line("make_hdrop: failed");
        return;
    }

    arm();
    n = dq_a(h, 0xFFFFFFFF, NULL, 0);
    line("DragQueryFileA count: %u err=%s", n, leif(n == 0));

    buf[0] = 0;
    arm();
    n = dq_a(h, 0, buf, sizeof buf);
    line("DragQueryFileA index 0: ret=%u leaf=%s err=%s", n, leaf(buf, lf, sizeof lf), leif(n == 0));

    buf[0] = 0;
    arm();
    n = dq_a(h, 1, buf, sizeof buf);
    line("DragQueryFileA index 1: ret=%u leaf=%s err=%s", n, leaf(buf, lf, sizeof lf), leif(n == 0));

    arm();
    n = dq_a(h, 2, buf, sizeof buf);
    line("DragQueryFileA index 2 (out of range): ret=%u err=%s", n, leif(n == 0));

    arm();
    n = dq_a(h, 0, NULL, 0);
    line("DragQueryFileA NULL buffer: ret=%u err=%s", n, leif(n == 0));

    arm();
    n = dq_a(h, 0, buf, 3);
    line("DragQueryFileA 3-byte buffer: ret=%u err=%s", n, leif(n == 0));

    arm();
    n = dq_a(NULL, 0xFFFFFFFF, NULL, 0);
    line("DragQueryFileA NULL hdrop count: ret=%u err=%s", n, leif(n == 0));

    arm();
    hwnd = dq_point(h, &pt);
    line("DragQueryPoint: hwnd=%s err=%s", yesno(hwnd != NULL), leif(hwnd == NULL));

    arm();
    n = dq_w(hw, 0xFFFFFFFF, NULL, 0);
    line("DragQueryFileW count: %u err=%s", n, leif(n == 0));

    wbuf[0] = 0;
    arm();
    n = dq_w(hw, 0, wbuf, sizeof wbuf / sizeof wbuf[0]);
    line("DragQueryFileW index 0: ret=%u leaf=%s err=%s", n, wleaf(wbuf), leif(n == 0));

    dfinish(h);
    dfinish(hw);
    line("DragFinish on both fabricated HDROPs: called");
}

/* --- accept-finish -------------------------------------------------- */

static void sec_accept_finish(void)
{
    HWND w;
    hdrop_t h;

    if (daccept == NULL || dfinish == NULL) {
        return;
    }
    w = make_window();
    line("window: %s", yesno(w != NULL));
    daccept(w, TRUE);
    line("DragAcceptFiles(hwnd, TRUE): called");
    daccept(w, FALSE);
    line("DragAcceptFiles(hwnd, FALSE): called");

    h = make_hdrop(0);
    if (h != NULL) {
        dfinish(h);
        line("DragFinish(fabricated): freed=%s", yesno(GlobalHandle(h) == NULL));
    }
    dfinish(NULL);
    line("DragFinish(NULL): called");
}

/* --- argv ----------------------------------------------------------- */

static void sec_argv(void)
{
    static const WCHAR *cases[] = {
        L"prog.exe a b c",
        L"prog.exe \"a b\" c",
        L"prog.exe \"a\\\"b\" c",
        L"prog.exe  spaced\targs ",
        L"",
        L"\"only\""
    };
    LPWSTR *av;
    int c;
    int i, k;

    if (argvw == NULL) {
        return;
    }
    for (k = 0; k < 6; k++) {
        arm();
        av = argvw(cases[k], &c);
        line("CommandLineToArgvW case %d: argc=%d argv=%s err=%s", k, c, yesno(av != NULL), leif(av == NULL));
        if (av != NULL) {
            for (i = 0; i < c; i++) {
                line("  arg[%d]=%s", i, ws(av[i]));
            }
            LocalFree(av);
        }
    }
}

/* --- shellextra ------------------------------------------------------ */

static void sec_shellextra(void)
{
    WCHAR wdir[MAX_PATH];
    WCHAR worig[MAX_PATH];
    WCHAR wrel[32];
    WCHAR full[MAX_PATH];
    WCHAR small[4];
    int r, d;

    if (she_chdir == NULL || she_drive == NULL || she_full == NULL) {
        return;
    }
    GetCurrentDirectoryW(MAX_PATH, worig);

    wat(base, wdir);
    arm();
    r = she_chdir(wdir);
    line("SheChangeDirExW SCRATCH: ret=%d err=%s", r, leif(r != 0));

    arm();
    d = she_drive();
    line("SheGetCurDrive after: in 0..25=%s err=%s", yesno(d >= 0 && d < 26), leif(d < 0));

    wat("KID.EXE", wrel);
    full[0] = 0;
    arm();
    r = she_full(wrel, MAX_PATH, full);
    line("SheFullPathW KID.EXE: ret=%d rooted=%s leaf=%s err=%s", r, wrooted(full), wleaf(full), leif(r != 0));

    small[0] = 0;
    arm();
    r = she_full(wrel, 4, small);
    line("SheFullPathW 4-unit buffer: ret=%d err=%s", r, leif(r != 0));

    arm();
    r = she_chdir(worig);
    line("SheChangeDirExW back: ret=%d err=%s", r, leif(r != 0));
}

static const section_t sections[] = {
    { "query", sec_query, F2KT_ALWAYS },
    { "accept-finish", sec_accept_finish, F2KT_ALWAYS },
    { "argv", sec_argv, F2KT_ALWAYS },
    { "shellextra", sec_shellextra, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    shell32_mod = GetModuleHandleA("shell32.dll");
    if (shell32_mod == NULL) {
        shell32_mod = LoadLibraryA("shell32.dll");
    }
    daccept = (drag_accept_t)resolve("DragAcceptFiles");
    dq_a = (drag_query_a_t)resolve("DragQueryFileA");
    dq_w = (drag_query_w_t)resolve("DragQueryFileW");
    dq_point = (drag_query_point_t)resolve("DragQueryPoint");
    dfinish = (drag_finish_t)resolve("DragFinish");
    argvw = (argvw_t)resolve("CommandLineToArgvW");
    she_chdir = (she_chdir_ex_w_t)resolve("SheChangeDirExW");
    she_drive = (she_get_cur_drive_t)resolve("SheGetCurDrive");
    she_full = (she_full_path_w_t)resolve("SheFullPathW");
    init_scratch();
    return run_sections("dragdrop", sections, argc, argv);
}
