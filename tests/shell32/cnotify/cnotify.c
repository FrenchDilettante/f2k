/*
 * cnotify - shell32's change-notification and settings ordinal support
 * (plan S4, the records comdlg32/taskmgr/msgina import): SHChangeNotifyRegister
 * (#2) and SHChangeNotifyDeregister (#4) with SHChangeNotification_Lock/Unlock
 * (#644/#645), SHGetSetSettings (#68), Shell_GetImageLists (#71), SHRestricted
 * (#100), ReadCabinetState (#654), and LinkWindow_RegisterClass (#258, msgina).
 *
 * shell32.dll is loaded with LoadLibraryA first (a fresh console process does
 * not have it loaded), then every shell32 export is resolved through GetProcAddress - by ordinal for
 * the NONAME ones: a missing one prints "#N: absent" and its section goes on
 * without it.
 *
 * The fixture creates its own hidden window for the registration. No
 * handle, PIDL pointer or policy value beyond a 0/1 verdict is printed.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   register      SHChangeNotifyRegister of one desktop-PIDL entry against
 *                 the fixture's own window (an id back or 0), then
 *                 SHChangeNotification_Lock/Unlock of that id and
 *                 SHChangeNotifyDeregister
 *   settings      SHGetSetSettings' first flag bit, Shell_GetImageLists' two
 *                 image lists, SHRestricted of REST_NONE and REST_NORUN,
 *                 ReadCabinetState into a zeroed buffer
 *   linkwindow    LinkWindow_RegisterClass, twice
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat cnotify):
 *   cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% cnotify.c user32.lib
 */

#include "../common/f2kt.h"

/* Constants, named with a trailing underscore so neither the MSVC 6 headers
 * nor the host syntax check's stub can clash with them. */
#define SHCNE_ALLEVENTS_ 0x7FFFFFFFL
#define WM_USER_ 0x0400
#define CSIDL_DESKTOP_ 0x0000
#define SSF_SHOWALLOBJECTS_ 0x00000001UL
#define REST_NONE_ 0
#define REST_NORUN_ 1
#define S_OK_ 0UL

typedef struct {
    unsigned short cb;
    unsigned char abID[1];
} shitemid_t;

typedef struct {
    shitemid_t mkid;
} itemidlist_t;

typedef itemidlist_t *lpitemidlist_t;

/* SHChangeNotifyEntry's layout: a PIDL plus a 4-byte event mask. */
typedef struct {
    void *pidl;
    long lEvent;
} shcn_entry_t;

typedef ULONG (WINAPI *cn_register_t)(HWND, int, LONG, UINT, int, shcn_entry_t *);
typedef BOOL (WINAPI *cn_deregister_t)(ULONG);
typedef void *(WINAPI *cn_lock_t)(HANDLE, DWORD, lpitemidlist_t **, LONG *);
typedef BOOL (WINAPI *cn_unlock_t)(void *);
typedef void (WINAPI *get_settings_t)(void *, DWORD);
typedef BOOL (WINAPI *get_image_lists_t)(void **, void **);
typedef DWORD (WINAPI *restricted_t)(DWORD);
typedef BOOL (WINAPI *read_cabinet_t)(void *, int);
typedef BOOL (WINAPI *linkwindow_t)(void);
typedef long (WINAPI *shgetsfloc_t)(HWND, int, lpitemidlist_t *);
typedef void (WINAPI *ilfree_t)(lpitemidlist_t);

static cn_register_t cn_register;
static cn_deregister_t cn_deregister;
static cn_lock_t cn_lock;
static cn_unlock_t cn_unlock;
static get_settings_t get_settings;
static get_image_lists_t get_image_lists;
static restricted_t restricted;
static read_cabinet_t read_cabinet;
static linkwindow_t linkwindow;
static shgetsfloc_t sfloc;
static ilfree_t il_free;

/* shell32's export, by name or by ordinal ("#2"), or NULL (absent). */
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

/* shell32's ordinal-only export (the "#N" records): an ordinal is passed
 * to GetProcAddress as MAKEINTRESOURCEA(ord), never as the string "#N" - the
 * "#N" form is only the harness's pin format, not a runtime name. */
static FARPROC resolve_ord(int ord)
{
    FARPROC p = GetProcAddress(shell32_mod, MAKEINTRESOURCEA(ord));

    if (p == NULL) {
        line("#%d: absent", ord);
    }
    return p;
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
    wc.lpszClassName = "F2KChangeNot";
    RegisterClassA(&wc);
    h = CreateWindowExA(0, "F2KChangeNot", "f2k", WS_POPUP, 0, 0, 0, 0, NULL, NULL, GetModuleHandleA(NULL), NULL);
    return h;
}

/* --- register ------------------------------------------------------- */

static void sec_register(void)
{
    HWND w;
    lpitemidlist_t pidl;
    shcn_entry_t entry;
    ULONG id;
    void *lock;
    lpitemidlist_t *ppidl;
    LONG event;
    BOOL r;
    long hr;

    if (cn_register == NULL || cn_deregister == NULL || cn_lock == NULL || cn_unlock == NULL
        || sfloc == NULL || il_free == NULL) {
        return;
    }
    w = make_window();
    line("window: %s", yesno(w != NULL));

    pidl = NULL;
    arm();
    hr = sfloc(NULL, CSIDL_DESKTOP_, &pidl);
    line("SHGetSpecialFolderLocation DESKTOP: hr=0x%08lX pidl=%s err=%s",
         (unsigned long)hr, yesno(pidl != NULL), leif(hr != S_OK_));

    entry.pidl = pidl;
    entry.lEvent = SHCNE_ALLEVENTS_;
    arm();
    id = cn_register(w, 0, SHCNE_ALLEVENTS_, WM_USER_ + 7, 1, &entry);
    line("SHChangeNotifyRegister one entry: id nonzero=%s err=%s", yesno(id != 0), leif(id == 0));

    if (id != 0) {
        ppidl = NULL;
        event = 0;
        arm();
        lock = cn_lock((HANDLE)(unsigned long)id, GetCurrentProcessId(), &ppidl, &event);
        line("SHChangeNotification_Lock: lock=%s err=%s", yesno(lock != NULL), leif(lock == NULL));
        if (lock != NULL) {
            arm();
            r = cn_unlock(lock);
            line("SHChangeNotification_Unlock: ret=%s err=%s", yesno(r), leif(!r));
        }
        arm();
        r = cn_deregister(id);
        line("SHChangeNotifyDeregister: ret=%s err=%s", yesno(r), leif(!r));
    } else {
        line("SHChangeNotification_Lock/Unlock/Deregister: skipped, no id");
    }
    if (pidl != NULL) {
        il_free(pidl);
    }
}

/* --- settings ------------------------------------------------------- */

static void sec_settings(void)
{
    DWORD buf[64];
    void *large, *small;
    DWORD r0, r1;
    char cab[512];
    BOOL r;

    if (get_settings == NULL || get_image_lists == NULL || restricted == NULL || read_cabinet == NULL) {
        return;
    }
    ZeroMemory(buf, sizeof buf);
    arm();
    get_settings(buf, SSF_SHOWALLOBJECTS_);
    line("SHGetSetSettings SSF_SHOWALLOBJECTS: showAll bit=%lu err=%s", buf[0] & 1, leif(0));

    large = NULL;
    small = NULL;
    arm();
    r = get_image_lists(&large, &small);
    line("Shell_GetImageLists: ret=%s large=%s small=%s err=%s",
         yesno(r), yesno(large != NULL), yesno(small != NULL), leif(!r));

    arm();
    r0 = restricted(REST_NONE_);
    line("SHRestricted REST_NONE: %lu err=%s", r0, leif(0));
    arm();
    r1 = restricted(REST_NORUN_);
    line("SHRestricted REST_NORUN: %lu err=%s", r1, leif(0));

    ZeroMemory(cab, sizeof cab);
    arm();
    r = read_cabinet(cab, sizeof cab);
    line("ReadCabinetState 512: ret=%s err=%s", yesno(r), leif(!r));
}

/* --- linkwindow ----------------------------------------------------- */

static void sec_linkwindow(void)
{
    BOOL r;

    if (linkwindow == NULL) {
        return;
    }
    arm();
    r = linkwindow();
    line("LinkWindow_RegisterClass: ret=%s err=%s", yesno(r), leif(!r));
    arm();
    r = linkwindow();
    line("LinkWindow_RegisterClass again: ret=%s err=%s", yesno(r), leif(!r));
}

static const section_t sections[] = {
    { "register", sec_register, F2KT_ALWAYS },
    { "settings", sec_settings, F2KT_ALWAYS },
    { "linkwindow", sec_linkwindow, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    shell32_mod = GetModuleHandleA("shell32.dll");
    if (shell32_mod == NULL) {
        shell32_mod = LoadLibraryA("shell32.dll");
    }
    cn_register = (cn_register_t)resolve_ord(2);
    cn_deregister = (cn_deregister_t)resolve_ord(4);
    cn_lock = (cn_lock_t)resolve_ord(644);
    cn_unlock = (cn_unlock_t)resolve_ord(645);
    get_settings = (get_settings_t)resolve_ord(68);
    get_image_lists = (get_image_lists_t)resolve_ord(71);
    restricted = (restricted_t)resolve_ord(100);
    read_cabinet = (read_cabinet_t)resolve_ord(654);
    linkwindow = (linkwindow_t)resolve_ord(258);
    sfloc = (shgetsfloc_t)resolve("SHGetSpecialFolderLocation");
    il_free = (ilfree_t)resolve_ord(155);
    return run_sections("cnotify", sections, argc, argv);
}
