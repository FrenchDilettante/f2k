/*
 * regpend - the two advapi32 exports the tracked executables import that
 * F2K does not implement yet (catalogued only in userland/advapi32/
 * exports.toml, name and ordinal): RegCreateKeyA (ordinal 399, imported by
 * Nthandle.exe and Winobj.exe) and MapGenericMask (ordinal 350, imported
 * by Winobj.exe). Their real-Windows-2000 behavior is pinned here so the
 * blocks land as strict expected failures until the exports land: every
 * call goes through GetProcAddress on LoadLibraryA("advapi32.dll"), so
 * where F2K lacks the export the section prints "not found" and the block
 * fails, which the [pending] declaration expects.
 *
 * regcreate works under HKEY_CURRENT_USER\Software\F2K alone, deleting
 * that tree at the section's end: RegCreateKeyA's nested subkey creation
 * (a\b\c), reopening the existing key, RegQueryInfoKeyA's subkey and value
 * counts on the created keys, a trailing backslash and an empty subkey, a
 * 255-character name and a too-long one, deleting a key that still has
 * a subkey, and the error paths (a bogus root handle, a NULL subkey, a
 * NULL result pointer inside __try, the fault's code printing instead of
 * ending the process). RegCreateKeyA takes no access mask and no security
 * attributes (those are RegCreateKeyExA's parameters), so neither is
 * observable through it.
 *
 * genmask maps each generic right individually and all four combined
 * through a fixed GENERIC_MAPPING with distinct specific rights (green,
 * the mapped mask printed in hex), a mask carrying non-generic bits, a
 * zero mask, a zero mapping, then NULL mask and NULL mapping inside
 * __try.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   regcreate  RegCreateKeyA under HKCU: nested creation, reopen,
 *              RegQueryInfoKeyA counts, trailing backslash, empty and
 *              long subkeys, delete-with-subkey, the error paths,
 *              cleanup with RegDeleteKeyA and RegCloseKey
 *   genmask    MapGenericMask: each generic right, combined, with
 *              extra bits, zero mask, zero mapping, NULL probes in __try
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat regpend):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% regpend.c advapi32.lib
 */

#include "../common/f2kt.h"

/* --- the advapi32 calls, through GetProcAddress ------------------------- */

typedef LONG(WINAPI *reg_key_fn)(HKEY, LPCSTR, PHKEY);
typedef LONG(WINAPI *reg_del_fn)(HKEY, LPCSTR);
typedef LONG(WINAPI *reg_close_fn)(HKEY);
typedef LONG(WINAPI *reg_query_info_fn)(HKEY, LPSTR, LPDWORD, LPDWORD, LPDWORD, LPDWORD, LPDWORD, LPDWORD, LPDWORD,
                                        LPDWORD, LPDWORD, void *);
typedef void(WINAPI *map_generic_fn)(PDWORD, PGENERIC_MAPPING);

static reg_key_fn p_reg_create;
static reg_del_fn p_reg_delete;
static reg_close_fn p_reg_close;
static reg_query_info_fn p_reg_query_info;
static map_generic_fn p_map_generic;

static HMODULE adv;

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

/* --- sections ----------------------------------------------------------- */

/* RegCreateKeyA + print, one line per probe. */
static LONG create(const char *subkey, PHKEY out)
{
    LONG r;

    arm();
    r = p_reg_create(HKEY_CURRENT_USER, subkey, out);
    line("RegCreateKeyA(HKCU, \"%s\"): ret=%ld err=%s key=%s", subkey, r, leif(r != 0), out != NULL && *out != NULL ? "yes" : "no");
    return r;
}

static void close_key(HKEY h, const char *label)
{
    LONG r;

    if (h == NULL) {
        return;
    }
    arm();
    r = p_reg_close(h);
    line("RegCloseKey(%s): ret=%ld err=%s", label, r, leif(r != 0));
}

static void del(const char *subkey)
{
    LONG r;

    arm();
    r = p_reg_delete(HKEY_CURRENT_USER, subkey);
    line("RegDeleteKeyA(HKCU, \"%s\"): ret=%ld err=%s", subkey, r, leif(r != 0));
}

/* RegQueryInfoKeyA's subkey and value counts on an open key. */
static void query_counts(HKEY h, const char *label)
{
    DWORD subkeys, values;
    LONG r;

    subkeys = 0xCCCCCCCC;
    values = 0xCCCCCCCC;
    arm();
    r = p_reg_query_info(h, NULL, NULL, NULL, &subkeys, NULL, NULL, &values, NULL, NULL, NULL, NULL);
    line("RegQueryInfoKeyA(%s): ret=%ld err=%s subkeys=%lu values=%lu", label, r, leif(r != 0), subkeys, values);
}

static void sec_regcreate(void)
{
    HKEY h, h2;
    LONG r;
    static char name255[256];
    static char name300[301];
    int i;

    if (!have("RegCreateKeyA", (void *)p_reg_create) || !have("RegCloseKey", (void *)p_reg_close)
        || !have("RegDeleteKeyA", (void *)p_reg_delete) || !have("RegQueryInfoKeyA", (void *)p_reg_query_info)) {
        return;
    }

    /* Nested creation a\b\c, then reopening the existing leaf. */
    h = NULL;
    create("Software\\F2K\\regpend\\a\\b\\c", &h);
    h2 = NULL;
    r = create("Software\\F2K\\regpend\\a\\b\\c", &h2);
    if (r == 0) {
        query_counts(h2, "the reopened leaf");
        close_key(h2, "the reopened leaf");
    }
    if (h != NULL) {
        query_counts(h, "the created leaf");
        close_key(h, "the created leaf");
    }
    h = NULL;
    create("Software\\F2K\\regpend", &h);
    if (h != NULL) {
        query_counts(h, "regpend (one subkey a)");
        close_key(h, "regpend");
    }

    /* A trailing backslash, an empty subkey. */
    h = NULL;
    create("Software\\F2K\\regpend\\trail\\", &h);
    close_key(h, "trail");
    h = NULL;
    create("", &h);
    close_key(h, "the empty subkey");

    /* A 255-character name (the key-name limit) and a too-long one. */
    for (i = 0; i < 255; i++) {
        name255[i] = 'k';
    }
    name255[255] = '\0';
    for (i = 0; i < 300; i++) {
        name300[i] = 'k';
    }
    name300[300] = '\0';
    h = NULL;
    arm();
    r = p_reg_create(HKEY_CURRENT_USER, name255, &h);
    line("RegCreateKeyA(HKCU, a 255-char name): ret=%ld err=%s key=%s", r, leif(r != 0),
         h != NULL ? "yes" : "no");
    close_key(h, "the 255-char key");
    del(name255);
    h = NULL;
    arm();
    r = p_reg_create(HKEY_CURRENT_USER, name300, &h);
    line("RegCreateKeyA(HKCU, a 300-char name): ret=%ld err=%s key=%s", r, leif(r != 0),
         h != NULL ? "yes" : "no");
    close_key(h, "the 300-char key");

    /* Deleting a key that still has a subkey. */
    h = NULL;
    create("Software\\F2K\\regpend\\parent\\child", &h);
    close_key(h, "parent\\child");
    del("Software\\F2K\\regpend\\parent");
    del("Software\\F2K\\regpend\\parent\\child");
    del("Software\\F2K\\regpend\\parent");

    /* The error paths. */
    h2 = NULL;
    arm();
    r = p_reg_create((HKEY)0x1234, "Software\\F2K\\regpend", &h2);
    line("RegCreateKeyA(bogus root handle): ret=%ld err=%s", r, leif(r != 0));
    h2 = NULL;
    arm();
    r = p_reg_create(HKEY_CURRENT_USER, NULL, &h2);
    line("RegCreateKeyA(HKCU, NULL subkey): ret=%ld err=%s key=%s", r, leif(r != 0),
         h2 != NULL ? "yes" : "no");
    close_key(h2, "the NULL-subkey key");
    GUARD(r = p_reg_create(HKEY_CURRENT_USER, "Software\\F2K\\regpend", NULL));
    if (g_code != 0) {
        line("RegCreateKeyA(..., NULL result): fault=0x%08lX", g_code);
    } else {
        line("RegCreateKeyA(..., NULL result): ret=%ld err=%s", r, leif_of(g_err, r != 0));
    }

    /* Cleanup, bottom-up. */
    del("Software\\F2K\\regpend\\a\\b\\c");
    del("Software\\F2K\\regpend\\a\\b");
    del("Software\\F2K\\regpend\\a");
    del("Software\\F2K\\regpend\\trail");
    del("Software\\F2K\\regpend");
    del("Software\\F2K");
}

static void sec_genmask(void)
{
    GENERIC_MAPPING gm;
    DWORD mask, before;

    if (!have("MapGenericMask", (void *)p_map_generic)) {
        return;
    }
    /* A fixed mapping with a distinct specific mask per generic right. */
    memset(&gm, 0, sizeof gm);
    gm.GenericRead = 0x00010001;
    gm.GenericWrite = 0x00020002;
    gm.GenericExecute = 0x00040004;
    gm.GenericAll = 0x00080008;

    mask = GENERIC_READ;
    before = mask;
    arm();
    p_map_generic(&mask, &gm);
    line("MapGenericMask(0x%08lX ->): mask now 0x%08lX err=%s", before, mask, leif(0));
    mask = GENERIC_WRITE;
    before = mask;
    arm();
    p_map_generic(&mask, &gm);
    line("MapGenericMask(0x%08lX ->): mask now 0x%08lX err=%s", before, mask, leif(0));
    mask = GENERIC_EXECUTE;
    before = mask;
    arm();
    p_map_generic(&mask, &gm);
    line("MapGenericMask(0x%08lX ->): mask now 0x%08lX err=%s", before, mask, leif(0));
    mask = GENERIC_ALL;
    before = mask;
    arm();
    p_map_generic(&mask, &gm);
    line("MapGenericMask(0x%08lX ->): mask now 0x%08lX err=%s", before, mask, leif(0));
    mask = GENERIC_READ | GENERIC_WRITE | GENERIC_EXECUTE | GENERIC_ALL;
    before = mask;
    arm();
    p_map_generic(&mask, &gm);
    line("MapGenericMask(all four 0x%08lX ->): mask now 0x%08lX err=%s", before, mask, leif(0));

    /* Non-generic bits in the mask travel through unchanged. */
    mask = 0x00FF0000 | GENERIC_READ;
    before = mask;
    arm();
    p_map_generic(&mask, &gm);
    line("MapGenericMask(0x%08lX with extra bits ->): mask now 0x%08lX err=%s", before, mask, leif(0));

    /* A zero mask, and a mapping whose specific rights are all zero. */
    mask = 0;
    arm();
    p_map_generic(&mask, &gm);
    line("MapGenericMask(0 ->): mask now 0x%08lX err=%s", mask, leif(0));
    memset(&gm, 0, sizeof gm);
    mask = GENERIC_READ | GENERIC_WRITE | GENERIC_EXECUTE | GENERIC_ALL;
    before = mask;
    arm();
    p_map_generic(&mask, &gm);
    line("MapGenericMask(0x%08lX, zero mapping ->): mask now 0x%08lX err=%s", before, mask, leif(0));

    /* NULL probes, guarded. */
    memset(&gm, 0, sizeof gm);
    gm.GenericAll = 0x0000001F;
    GUARD(p_map_generic(NULL, &gm));
    if (g_code != 0) {
        line("MapGenericMask(NULL mask): fault=0x%08lX", g_code);
    } else {
        line("MapGenericMask(NULL mask): err=%s", leif_of(g_err, 0));
    }
    mask = GENERIC_ALL;
    GUARD(p_map_generic(&mask, NULL));
    if (g_code != 0) {
        line("MapGenericMask(NULL mapping): fault=0x%08lX", g_code);
    } else {
        line("MapGenericMask(NULL mapping): mask now 0x%08lX err=%s", mask, leif_of(g_err, 0));
    }
}

static const section_t sections[] = {
    { "regcreate", sec_regcreate, F2KT_ALWAYS },
    { "genmask", sec_genmask, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    SetErrorMode(SEM_NOGPFAULTERRORBOX | SEM_FAILCRITICALERRORS);
    /* No static advapi32 import in this file, so the linker adds no import
     * entry and the module may not be loaded: force it in, or every lookup
     * below misses and the section prints only "not found". */
    adv = LoadLibraryA("advapi32.dll");
    p_reg_create = (reg_key_fn)GetProcAddress(adv, "RegCreateKeyA");
    p_reg_delete = (reg_del_fn)GetProcAddress(adv, "RegDeleteKeyA");
    p_reg_close = (reg_close_fn)GetProcAddress(adv, "RegCloseKey");
    p_reg_query_info = (reg_query_info_fn)GetProcAddress(adv, "RegQueryInfoKeyA");
    p_map_generic = (map_generic_fn)GetProcAddress(adv, "MapGenericMask");

    return run_sections("regpend", sections, argc, argv);
}
