/*
 * pidl - shell32's item-id-list path: SHGetFileInfoA/W, SHGetPathFromIDListA/W,
 * the special-folder getters (SHGetSpecialFolderPathA/W, SHGetSpecialFolderLocation,
 * SHGetFolderLocation, SHGetDesktopFolder) and the IL and SH ordinal helpers
 * the real binaries import (catalogued in F2K's shell32 spec as #N records).
 *
 * shell32.dll is loaded with LoadLibraryA first (a fresh console process does
 * not have it loaded), then every shell32 export is resolved through GetProcAddress - by name, or by
 * ordinal for the NONAME ones ("#18" and friends): a missing one prints
 * "<Name>: absent" and its section goes on without it.
 *
 * The fixture creates its own state in a SCRATCH directory beside itself
 * (KID.EXE, a copy of this program). No absolute path, handle, PIDL pointer,
 * icon index or resolved CSIDL path is printed: paths print as their leaf or
 * a rooted yes/no, icon indices as verdicts, PIDL sizes as numbers.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   fileinfo  SHGetFileInfoA/W on KID.EXE and a text file: display name,
 *             type name, icon handle, SHGFI_EXETYPE (the low/high words),
 *             SHGFI_PIDL on a real and a fabricated PIDL, a bogus path's 0,
 *             and the A-thunk quirk: iIcon/dwAttributes the caller pre-seeds
 *             come back unchanged when not queried, overwritten when they are
 *   path      SHGetPathFromIDListA/W round-trips (from ILCreateFromPathW and
 *             SHILCreateFromPath), a NULL and a garbage PIDL refused
 *   special   SHGetSpecialFolderPathA/W for desktop, personal, recent, appdata,
 *             windows and system (with and without DONT_VERIFY), a bogus CSIDL,
 *             SHGetSpecialFolderLocation / SHGetFolderLocation (S_OK and a
 *             path back from the PIDL, a bogus CSIDL's HRESULT),
 *             SHGetDesktopFolder (S_OK, non-NULL, released)
 *   idlist    the IL walkers over a fabricated two-item PIDL (ILGetSize,
 *             ILGetNext, ILClone, ILCloneFirst, ILIsEqual, ILFindChild,
 *             ILCombine, ILFindLastID, ILRemoveLastID, ILFree) and
 *             SHILCreateFromPath / ILCreateFromPathW on KID.EXE, SHFree on
 *             an ILClone (they share the shell allocator)
 *   imageindex  SHMapPIDLToSystemImageListIndex and SHCloneSpecialIDList:
 *             shape only (icon indices are machine- and shell-dependent)
 *   util      the small ordinal utilities: IsLFNDriveW, PathGetExtension,
 *             SHValidateUNC, PathIsTemporaryW, StrRetToStrN
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat pidl):
 *   cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% pidl.c
 */

#include "../common/f2kt.h"

/* shellapi.h / shlobj.h constants, named with a trailing underscore so
 * neither the MSVC 6 headers nor the host syntax check's stub can clash. */
#define SHGFI_SMALLICON_ 0x00000001U
#define SHGFI_OPENICON_ 0x00000002U
#define SHGFI_PIDL_ 0x00000008U
#define SHGFI_USEFILEATTRIBUTES_ 0x00000010U
#define SHGFI_ICON_ 0x00000100U
#define SHGFI_DISPLAYNAME_ 0x00000200U
#define SHGFI_TYPENAME_ 0x00000400U
#define SHGFI_ATTRIBUTES_ 0x00000800U
#define SHGFI_EXETYPE_ 0x00001000U
#define SHGFI_SYSICONINDEX_ 0x00004000U
#define SHGFI_ATTR_SPECIFIED_ 0x00020000U
#define CSIDL_DESKTOP_ 0x0000
#define CSIDL_PERSONAL_ 0x0005
#define CSIDL_RECENT_ 0x0008
#define CSIDL_DESKTOPDIRECTORY_ 0x0010
#define CSIDL_APPDATA_ 0x001A
#define CSIDL_WINDOWS_ 0x0024
#define CSIDL_SYSTEM_ 0x0025
#define CSIDL_FLAG_DONT_VERIFY_ 0x4000
#define CSIDL_FLAG_CREATE_ 0x8000
#define STRRET_CSTR_ 2
#define S_OK_ 0UL
#define E_INVALIDARG_ 0x80070057UL
#define FILE_ATTRIBUTE_NORMAL_ 0x00000080UL

/* SHFILEINFOA/W's layout (hIcon, iIcon, dwAttributes, then the names). */
typedef struct {
    HICON hIcon;
    int iIcon;
    DWORD dwAttributes;
    char szDisplayName[260];
    char szTypeName[80];
} shfi_a_t;

typedef struct {
    HICON hIcon;
    int iIcon;
    DWORD dwAttributes;
    WCHAR szDisplayName[260];
    WCHAR szTypeName[80];
} shfi_w_t;

/* A PIDL is a list of 2-byte-sized SHITEMIDs ending at size 0. */
typedef struct {
    unsigned short cb;
    unsigned char abID[1];
} shitemid_t;

typedef struct {
    shitemid_t mkid;
} itemidlist_t;

typedef const itemidlist_t *lpcitemidlist_t;
typedef itemidlist_t *lpitemidlist_t;

/* STRRET, the fabricated-STRRET case only. */
typedef struct {
    UINT uType;
    union {
        LPWSTR pOleStr;
        UINT uOffset;
        char cStr[260];
    } u;
} strret_t;

/* IShellFolder's first vtable slots, enough to Release. */
typedef struct ishellfolder_s {
    void **lpVtbl;
} ishellfolder_t;

typedef struct {
    void *QueryInterface;
    void *AddRef;
    ULONG (*Release)(ishellfolder_t *);
} ishellfolder_vtbl_t;

typedef unsigned long (WINAPI *shgetfileinfo_a_t)(LPCSTR, DWORD, shfi_a_t *, UINT, UINT);
typedef unsigned long (WINAPI *shgetfileinfo_w_t)(LPCWSTR, DWORD, shfi_w_t *, UINT, UINT);
typedef BOOL (WINAPI *shgetpath_a_t)(lpcitemidlist_t, LPSTR);
typedef BOOL (WINAPI *shgetpath_w_t)(lpcitemidlist_t, LPWSTR);
typedef BOOL (WINAPI *shgetsfpath_a_t)(HWND, LPSTR, int, BOOL);
typedef BOOL (WINAPI *shgetsfpath_w_t)(HWND, LPWSTR, int, BOOL);
typedef long (WINAPI *shgetsfloc_t)(HWND, int, lpitemidlist_t *);
typedef long (WINAPI *shgetfloc_t)(HWND, int, HANDLE, DWORD, lpitemidlist_t *);
typedef long (WINAPI *shgetdeskfldr_t)(ishellfolder_t **);
typedef UINT (WINAPI *ilgetsize_t)(lpcitemidlist_t);
typedef lpitemidlist_t (WINAPI *ilgetnext_t)(lpcitemidlist_t);
typedef lpitemidlist_t (WINAPI *ilclone_t)(lpcitemidlist_t);
typedef BOOL (WINAPI *ilisempty_t)(lpcitemidlist_t);
typedef BOOL (WINAPI *ilisequal_t)(lpcitemidlist_t, lpcitemidlist_t);
typedef lpitemidlist_t (WINAPI *ilfindchild_t)(lpcitemidlist_t, lpcitemidlist_t);
typedef lpitemidlist_t (WINAPI *ilcombine_t)(lpcitemidlist_t, lpcitemidlist_t);
typedef lpcitemidlist_t (WINAPI *ilfindlastid_t)(lpcitemidlist_t);
typedef BOOL (WINAPI *ilremovelastid_t)(lpitemidlist_t);
typedef void (WINAPI *ilfree_t)(lpitemidlist_t);
typedef void (WINAPI *shfree_t)(void *);
typedef long (WINAPI *shilcreatefrompath_t)(LPCSTR, lpitemidlist_t *, DWORD *);
typedef lpitemidlist_t (WINAPI *ilcreatefrompathw_t)(LPCWSTR);
typedef lpitemidlist_t (WINAPI *shclonespecialidlist_t)(HWND, int, BOOL);
typedef int (WINAPI *shmappid_t)(ishellfolder_t *, lpcitemidlist_t, int *);
typedef BOOL (WINAPI *islfndrivew_t)(LPCWSTR);
typedef LPCSTR (WINAPI *pathgetext_t)(LPCSTR, LPSTR, int);
typedef BOOL (WINAPI *shvalidateunc_t)(HWND, LPSTR, UINT);
typedef BOOL (WINAPI *pathistemporaryw_t)(LPCWSTR);
typedef BOOL (WINAPI *strrettostrn_t)(LPSTR, UINT, strret_t *, lpcitemidlist_t);

static shgetfileinfo_a_t gfi_a;
static shgetfileinfo_w_t gfi_w;
static shgetpath_a_t gp_a;
static shgetpath_w_t gp_w;
static shgetsfpath_a_t sfp_a;
static shgetsfpath_w_t sfp_w;
static shgetsfloc_t sfloc;
static shgetfloc_t floc;
static shgetdeskfldr_t deskfldr;
static ilgetsize_t il_size;
static ilgetnext_t il_next;
static ilclone_t il_clone, il_clone_first;
static ilisequal_t il_equal;
static ilfindchild_t il_find_child;
static ilcombine_t il_combine;
static ilfindlastid_t il_find_last;
static ilremovelastid_t il_remove_last;
static ilfree_t il_free;
static shfree_t sh_free;
static shilcreatefrompath_t shil_create;
static ilcreatefrompathw_t il_create_w;
static shclonespecialidlist_t clone_special;
static shmappid_t map_pidl;
static islfndrivew_t is_lfn_w;
static pathgetext_t path_ext;
static shvalidateunc_t validate_unc;
static pathistemporaryw_t is_temp_w;
static strrettostrn_t strret_str;

/* The fixture's SCRATCH directory (with trailing backslash) and KID.EXE. */
static char base[MAX_PATH];
static WCHAR wbase[MAX_PATH];
static char kid[MAX_PATH];
static WCHAR wkid[MAX_PATH];

/* shell32's export, by name or by ordinal ("#18"), or NULL (absent). */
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

/* Whether `path` is rooted (a drive letter and a backslash), as a verdict. */
static const char *rooted(const char *path)
{
    if (path[0] != 0 && path[1] == ':' && path[2] == '\\') {
        return "yes";
    }
    return "no";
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
    char own[MAX_PATH];
    char *p;
    char note[MAX_PATH];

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

    strcpy(note, base);
    strcat(note, "NOTE.TXT");
    write_file(note, "a note\r\n");
}

/* A fabricated two-item PIDL: item1 cb=6 abID={1,2,3,4}, item2 cb=4
 * abID={5,6}, terminator cb=0; ILGetSize is 12. */
static unsigned char pidl_buf[16];

static lpcitemidlist_t make_pidl(void)
{
    pidl_buf[0] = 6; pidl_buf[1] = 0;
    pidl_buf[2] = 1; pidl_buf[3] = 2; pidl_buf[4] = 3; pidl_buf[5] = 4;
    pidl_buf[6] = 4; pidl_buf[7] = 0;
    pidl_buf[8] = 5; pidl_buf[9] = 6;
    pidl_buf[10] = 0; pidl_buf[11] = 0;
    return (lpcitemidlist_t)pidl_buf;
}

/* --- fileinfo ------------------------------------------------------- */

static void sec_fileinfo(void)
{
    shfi_a_t sfi;
    shfi_w_t sfiw;
    unsigned long r;
    char lf[64];
    char note[MAX_PATH];

    if (gfi_a == NULL || gfi_w == NULL) {
        return;
    }
    strcpy(note, base);
    strcat(note, "NOTE.TXT");

    ZeroMemory(&sfi, sizeof sfi);
    arm();
    r = gfi_a(kid, 0, &sfi, sizeof sfi, SHGFI_DISPLAYNAME_);
    line("SHGetFileInfoA KID.EXE DISPLAYNAME: nonzero=%s leaf=%s err=%s",
         yesno(r != 0), leaf(sfi.szDisplayName, lf, sizeof lf), leif(r == 0));

    ZeroMemory(&sfi, sizeof sfi);
    arm();
    r = gfi_a(kid, 0, &sfi, sizeof sfi, SHGFI_TYPENAME_);
    line("SHGetFileInfoA KID.EXE TYPENAME: nonzero=%s typename nonempty=%s err=%s",
         yesno(r != 0), yesno(sfi.szTypeName[0] != 0), leif(r == 0));

    ZeroMemory(&sfi, sizeof sfi);
    arm();
    r = gfi_a(kid, 0, &sfi, sizeof sfi, SHGFI_ICON_ | SHGFI_SMALLICON_);
    line("SHGetFileInfoA KID.EXE ICON|SMALLICON: nonzero=%s hIcon=%s iIcon>=0=%s err=%s",
         yesno(r != 0), yesno(sfi.hIcon != NULL), yesno(sfi.iIcon >= 0), leif(r == 0));

    ZeroMemory(&sfi, sizeof sfi);
    arm();
    r = gfi_a(kid, 0, &sfi, sizeof sfi, SHGFI_EXETYPE_);
    line("SHGetFileInfoA KID.EXE EXETYPE: lo=0x%04lX hi=0x%04lX", r & 0xFFFF, (r >> 16) & 0xFFFF);

    ZeroMemory(&sfi, sizeof sfi);
    arm();
    r = gfi_a(note, 0, &sfi, sizeof sfi, SHGFI_EXETYPE_);
    line("SHGetFileInfoA NOTE.TXT EXETYPE: ret=0x%08lX", r);

    /* The A-thunk quirk: iIcon/dwAttributes the caller pre-seeds come back
     * unchanged when the flags do not query them. */
    ZeroMemory(&sfi, sizeof sfi);
    sfi.iIcon = 77;
    sfi.dwAttributes = 0xDEADBEEFUL;
    arm();
    r = gfi_a(kid, 0, &sfi, sizeof sfi, SHGFI_DISPLAYNAME_);
    line("SHGetFileInfoA pre-seeded, DISPLAYNAME only: nonzero=%s iIcon kept=%s dwAttributes kept=%s err=%s",
         yesno(r != 0), yesno(sfi.iIcon == 77), yesno(sfi.dwAttributes == 0xDEADBEEFUL), leif(r == 0));

    ZeroMemory(&sfi, sizeof sfi);
    sfi.iIcon = 77;
    sfi.dwAttributes = 0xDEADBEEFUL;
    arm();
    r = gfi_a(kid, FILE_ATTRIBUTE_NORMAL_, &sfi, sizeof sfi, SHGFI_SYSICONINDEX_ | SHGFI_ATTR_SPECIFIED_);
    line("SHGetFileInfoA pre-seeded, SYSICONINDEX: nonzero=%s iIcon changed=%s dwAttributes changed=%s err=%s",
         yesno(r != 0), yesno(sfi.iIcon != 77), yesno(sfi.dwAttributes != 0xDEADBEEFUL), leif(r == 0));

    /* SHGFI_PIDL reinterprets the path argument as a PIDL. */
    ZeroMemory(&sfiw, sizeof sfiw);
    arm();
    r = gfi_w((LPCWSTR)make_pidl(), 0, &sfiw, sizeof sfiw, SHGFI_PIDL_ | SHGFI_DISPLAYNAME_);
    line("SHGetFileInfoW fabricated PIDL DISPLAYNAME: nonzero=%s namelen=%d err=%s",
         yesno(r != 0), (int)wcslen(sfiw.szDisplayName), leif(r == 0));

    /* A bogus path fails: the return is 0. */
    ZeroMemory(&sfi, sizeof sfi);
    arm();
    r = gfi_a("\\\\bogus\\\\nope.zzz", 0, &sfi, sizeof sfi, SHGFI_DISPLAYNAME_);
    line("SHGetFileInfoA bogus path: ret=0x%lX err=%s", r, leif(r == 0));

    ZeroMemory(&sfiw, sizeof sfiw);
    arm();
    r = gfi_w(wkid, 0, &sfiw, sizeof sfiw, SHGFI_DISPLAYNAME_);
    line("SHGetFileInfoW KID.EXE DISPLAYNAME: nonzero=%s leaf=%s err=%s",
         yesno(r != 0), wleaf(sfiw.szDisplayName), leif(r == 0));
}

/* --- path ----------------------------------------------------------- */

static void sec_path(void)
{
    lpitemidlist_t pidl;
    char path[MAX_PATH];
    char lf[64];
    WCHAR wpath[MAX_PATH];
    BOOL r;
    long hr;
    DWORD attrs;

    if (gp_a == NULL || gp_w == NULL || il_create_w == NULL || shil_create == NULL || il_free == NULL) {
        return;
    }
    attrs = 0;
    arm();
    hr = shil_create(kid, &pidl, &attrs);
    line("SHILCreateFromPath KID.EXE: hr=0x%08lX pidl=%s err=%s",
         (unsigned long)hr, yesno(pidl != NULL), leif(hr != S_OK_));
    if (pidl != NULL) {
        path[0] = 0;
        arm();
        r = gp_a(pidl, path);
        line("SHGetPathFromIDListA round-trip: ret=%s rooted=%s leaf=%s err=%s",
             yesno(r), rooted(path), leaf(path, lf, sizeof lf), leif(!r));
        il_free(pidl);
    }

    arm();
    pidl = il_create_w(wkid);
    line("ILCreateFromPathW KID.EXE: pidl=%s err=%s", yesno(pidl != NULL), leif(pidl == NULL));
    if (pidl != NULL) {
        wpath[0] = 0;
        arm();
        r = gp_w(pidl, wpath);
        line("SHGetPathFromIDListW round-trip: ret=%s rooted=%s leaf=%s err=%s",
             yesno(r), wrooted(wpath), wleaf(wpath), leif(!r));
        il_free(pidl);
    }

    path[0] = 0;
    arm();
    r = gp_a(NULL, path);
    line("SHGetPathFromIDListA NULL pidl: ret=%s err=%s", yesno(r), leif(!r));
    arm();
    r = gp_a((lpcitemidlist_t)pidl_buf, path);
    line("SHGetPathFromIDListA fabricated pidl: ret=%s err=%s", yesno(r), leif(!r));
}

/* --- special -------------------------------------------------------- */

static void sec_special(void)
{
    static const int csidls[] = { CSIDL_DESKTOP_, CSIDL_PERSONAL_, CSIDL_RECENT_, CSIDL_DESKTOPDIRECTORY_, CSIDL_APPDATA_, CSIDL_WINDOWS_, CSIDL_SYSTEM_ };
    static const char *names[] = { "DESKTOP", "PERSONAL", "RECENT", "DESKTOPDIRECTORY", "APPDATA", "WINDOWS", "SYSTEM" };
    char path[MAX_PATH];
    WCHAR wpath[MAX_PATH];
    lpitemidlist_t pidl;
    ishellfolder_t *sf;
    char lf[64];
    BOOL r;
    long hr;
    int i;

    if (sfp_a == NULL || sfp_w == NULL || sfloc == NULL || floc == NULL || deskfldr == NULL
        || gp_w == NULL || il_free == NULL) {
        return;
    }
    for (i = 0; i < 7; i++) {
        path[0] = 0;
        arm();
        r = sfp_a(NULL, path, csidls[i], FALSE);
        line("SHGetSpecialFolderPathA %s: ret=%s rooted=%s leaf=%s err=%s",
             names[i], yesno(r), rooted(path), leaf(path, lf, sizeof lf), leif(!r));

        wpath[0] = 0;
        arm();
        r = sfp_w(NULL, wpath, csidls[i] | CSIDL_FLAG_DONT_VERIFY_, TRUE);
        line("SHGetSpecialFolderPathW %s DONT_VERIFY: ret=%s leaf=%s err=%s",
             names[i], yesno(r), wleaf(wpath), leif(!r));
    }

    path[0] = 0;
    arm();
    r = sfp_a(NULL, path, 0x7FFF, FALSE);
    line("SHGetSpecialFolderPathA bogus csidl: ret=%s err=%s", yesno(r), leif(!r));

    pidl = NULL;
    arm();
    hr = sfloc(NULL, CSIDL_DESKTOP_, &pidl);
    line("SHGetSpecialFolderLocation DESKTOP: hr=0x%08lX pidl=%s err=%s",
         (unsigned long)hr, yesno(pidl != NULL), leif(hr != S_OK_));
    if (pidl != NULL) {
        WCHAR wp[MAX_PATH];

        wp[0] = 0;
        arm();
        r = gp_w(pidl, wp);
        line("  desktop pidl path: ret=%s leaf=%s err=%s", yesno(r), wleaf(wp), leif(!r));
        il_free(pidl);
    }

    pidl = NULL;
    arm();
    hr = floc(NULL, CSIDL_PERSONAL_, NULL, 0, &pidl);
    line("SHGetFolderLocation PERSONAL: hr=0x%08lX pidl=%s err=%s",
         (unsigned long)hr, yesno(pidl != NULL), leif(hr != S_OK_));
    if (pidl != NULL) {
        il_free(pidl);
    }

    pidl = NULL;
    arm();
    hr = sfloc(NULL, 0x7FFF, &pidl);
    line("SHGetSpecialFolderLocation bogus csidl: hr=0x%08lX pidl=%s err=%s",
         (unsigned long)hr, yesno(pidl != NULL), leif(hr != S_OK_));

    sf = NULL;
    arm();
    hr = deskfldr(&sf);
    line("SHGetDesktopFolder: hr=0x%08lX folder=%s err=%s", (unsigned long)hr, yesno(sf != NULL), leif(hr != S_OK_));
    if (sf != NULL) {
        ULONG left;

        left = ((ishellfolder_vtbl_t *)sf->lpVtbl)->Release(sf);
        line("  Release called (returned %lu)", left);
    }
}

/* --- idlist --------------------------------------------------------- */

static void sec_idlist(void)
{
    lpcitemidlist_t pidl, item1, next, last;
    lpitemidlist_t clone, clone1, combined;
    UINT size;
    BOOL r;

    if (il_size == NULL || il_next == NULL || il_clone == NULL || il_clone_first == NULL
        || il_equal == NULL || il_find_child == NULL || il_combine == NULL || il_find_last == NULL
        || il_remove_last == NULL || il_free == NULL || sh_free == NULL) {
        return;
    }
    pidl = make_pidl();
    item1 = pidl;

    size = il_size(pidl);
    line("ILGetSize fabricated: %u", size);

    next = il_next(pidl);
    line("ILGetNext once: nonnull=%s size=%u", yesno(next != NULL), il_size(next));
    last = il_next(next);
    line("ILGetNext twice: nonnull=%s size=%u", yesno(last != NULL), il_size(last));
    line("ILGetNext thrice: null=%s", yesno(il_next(last) == NULL));

    clone = il_clone(pidl);
    line("ILClone: nonnull=%s size=%u equal=%s", yesno(clone != NULL),
         clone != NULL ? il_size(clone) : 0, yesno(clone != NULL && il_equal(clone, pidl)));

    clone1 = il_clone_first(pidl);
    line("ILCloneFirst: nonnull=%s size=%u", yesno(clone1 != NULL), clone1 != NULL ? il_size(clone1) : 0);

    line("ILIsEqual item1 vs item1: %s", yesno(il_equal(item1, item1)));
    line("ILFindChild item2: nonnull=%s", yesno(il_find_child(pidl, il_next(pidl)) != NULL));

    combined = il_combine(item1, il_next(pidl));
    line("ILCombine item1+item2: nonnull=%s size=%u equal to original=%s", yesno(combined != NULL),
         combined != NULL ? il_size(combined) : 0, yesno(combined != NULL && il_equal(combined, pidl)));

    last = il_find_last(pidl);
    line("ILFindLastID: nonnull=%s cb=%u", yesno(last != NULL), last != NULL ? last->mkid.cb : 0);

    if (clone != NULL) {
        arm();
        r = il_remove_last(clone);
        line("ILRemoveLastID clone: ret=%s size after=%u err=%s", yesno(r), il_size(clone), leif(!r));
        sh_free(clone);
        line("SHFree(ILClone): called");
    }
    if (clone1 != NULL) {
        il_free(clone1);
    }
    if (combined != NULL) {
        il_free(combined);
    }
}

/* --- imageindex ----------------------------------------------------- */

static void sec_imageindex(void)
{
    ishellfolder_t *sf;
    lpitemidlist_t pidl, special;
    long hr;
    int idx, sel;
    char path[MAX_PATH];
    WCHAR wpath[MAX_PATH];

    if (map_pidl == NULL || clone_special == NULL || deskfldr == NULL || il_create_w == NULL || il_size == NULL || il_free == NULL) {
        return;
    }
    sf = NULL;
    arm();
    hr = deskfldr(&sf);
    if (hr != S_OK_ || sf == NULL) {
        line("SHGetDesktopFolder: hr=0x%08lX folder=%s", (unsigned long)hr, yesno(sf != NULL));
        return;
    }

    strcpy(path, base);
    strcat(path, "KID.EXE");
    wat(path, wpath);
    pidl = il_create_w != NULL ? il_create_w(wpath) : NULL;
    line("ILCreateFromPathW KID.EXE: pidl=%s", yesno(pidl != NULL));
    if (pidl != NULL) {
        arm();
        idx = map_pidl(sf, pidl, &sel);
        line("SHMapPIDLToSystemImageListIndex KID.EXE: idx>=0=%s err=%s", yesno(idx >= 0), leif(idx < 0));
        il_free(pidl);
    }

    arm();
    special = clone_special(NULL, CSIDL_DESKTOP_, FALSE);
    line("SHCloneSpecialIDList DESKTOP: pidl=%s size>0=%s err=%s",
         yesno(special != NULL), yesno(special != NULL && il_size(special) > 0), leif(special == NULL));
    if (special != NULL) {
        il_free(special);
    }
    ((ishellfolder_vtbl_t *)sf->lpVtbl)->Release(sf);
}

/* --- util ----------------------------------------------------------- */

static void sec_util(void)
{
    WCHAR wtmp[MAX_PATH];
    WCHAR wkid_drive[4];
    char out[64];
    strret_t sr;
    BOOL r;

    if (is_lfn_w == NULL || path_ext == NULL || validate_unc == NULL || is_temp_w == NULL || strret_str == NULL) {
        return;
    }
    /* The drive of the fixture's own directory. */
    wkid_drive[0] = wbase[0];
    wkid_drive[1] = L':';
    wkid_drive[2] = L'\\';
    wkid_drive[3] = 0;
    arm();
    r = is_lfn_w(wkid_drive);
    line("IsLFNDriveW <own drive>: %s err=%s", yesno(r), leif(!r));

    arm();
    line("PathGetExtension KID.EXE: ext=%s err=%s", path_ext(kid, NULL, 0), leif(0));

    arm();
    r = validate_unc(NULL, kid, 0);
    line("SHValidateUNC local file: %s err=%s", yesno(r), leif(!r));

    GetTempPathW(MAX_PATH, wtmp);
    arm();
    r = is_temp_w(wtmp);
    line("PathIsTemporaryW temp: %s err=%s", yesno(r), leif(!r));
    arm();
    r = is_temp_w(wkid);
    line("PathIsTemporaryW own file: %s err=%s", yesno(r), leif(!r));

    ZeroMemory(&sr, sizeof sr);
    sr.uType = STRRET_CSTR_;
    strcpy(sr.u.cStr, "hello strret");
    out[0] = 0;
    arm();
    r = strret_str(out, sizeof out, &sr, NULL);
    line("StrRetToStrN fabricated CSTR: ret=%s out=%s err=%s", yesno(r), out, leif(!r));
}

static const section_t sections[] = {
    { "fileinfo", sec_fileinfo, F2KT_ALWAYS },
    { "path", sec_path, F2KT_ALWAYS },
    { "special", sec_special, F2KT_ALWAYS },
    { "idlist", sec_idlist, F2KT_ALWAYS },
    { "imageindex", sec_imageindex, F2KT_ALWAYS },
    { "util", sec_util, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    shell32_mod = GetModuleHandleA("shell32.dll");
    if (shell32_mod == NULL) {
        shell32_mod = LoadLibraryA("shell32.dll");
    }
    gfi_a = (shgetfileinfo_a_t)resolve("SHGetFileInfoA");
    gfi_w = (shgetfileinfo_w_t)resolve("SHGetFileInfoW");
    gp_a = (shgetpath_a_t)resolve("SHGetPathFromIDListA");
    gp_w = (shgetpath_w_t)resolve("SHGetPathFromIDListW");
    sfp_a = (shgetsfpath_a_t)resolve("SHGetSpecialFolderPathA");
    sfp_w = (shgetsfpath_w_t)resolve("SHGetSpecialFolderPathW");
    sfloc = (shgetsfloc_t)resolve("SHGetSpecialFolderLocation");
    floc = (shgetfloc_t)resolve("SHGetFolderLocation");
    deskfldr = (shgetdeskfldr_t)resolve("SHGetDesktopFolder");
    il_size = (ilgetsize_t)resolve_ord(152);
    il_next = (ilgetnext_t)resolve_ord(153);
    il_clone = (ilclone_t)resolve_ord(18);
    il_clone_first = (ilclone_t)resolve_ord(19);
    il_equal = (ilisequal_t)resolve_ord(21);
    il_find_child = (ilfindchild_t)resolve_ord(24);
    il_combine = (ilcombine_t)resolve_ord(25);
    il_find_last = (ilfindlastid_t)resolve_ord(16);
    il_remove_last = (ilremovelastid_t)resolve_ord(17);
    il_free = (ilfree_t)resolve_ord(155);
    sh_free = (shfree_t)resolve_ord(195);
    shil_create = (shilcreatefrompath_t)resolve_ord(28);
    il_create_w = (ilcreatefrompathw_t)resolve_ord(190);
    clone_special = (shclonespecialidlist_t)resolve_ord(89);
    map_pidl = (shmappid_t)resolve_ord(77);
    is_lfn_w = (islfndrivew_t)resolve_ord(42);
    path_ext = (pathgetext_t)resolve_ord(158);
    validate_unc = (shvalidateunc_t)resolve_ord(173);
    is_temp_w = (pathistemporaryw_t)resolve_ord(714);
    strret_str = (strrettostrn_t)resolve_ord(96);
    init_scratch();
    return run_sections("pidl", sections, argc, argv);
}
