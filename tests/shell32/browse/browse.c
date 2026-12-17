/*
 * browse - shell32's folder-browse and icon-extraction entry points the
 * decompiled binaries import: SHBrowseForFolderA/W (regedit) and
 * ExtractIconA/W, ExtractIconExA/W, ExtractAssociatedIconW (mspaint).
 *
 * Only the non-UI contract is pinned: SHBrowseForFolder with a NULL
 * BROWSEINFO faults on Windows 2000 (it dereferences the pointer) - the
 * probe is wrapped in SEH and the fault's code is the pinned result (a real
 * BROWSEINFO would show the folder view, milestone 12's UI). Icon
 * extraction runs on the fixture's own
 * SCRATCH\KID.EXE; icon contents and indices are machine-dependent, so only
 * whether an icon came back and the extracted count print.
 *
 * shell32.dll is loaded with LoadLibraryA first (a fresh console process does
 * not have it loaded), then every shell32 export is resolved through GetProcAddress: a missing one
 * prints "<Name>: absent" and its section goes on without it.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   browse   SHBrowseForFolderA/W with a NULL BROWSEINFO: the fault's code
 *   extract  ExtractIconA/W and ExtractIconExA/W on KID.EXE (icon back,
 *            count), ExtractIconExW on a nonexistent file (0), and
 *            ExtractAssociatedIconW on KID.EXE
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat browse):
 *   cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% browse.c
 */

#include "../common/f2kt.h"

/* BROWSEINFOA/W's layout, declared here so no SDK shlobj header is needed. */
typedef struct {
    HWND hwndOwner;
    void *pidlRoot;
    LPSTR pszDisplayName;
    LPCSTR lpszTitle;
    UINT ulFlags;
    void *lpfn;
    LPARAM lParam;
    int iImage;
} browseinfo_a_t;

typedef struct {
    HWND hwndOwner;
    void *pidlRoot;
    LPWSTR pszDisplayName;
    LPCWSTR lpszTitle;
    UINT ulFlags;
    void *lpfn;
    LPARAM lParam;
    int iImage;
} browseinfo_w_t;

typedef void *(WINAPI *browse_a_t)(browseinfo_a_t *);
typedef void *(WINAPI *browse_w_t)(browseinfo_w_t *);
typedef HICON (WINAPI *extract_icon_a_t)(HINSTANCE, LPCSTR, UINT);
typedef HICON (WINAPI *extract_icon_w_t)(HINSTANCE, LPCWSTR, UINT);
typedef UINT (WINAPI *extract_icon_ex_a_t)(LPCSTR, UINT, HICON *, HICON *, UINT);
typedef UINT (WINAPI *extract_icon_ex_w_t)(LPCWSTR, UINT, HICON *, HICON *, UINT);
typedef HICON (WINAPI *extract_assoc_w_t)(HINSTANCE, LPWSTR, WORD *);

static browse_a_t browse_a;
static browse_w_t browse_w;
static extract_icon_a_t ex_icon_a;
static extract_icon_w_t ex_icon_w;
static extract_icon_ex_a_t ex_icon_ex_a;
static extract_icon_ex_w_t ex_icon_ex_w;
static extract_assoc_w_t ex_assoc_w;

static char base[MAX_PATH];
static WCHAR wbase[MAX_PATH];
static char kid[MAX_PATH];
static WCHAR wkid[MAX_PATH];
static char nope[MAX_PATH];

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
    wat(base, wbase);
    strcpy(kid, base);
    strcat(kid, "KID.EXE");
    CopyFileA(own, kid, FALSE);
    wat(kid, wkid);
    strcpy(nope, base);
    strcat(nope, "NOPE.EXE");
}

/* --- browse --------------------------------------------------------- */

static void sec_browse(void)
{
    void *r;
    DWORD fault;

    if (browse_a == NULL || browse_w == NULL) {
        return;
    }
    /* A NULL BROWSEINFO is outside the contract: Windows 2000's
     * SHBrowseForFolder dereferences it and faults. Pin the fault's code
     * instead of crashing the process: wrap the probe in SEH. */
    r = NULL;
    fault = 0;
    __try {
        r = browse_a(NULL);
    }
    __except (fault = GetExceptionCode(), EXCEPTION_EXECUTE_HANDLER) {
        /* the fault code is in `fault` */
    }
    line("SHBrowseForFolderA NULL: fault=0x%08lX ret null=%s", fault, yesno(r == NULL));

    r = NULL;
    fault = 0;
    __try {
        r = browse_w(NULL);
    }
    __except (fault = GetExceptionCode(), EXCEPTION_EXECUTE_HANDLER) {
        /* the fault code is in `fault` */
    }
    line("SHBrowseForFolderW NULL: fault=0x%08lX ret null=%s", fault, yesno(r == NULL));
}

/* --- extract -------------------------------------------------------- */

static void sec_extract(void)
{
    HINSTANCE h;
    HICON icon, large, small;
    WORD idx;
    UINT n;

    if (ex_icon_a == NULL || ex_icon_w == NULL || ex_icon_ex_a == NULL
        || ex_icon_ex_w == NULL || ex_assoc_w == NULL) {
        return;
    }
    h = GetModuleHandleA(NULL);

    arm();
    icon = ex_icon_a(h, kid, 0);
    line("ExtractIconA KID.EXE 0: icon=%s err=%s", yesno(icon != NULL), leif(icon == NULL));

    arm();
    icon = ex_icon_w(h, wkid, 0);
    line("ExtractIconW KID.EXE 0: icon=%s err=%s", yesno(icon != NULL), leif(icon == NULL));

    large = NULL;
    small = NULL;
    arm();
    n = ex_icon_ex_a(kid, 0, &large, &small, 1);
    line("ExtractIconExA KID.EXE 0: count=%u large=%s small=%s err=%s",
         n, yesno(large != NULL), yesno(small != NULL), leif(n == 0));

    large = NULL;
    small = NULL;
    arm();
    n = ex_icon_ex_w(wkid, 0, &large, &small, 1);
    line("ExtractIconExW KID.EXE 0: count=%u large=%s small=%s err=%s",
         n, yesno(large != NULL), yesno(small != NULL), leif(n == 0));

    {
        WCHAR wnope[MAX_PATH];

        wat(nope, wnope);
        arm();
        n = ex_icon_ex_w(wnope, 0, &large, &small, 1);
        line("ExtractIconExW nonexistent: count=%u err=%s", n, leif(n == 0));
    }

    idx = 0xFFFF;
    arm();
    icon = ex_assoc_w(h, wkid, &idx);
    line("ExtractAssociatedIconW KID.EXE: icon=%s idx set=%s err=%s",
         yesno(icon != NULL), yesno(idx != 0xFFFF), leif(icon == NULL));
}

static const section_t sections[] = {
    { "browse", sec_browse, F2KT_ALWAYS },
    { "extract", sec_extract, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    shell32_mod = GetModuleHandleA("shell32.dll");
    if (shell32_mod == NULL) {
        shell32_mod = LoadLibraryA("shell32.dll");
    }
    browse_a = (browse_a_t)resolve("SHBrowseForFolderA");
    browse_w = (browse_w_t)resolve("SHBrowseForFolderW");
    ex_icon_a = (extract_icon_a_t)resolve("ExtractIconA");
    ex_icon_w = (extract_icon_w_t)resolve("ExtractIconW");
    ex_icon_ex_a = (extract_icon_ex_a_t)resolve("ExtractIconExA");
    ex_icon_ex_w = (extract_icon_ex_w_t)resolve("ExtractIconExW");
    ex_assoc_w = (extract_assoc_w_t)resolve("ExtractAssociatedIconW");
    init_scratch();
    return run_sections("browse", sections, argc, argv);
}
