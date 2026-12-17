/*
 * regw - the four W-form advapi32 registry exports the tracked executables
 * import that F2K does not implement yet (catalogued only, name and ordinal,
 * in userland/advapi32/exports.toml): RegCreateKeyW (ordinal 402, imported by
 * explorer, mfc42u, mspaint, notepad, regedit), RegDeleteValueW (406;
 * explorer, mfc42u, regedit), RegFlushKey (414; regedit) and
 * RegConnectRegistryW (398; regedit). Their real-Windows-2000 behavior is
 * pinned here so the blocks land as strict expected failures until the
 * exports land: every call goes through GetProcAddress on
 * LoadLibraryA("advapi32.dll"), so where F2K lacks the export the section
 * prints "not found" and the block fails, which the [pending] declaration
 * expects.
 *
 * The registry probes work under HKEY_CURRENT_USER\Software\F2K alone and
 * delete what they create, bottom-up through RegDeleteKeyW, at each section's
 * end. The setup (the keys and values a check reads, made through
 * RegCreateKeyExW, RegSetValueExW and RegOpenKeyExW) prints nothing. The Reg*
 * functions return their error code: a line prints the return (ret=) and the
 * last error (err=, "-" when untouched), which pins whether they set it. A
 * result handle starts as a marker, so a line shows whether the call wrote it.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   create    RegCreateKeyW under HKCU: a nested path a\b\c created at once
 *             and reopened (RegCreateKeyW returns no disposition), a value
 *             written and read back through the created handle (the access it
 *             asks for covers writing), a NULL subkey, an empty subkey, a
 *             trailing backslash, a bogus root handle, HKEY_PERFORMANCE_DATA
 *             as root, a 255-character name and a 300-character one, a NULL
 *             result pointer inside __try, cleanup bottom-up
 *   delvalue  RegDeleteValueW on a key of our own: an existing value (read
 *             back gone), the same value again, a missing one, a name in
 *             other case, the default value through a NULL and an empty name,
 *             through a KEY_READ handle (refused), a bogus handle, a NULL
 *             handle, HKEY_PERFORMANCE_DATA
 *   flush     RegFlushKey on an open key of our own, on HKEY_CURRENT_USER,
 *             on HKEY_PERFORMANCE_DATA (a no-op), on a bogus handle, on NULL,
 *             on a closed handle
 *   connect   RegConnectRegistryW's local path only: a NULL and an empty
 *             machine name with HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER,
 *             HKEY_PERFORMANCE_DATA and a bogus handle (the call echoes the
 *             handle back unvalidated), a NULL result pointer inside __try.
 *             A non-empty machine name goes to the network protocol binders
 *             (name resolution, seconds-scale and network-dependent), so it
 *             is not probed here
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat regw):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% regw.c advapi32.lib
 */

#include "../common/f2kt.h"

/* --- the advapi32 calls, through GetProcAddress ------------------------- */

typedef LONG(WINAPI *reg_create_w_fn)(HKEY, LPCWSTR, PHKEY);
typedef LONG(WINAPI *reg_delete_value_w_fn)(HKEY, LPCWSTR);
typedef LONG(WINAPI *reg_flush_key_fn)(HKEY);
typedef LONG(WINAPI *reg_connect_w_fn)(LPCWSTR, HKEY, PHKEY);
typedef LONG(WINAPI *reg_create_ex_w_fn)(HKEY, LPCWSTR, DWORD, LPWSTR, DWORD, DWORD, void *, PHKEY,
                                         LPDWORD);
typedef LONG(WINAPI *reg_open_ex_w_fn)(HKEY, LPCWSTR, DWORD, DWORD, PHKEY);
typedef LONG(WINAPI *reg_set_value_ex_w_fn)(HKEY, LPCWSTR, DWORD, DWORD, const BYTE *, DWORD);
typedef LONG(WINAPI *reg_query_value_ex_w_fn)(HKEY, LPCWSTR, LPDWORD, LPDWORD, BYTE *, LPDWORD);
typedef LONG(WINAPI *reg_delete_key_w_fn)(HKEY, LPCWSTR);
typedef LONG(WINAPI *reg_close_key_fn)(HKEY);

static reg_create_w_fn p_create_w;
static reg_delete_value_w_fn p_delete_value_w;
static reg_flush_key_fn p_flush_key;
static reg_connect_w_fn p_connect_w;
static reg_create_ex_w_fn p_create_ex_w;
static reg_open_ex_w_fn p_open_ex_w;
static reg_set_value_ex_w_fn p_set_value_ex_w;
static reg_query_value_ex_w_fn p_query_value_ex_w;
static reg_delete_key_w_fn p_delete_key_w;
static reg_close_key_fn p_close_key;

static HMODULE adv;

/* A handle value no key has, and the marker a result handle starts as. */
#define BOGUS_KEY ((HKEY)0x7FFFFFFC)
#define UNSET_KEY ((HKEY)0x00F2F2F0)

/* Whether the exports a section needs are there: a section whose call is
 * missing prints "not found" and stops. */
static int have(const char *name, void *p)
{
    if (p == NULL) {
        line("%s not found", name);
        return 0;
    }
    return 1;
}

/* One call the real machine may fault on, inside __try: the fault's code
 * and the error print instead of ending the process. */
static DWORD g_code, g_err;
#define GUARD(stmt)                                                                                                    \
    do {                                                                                                               \
        g_code = 0;                                                                                                    \
        g_err = F2KT_UNTOUCHED;                                                                                        \
        __try {                                                                                                        \
            stmt;                                                                                                      \
            g_err = GetLastError();                                                                                    \
        } __except (EXCEPTION_EXECUTE_HANDLER) {                                                                      \
            g_code = GetExceptionCode();                                                                               \
            g_err = F2KT_UNTOUCHED;                                                                                    \
        }                                                                                                              \
    } while (0)

/* --- helpers (setup and cleanup, silent unless observed) ---------------- */

/* RegCreateKeyExW of `sub` below HKCU, with full access: the handle, or
 * NULL. Silent. */
static HKEY make_key(LPCWSTR sub)
{
    HKEY h = NULL;

    if (p_create_ex_w(HKEY_CURRENT_USER, sub, 0, NULL, REG_OPTION_NON_VOLATILE, KEY_ALL_ACCESS, NULL, &h,
                      NULL) != 0) {
        return NULL;
    }
    return h;
}

/* RegSetValueExW of a small REG_SZ value `name` on `h`. Silent. */
static void set_value(HKEY h, LPCWSTR name)
{
    static const WCHAR data[] = { 'x', 0 };

    p_set_value_ex_w(h, name, 0, REG_SZ, (const BYTE *)data, sizeof data);
}

/* RegDeleteKeyW of `sub` below HKCU, printed with a label. */
static void del_key(const char *label, LPCWSTR sub)
{
    LONG r;

    arm();
    r = p_delete_key_w(HKEY_CURRENT_USER, sub);
    line("RegDeleteKeyW(HKCU, %s): ret=%ld err=%s", label, r, leif(r != 0));
}

/* RegCloseKey of `h`, printed with a label. */
static void close_key(HKEY h, const char *label)
{
    LONG r;

    if (h == NULL) {
        return;
    }
    arm();
    r = p_close_key(h);
    line("RegCloseKey(%s): ret=%ld err=%s", label, r, leif(r != 0));
}

/* Delete the keys a section created, bottom-up, then the tree above them. */
static void del_tree(const char *leaf)
{
    del_key(leaf, L"Software\\F2K\\regw\\a\\b\\c");
    del_key("a\\b", L"Software\\F2K\\regw\\a\\b");
    del_key("a", L"Software\\F2K\\regw\\a");
    del_key("trail", L"Software\\F2K\\regw\\trail");
    del_key("g", L"Software\\F2K\\regw\\g");
    del_key("regw", L"Software\\F2K\\regw");
    del_key("F2K", L"Software\\F2K");
}

/* The same for the delvalue and flush sections' own keys. */
static void del_tree_one(const char *leaf, LPCWSTR leaf_w)
{
    del_key(leaf, leaf_w);
    del_key("regw", L"Software\\F2K\\regw");
    del_key("F2K", L"Software\\F2K");
}

/* --- sections ----------------------------------------------------------- */

/* RegCreateKeyW(HKCU, `sub`), one line; `show` is the name as printed. */
static LONG create_line(const char *show, LPCWSTR sub, const char *label, HKEY *out)
{
    LONG r;

    *out = NULL;
    arm();
    r = p_create_w(HKEY_CURRENT_USER, sub, out);
    line("RegCreateKeyW(HKCU, %s)%s: ret=%ld err=%s key=%s", show, label, r, leif(r != 0),
         *out != NULL ? "yes" : "no");
    return r;
}

static void sec_create(void)
{
    HKEY h, h2;
    LONG r;
    DWORD type, cb;
    static WCHAR name255[256];
    static WCHAR name300[301];
    static BYTE qbuf[64];
    int i;

    if (!have("RegCreateKeyW", (void *)p_create_w) || !have("RegSetValueExW", (void *)p_set_value_ex_w)
        || !have("RegQueryValueExW", (void *)p_query_value_ex_w) || !have("RegCloseKey", (void *)p_close_key)
        || !have("RegDeleteKeyW", (void *)p_delete_key_w)) {
        return;
    }

    /* A nested path created at once, then reopened: no disposition is
     * returned, so the lines differ only in the label. */
    create_line("\"Software\\F2K\\regw\\a\\b\\c\"", L"Software\\F2K\\regw\\a\\b\\c", ", nested", &h);
    create_line("\"Software\\F2K\\regw\\a\\b\\c\"", L"Software\\F2K\\regw\\a\\b\\c", ", reopened", &h2);
    close_key(h2, "the reopened leaf");

    /* A value written and read back through the created handle: the access
     * RegCreateKeyW asks for covers writing. */
    if (h != NULL) {
        static const WCHAR data[] = { 'y', 0 };

        arm();
        r = p_set_value_ex_w(h, L"v", 0, REG_SZ, (const BYTE *)data, sizeof data);
        line("RegSetValueExW through the created handle: ret=%ld err=%s", r, leif(r != 0));
        type = 0xF2F2F2F2u;
        cb = sizeof qbuf;
        arm();
        r = p_query_value_ex_w(h, L"v", NULL, &type, qbuf, &cb);
        line("RegQueryValueExW through the created handle: ret=%ld err=%s type=%lu cb=%lu", r, leif(r != 0),
             type, cb);
        close_key(h, "the created leaf");
    }

    /* A NULL subkey, an empty one, a trailing backslash. */
    create_line("NULL", NULL, "", &h);
    close_key(h, "the NULL-subkey handle");
    create_line("\"\"", L"", ", an empty subkey", &h);
    close_key(h, "the empty-subkey handle");
    create_line("\"Software\\F2K\\regw\\trail\\\"", L"Software\\F2K\\regw\\trail\\", "", &h);
    close_key(h, "trail");

    /* A bogus root handle, and HKEY_PERFORMANCE_DATA as root. */
    h = NULL;
    arm();
    r = p_create_w(BOGUS_KEY, L"Software\\F2K\\regw\\x", &h);
    line("RegCreateKeyW(bogus root handle): ret=%ld err=%s key=%s", r, leif(r != 0), h != NULL ? "yes" : "no");
    h = NULL;
    arm();
    r = p_create_w(HKEY_PERFORMANCE_DATA, L"x", &h);
    line("RegCreateKeyW(HKEY_PERFORMANCE_DATA root): ret=%ld err=%s key=%s", r, leif(r != 0),
         h != NULL ? "yes" : "no");

    /* A 255-character name (the key-name limit) and a too-long one. */
    for (i = 0; i < 255; i++) {
        name255[i] = 'k';
    }
    name255[255] = 0;
    for (i = 0; i < 300; i++) {
        name300[i] = 'k';
    }
    name300[300] = 0;
    h = NULL;
    arm();
    r = p_create_w(HKEY_CURRENT_USER, name255, &h);
    line("RegCreateKeyW(HKCU, a 255-char name): ret=%ld err=%s key=%s", r, leif(r != 0), h != NULL ? "yes" : "no");
    close_key(h, "the 255-char key");
    del_key("the 255-char key", name255);
    h = NULL;
    arm();
    r = p_create_w(HKEY_CURRENT_USER, name300, &h);
    line("RegCreateKeyW(HKCU, a 300-char name): ret=%ld err=%s key=%s", r, leif(r != 0), h != NULL ? "yes" : "no");
    close_key(h, "the 300-char key");

    /* A NULL result pointer, guarded. */
    GUARD(r = p_create_w(HKEY_CURRENT_USER, L"Software\\F2K\\regw\\g", NULL));
    if (g_code != 0) {
        line("RegCreateKeyW(..., NULL result): fault=0x%08lX", g_code);
    } else {
        line("RegCreateKeyW(..., NULL result): ret=%ld err=%s", r, leif_of(g_err, r != 0));
    }

    del_tree("a\\b\\c");
}

static void sec_delvalue(void)
{
    HKEY h, hR;
    LONG r;
    DWORD type, cb;
    static BYTE qbuf[64];

    if (!have("RegDeleteValueW", (void *)p_delete_value_w) || !have("RegCreateKeyExW", (void *)p_create_ex_w)
        || !have("RegSetValueExW", (void *)p_set_value_ex_w)
        || !have("RegQueryValueExW", (void *)p_query_value_ex_w) || !have("RegOpenKeyExW", (void *)p_open_ex_w)
        || !have("RegCloseKey", (void *)p_close_key) || !have("RegDeleteKeyW", (void *)p_delete_key_w)) {
        return;
    }

    h = make_key(L"Software\\F2K\\regw\\dv");
    if (h == NULL) {
        line("setup: Software\\F2K\\regw\\dv not created");
        return;
    }
    set_value(h, L"v");

    /* An existing value, read back gone; the same value again; a missing one. */
    arm();
    r = p_delete_value_w(h, L"v");
    line("RegDeleteValueW(dv, \"v\"): ret=%ld err=%s", r, leif(r != 0));
    type = 0xF2F2F2F2u;
    cb = sizeof qbuf;
    arm();
    r = p_query_value_ex_w(h, L"v", NULL, &type, qbuf, &cb);
    line("RegQueryValueExW(dv, \"v\") after the delete: ret=%ld err=%s", r, leif(r != 0));
    arm();
    r = p_delete_value_w(h, L"v");
    line("RegDeleteValueW(dv, \"v\"), already deleted: ret=%ld err=%s", r, leif(r != 0));
    arm();
    r = p_delete_value_w(h, L"nope");
    line("RegDeleteValueW(dv, \"nope\"), a missing value: ret=%ld err=%s", r, leif(r != 0));

    /* A name in other case. */
    set_value(h, L"Name");
    arm();
    r = p_delete_value_w(h, L"NAME");
    line("RegDeleteValueW(dv, \"NAME\"), the name in other case: ret=%ld err=%s", r, leif(r != 0));

    /* The default value, through a NULL and an empty name. */
    set_value(h, NULL);
    arm();
    r = p_delete_value_w(h, NULL);
    line("RegDeleteValueW(dv, NULL), the default value: ret=%ld err=%s", r, leif(r != 0));
    arm();
    r = p_delete_value_w(h, NULL);
    line("RegDeleteValueW(dv, NULL), the default value again: ret=%ld err=%s", r, leif(r != 0));
    set_value(h, NULL);
    arm();
    r = p_delete_value_w(h, L"");
    line("RegDeleteValueW(dv, \"\"), the default value through an empty name: ret=%ld err=%s", r, leif(r != 0));

    /* Through a KEY_READ handle: refused. */
    set_value(h, L"w");
    hR = NULL;
    arm();
    r = p_open_ex_w(HKEY_CURRENT_USER, L"Software\\F2K\\regw\\dv", 0, KEY_READ, &hR);
    line("RegOpenKeyExW(dv, KEY_READ): ret=%ld err=%s", r, leif(r != 0));
    if (hR != NULL) {
        arm();
        r = p_delete_value_w(hR, L"w");
        line("RegDeleteValueW(dv read-only, \"w\"): ret=%ld err=%s", r, leif(r != 0));
        close_key(hR, "the read-only handle");
    }

    /* A bogus handle, a NULL handle, HKEY_PERFORMANCE_DATA. */
    arm();
    r = p_delete_value_w(BOGUS_KEY, L"v");
    line("RegDeleteValueW(bogus handle, \"v\"): ret=%ld err=%s", r, leif(r != 0));
    arm();
    r = p_delete_value_w(NULL, L"v");
    line("RegDeleteValueW(NULL, \"v\"): ret=%ld err=%s", r, leif(r != 0));
    arm();
    r = p_delete_value_w(HKEY_PERFORMANCE_DATA, L"v");
    line("RegDeleteValueW(HKEY_PERFORMANCE_DATA, \"v\"): ret=%ld err=%s", r, leif(r != 0));

    close_key(h, "dv");
    del_tree_one("dv", L"Software\\F2K\\regw\\dv");
}

static void sec_flush(void)
{
    HKEY h, h2;
    LONG r;

    if (!have("RegFlushKey", (void *)p_flush_key) || !have("RegCreateKeyExW", (void *)p_create_ex_w)
        || !have("RegSetValueExW", (void *)p_set_value_ex_w) || !have("RegCloseKey", (void *)p_close_key)
        || !have("RegDeleteKeyW", (void *)p_delete_key_w)) {
        return;
    }

    h = make_key(L"Software\\F2K\\regw\\fl");
    if (h == NULL) {
        line("setup: Software\\F2K\\regw\\fl not created");
        return;
    }
    set_value(h, L"v");

    /* An open key of our own, HKEY_CURRENT_USER, HKEY_PERFORMANCE_DATA. */
    arm();
    r = p_flush_key(h);
    line("RegFlushKey(fl): ret=%ld err=%s", r, leif(r != 0));
    arm();
    r = p_flush_key(HKEY_CURRENT_USER);
    line("RegFlushKey(HKEY_CURRENT_USER): ret=%ld err=%s", r, leif(r != 0));
    arm();
    r = p_flush_key(HKEY_PERFORMANCE_DATA);
    line("RegFlushKey(HKEY_PERFORMANCE_DATA): ret=%ld err=%s", r, leif(r != 0));

    /* A bogus handle, NULL, a closed handle. */
    arm();
    r = p_flush_key(BOGUS_KEY);
    line("RegFlushKey(bogus handle): ret=%ld err=%s", r, leif(r != 0));
    arm();
    r = p_flush_key(NULL);
    line("RegFlushKey(NULL): ret=%ld err=%s", r, leif(r != 0));
    h2 = make_key(L"Software\\F2K\\regw\\fl2");
    if (h2 != NULL) {
        p_close_key(h2);
        arm();
        r = p_flush_key(h2);
        line("RegFlushKey(the closed handle): ret=%ld err=%s", r, leif(r != 0));
    }

    close_key(h, "fl");
    del_key("fl2", L"Software\\F2K\\regw\\fl2");
    del_tree_one("fl", L"Software\\F2K\\regw\\fl");
}

/* RegConnectRegistryW(`machine`, `root`), one line: whether the result
 * handle came back as the input handle echoed. */
static void connect_line(const char *machine, LPCWSTR machine_w, HKEY root, const char *root_show)
{
    HKEY h = UNSET_KEY;
    LONG r;

    arm();
    r = p_connect_w(machine_w, root, &h);
    line("RegConnectRegistryW(%s, %s): ret=%ld err=%s handle-echoed=%s", machine, root_show, r, leif(r != 0),
         h == root ? "yes" : "no");
}

static void sec_connect(void)
{
    LONG r;

    if (!have("RegConnectRegistryW", (void *)p_connect_w)) {
        return;
    }

    /* The local path: a NULL and an empty machine name echo the handle back,
     * unvalidated. */
    connect_line("NULL", NULL, HKEY_LOCAL_MACHINE, "HKLM");
    connect_line("NULL", NULL, HKEY_CURRENT_USER, "HKCU");
    connect_line("NULL", NULL, HKEY_PERFORMANCE_DATA, "HKEY_PERFORMANCE_DATA");
    connect_line("NULL", NULL, BOGUS_KEY, "a bogus handle");
    connect_line("\"\"", L"", HKEY_LOCAL_MACHINE, "HKLM");
    connect_line("\"\"", L"", BOGUS_KEY, "a bogus handle");

    /* A NULL result pointer, guarded. */
    GUARD(r = p_connect_w(NULL, HKEY_LOCAL_MACHINE, NULL));
    if (g_code != 0) {
        line("RegConnectRegistryW(NULL, HKLM, NULL result): fault=0x%08lX", g_code);
    } else {
        line("RegConnectRegistryW(NULL, HKLM, NULL result): ret=%ld err=%s", r, leif_of(g_err, r != 0));
    }
}

static const section_t sections[] = {
    { "create", sec_create, F2KT_ALWAYS },
    { "delvalue", sec_delvalue, F2KT_ALWAYS },
    { "flush", sec_flush, F2KT_ALWAYS },
    { "connect", sec_connect, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    SetErrorMode(SEM_NOGPFAULTERRORBOX | SEM_FAILCRITICALERRORS);
    /* No static advapi32 import in this file, so the linker adds no import
     * entry and the module may not be loaded: force it in, or every lookup
     * below misses and the sections print only "not found". */
    adv = LoadLibraryA("advapi32.dll");
    p_create_w = (reg_create_w_fn)GetProcAddress(adv, "RegCreateKeyW");
    p_delete_value_w = (reg_delete_value_w_fn)GetProcAddress(adv, "RegDeleteValueW");
    p_flush_key = (reg_flush_key_fn)GetProcAddress(adv, "RegFlushKey");
    p_connect_w = (reg_connect_w_fn)GetProcAddress(adv, "RegConnectRegistryW");
    p_create_ex_w = (reg_create_ex_w_fn)GetProcAddress(adv, "RegCreateKeyExW");
    p_open_ex_w = (reg_open_ex_w_fn)GetProcAddress(adv, "RegOpenKeyExW");
    p_set_value_ex_w = (reg_set_value_ex_w_fn)GetProcAddress(adv, "RegSetValueExW");
    p_query_value_ex_w = (reg_query_value_ex_w_fn)GetProcAddress(adv, "RegQueryValueExW");
    p_delete_key_w = (reg_delete_key_w_fn)GetProcAddress(adv, "RegDeleteKeyW");
    p_close_key = (reg_close_key_fn)GetProcAddress(adv, "RegCloseKey");

    return run_sections("regw", sections, argc, argv);
}
