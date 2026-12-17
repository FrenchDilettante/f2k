/*
 * notify - shell32's tray notification and the small shell extras:
 * Shell_NotifyIconA/W (NIM_ADD/MODIFY/DELETE), SHAddToRecentDocs, and
 * ShellAboutA/W (F2K's one stubbed shell32 export).
 *
 * shell32.dll is loaded with LoadLibraryA first (a fresh console process does
 * not have it loaded), then every shell32 export is resolved through GetProcAddress: a missing one
 * prints "<Name>: absent" and its section goes on without it.
 *
 * The fixture creates its own hidden window for the notification calls and
 * its own SCRATCH\KID.EXE for the recent-docs call. No handle, window,
 * icon or absolute path is printed; the Recent folder is observed only as
 * the count of .lnk files in it before and after.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   add-mod-del  Shell_NotifyIconA/W NIM_ADD, NIM_MODIFY and NIM_DELETE of
 *                one id against whatever tray exists (the return and error;
 *                with no shell the ruled behavior is the capture's to pin),
 *                a second NIM_DELETE, and a zero cbSize refused
 *   recent       SHAddToRecentDocs(SHARD_PATHA) of the fixture's KID.EXE,
 *                then of a nonexistent path: the Recent folder's .lnk count
 *                before and after each
 *   about        interactive (named-only): ShellAboutA/W show a modal About
 *                box, so the capture script cannot take this section; its
 *                block goes in overrides.txt, taken by hand
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat notify):
 *   cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% notify.c user32.lib
 */

#include "../common/f2kt.h"

/* shellapi.h / shlobj.h constants, named with a trailing underscore so
 * neither the MSVC 6 headers nor the host syntax check's stub can clash. */
#define NIM_ADD_ 0x00000000UL
#define NIM_MODIFY_ 0x00000001UL
#define NIM_DELETE_ 0x00000002UL
#define NIF_MESSAGE_ 0x00000001U
#define NIF_ICON_ 0x00000002U
#define NIF_TIP_ 0x00000004U
#define WM_USER_ 0x0400
#define SHARD_PATHA_ 0x00000002U
#define CSIDL_RECENT_ 0x0008

/* NOTIFYICONDATAA/W's Windows 2000 layout (szTip is 64 units). */
typedef struct {
    DWORD cbSize;
    HWND hWnd;
    UINT uID;
    UINT uFlags;
    UINT uCallbackMessage;
    HICON hIcon;
    char szTip[64];
} nid_a_t;

typedef struct {
    DWORD cbSize;
    HWND hWnd;
    UINT uID;
    UINT uFlags;
    UINT uCallbackMessage;
    HICON hIcon;
    WCHAR szTip[64];
} nid_w_t;

typedef BOOL (WINAPI *notify_icon_a_t)(DWORD, nid_a_t *);
typedef BOOL (WINAPI *notify_icon_w_t)(DWORD, nid_w_t *);
typedef void (WINAPI *add_recent_t)(UINT, LPCVOID);
typedef int (WINAPI *shell_about_a_t)(HWND, LPCSTR, LPCSTR, HICON);
typedef int (WINAPI *shell_about_w_t)(HWND, LPCWSTR, LPCWSTR, HICON);
typedef BOOL (WINAPI *shgetsfpath_a_t)(HWND, LPSTR, int, BOOL);

static notify_icon_a_t nim_a;
static notify_icon_w_t nim_w;
static add_recent_t add_recent;
static shell_about_a_t about_a;
static shell_about_w_t about_w;
static shgetsfpath_a_t sfp_a;

static char base[MAX_PATH];
static char kid[MAX_PATH];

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

static void init_scratch(void)
{
    char own[MAX_PATH];
    char *p;

    GetModuleFileNameA(NULL, own, sizeof own);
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
    CopyFileA(own, kid, FALSE);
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
    wc.lpszClassName = "F2KNotify";
    RegisterClassA(&wc);
    h = CreateWindowExA(0, "F2KNotify", "f2k", WS_POPUP, 0, 0, 0, 0, NULL, NULL, GetModuleHandleA(NULL), NULL);
    return h;
}

/* --- add-mod-del ---------------------------------------------------- */

static void sec_add_mod_del(void)
{
    nid_a_t nd;
    nid_w_t ndw;
    HWND w;
    BOOL r;

    if (nim_a == NULL || nim_w == NULL) {
        return;
    }
    w = make_window();
    line("window: %s", yesno(w != NULL));

    ZeroMemory(&nd, sizeof nd);
    nd.cbSize = sizeof nd;
    nd.hWnd = w;
    nd.uID = 1;
    nd.uFlags = NIF_MESSAGE_ | NIF_TIP_;
    nd.uCallbackMessage = WM_USER_ + 42;
    strcpy(nd.szTip, "f2k notify");
    arm();
    r = nim_a(NIM_ADD_, &nd);
    line("Shell_NotifyIconA NIM_ADD: ret=%s err=%s", yesno(r), leif(!r));

    arm();
    r = nim_a(NIM_MODIFY_, &nd);
    line("Shell_NotifyIconA NIM_MODIFY: ret=%s err=%s", yesno(r), leif(!r));

    arm();
    r = nim_a(NIM_DELETE_, &nd);
    line("Shell_NotifyIconA NIM_DELETE: ret=%s err=%s", yesno(r), leif(!r));

    arm();
    r = nim_a(NIM_DELETE_, &nd);
    line("Shell_NotifyIconA NIM_DELETE again: ret=%s err=%s", yesno(r), leif(!r));

    nd.cbSize = 0;
    arm();
    r = nim_a(NIM_ADD_, &nd);
    line("Shell_NotifyIconA cbSize=0 NIM_ADD: ret=%s err=%s", yesno(r), leif(!r));

    ZeroMemory(&ndw, sizeof ndw);
    ndw.cbSize = sizeof ndw;
    ndw.hWnd = w;
    ndw.uID = 2;
    ndw.uFlags = NIF_MESSAGE_ | NIF_TIP_;
    ndw.uCallbackMessage = WM_USER_ + 43;
    {
        static const WCHAR tip[] = L"f2k notify w";
        int i;

        for (i = 0; tip[i] != 0; i++) {
            ndw.szTip[i] = tip[i];
        }
        ndw.szTip[i] = 0;
    }
    arm();
    r = nim_w(NIM_ADD_, &ndw);
    line("Shell_NotifyIconW NIM_ADD: ret=%s err=%s", yesno(r), leif(!r));
    arm();
    r = nim_w(NIM_DELETE_, &ndw);
    line("Shell_NotifyIconW NIM_DELETE: ret=%s err=%s", yesno(r), leif(!r));
}

/* --- recent --------------------------------------------------------- */

/* The number of .lnk files in the Recent folder. */
static long recent_count(void)
{
    char path[MAX_PATH];
    char mask[MAX_PATH];
    WIN32_FIND_DATAA fd;
    HANDLE f;
    long n = 0;

    if (sfp_a == NULL) {
        return -1;
    }
    path[0] = 0;
    if (!sfp_a(NULL, path, CSIDL_RECENT_, FALSE)) {
        return -1;
    }
    strcpy(mask, path);
    strcat(mask, "\\*.lnk");
    f = FindFirstFileA(mask, &fd);
    if (f == INVALID_HANDLE_VALUE) {
        return 0;
    }
    n = 1;
    while (FindNextFileA(f, &fd)) {
        n++;
    }
    FindClose(f);
    return n;
}

static void sec_recent(void)
{
    char bogus[MAX_PATH];
    long before, after;

    if (add_recent == NULL) {
        return;
    }
    strcpy(bogus, base);
    strcat(bogus, "NOPE.ZZZ");

    before = recent_count();
    add_recent(SHARD_PATHA_, kid);
    after = recent_count();
    line("SHAddToRecentDocs KID.EXE: recent count %ld -> %ld", before, after);

    before = after;
    add_recent(SHARD_PATHA_, bogus);
    after = recent_count();
    line("SHAddToRecentDocs nonexistent: recent count %ld -> %ld", before, after);
}

/* --- about ---------------------------------------------------------- */

static void sec_about(void)
{
    HWND w;
    int r;

    if (about_a == NULL || about_w == NULL) {
        return;
    }
    w = make_window();
    /* Modal: blocks until the box is dismissed - hence interactive. */
    r = about_a(w, "F2K notify fixture", "extra text", NULL);
    line("ShellAboutA: ret=%d", r);
    r = about_w(w, L"F2K notify fixture", L"extra text", NULL);
    line("ShellAboutW: ret=%d", r);
}

static const section_t sections[] = {
    { "add-mod-del", sec_add_mod_del, F2KT_ALWAYS },
    { "recent", sec_recent, F2KT_ALWAYS },
    { "about", sec_about, F2KT_INTERACTIVE },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    shell32_mod = GetModuleHandleA("shell32.dll");
    if (shell32_mod == NULL) {
        shell32_mod = LoadLibraryA("shell32.dll");
    }
    nim_a = (notify_icon_a_t)resolve("Shell_NotifyIconA");
    nim_w = (notify_icon_w_t)resolve("Shell_NotifyIconW");
    add_recent = (add_recent_t)resolve("SHAddToRecentDocs");
    about_a = (shell_about_a_t)resolve("ShellAboutA");
    about_w = (shell_about_w_t)resolve("ShellAboutW");
    sfp_a = (shgetsfpath_a_t)resolve("SHGetSpecialFolderPathA");
    init_scratch();
    return run_sections("notify", sections, argc, argv);
}
