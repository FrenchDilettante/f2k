/*
 * subsystems - the Session Manager's SubSystems key on the real machine,
 * read through the registry calls a subsystem server consumes (the
 * capture worklist's SubSystems item): the key's value names and types,
 * the Required/Optional multi-string lists, each named entry's data shape
 * (a REG_EXPAND_SZ image plus parameters, the %SystemRoot% expansion), the
 * Kmode entry, and the Session Manager key's Initial Command and
 * BootExecute.
 *
 * Shapes only: value names, type codes and relations print raw; a size or
 * a whole string's length is install-specific, so cb= prints raw and the
 * declaration masks it. Nothing else machine-specific prints: no hive
 * paths beyond the fixed key names, no absolute paths (an entry's image
 * prints as its base name), no data content beyond shape relations.
 *
 * The Ex/Enum queries are resolved through GetProcAddress, so the program
 * loads where advapi32 lacks them; the base calls link advapi32.lib.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   open      RegOpenKeyExA/W of the SubSystems key and of the Session
 *             Manager key (ret, err, whether a handle came back), and of
 *             a subkey no machine has (the red path)
 *   values    RegQueryInfoKeyA/W's counts on the SubSystems key, then
 *             RegEnumValueA/W over its values: each value's name and type
 *   lists     RegQueryValueExA/W of "Required" and "Optional": ret, type,
 *             cb, and for a REG_MULTI_SZ each string of the list
 *   entries   for each name the lists hold: RegQueryValueExA of that name
 *             in the SubSystems key: ret, type, cb, and the data's shape -
 *             %SystemRoot% present, the image's base name, the parameter
 *             count, whether every parameter names a value (name=...)
 *   smkey     the Session Manager key's own "Initial Command" and
 *             "BootExecute": ret, type, cb (a missing value leaves type
 *             and cb at their markers), and BootExecute's first string's
 *             shape when present
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat subsystems):
 *   cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% subsystems.c advapi32.lib
 */

#include "../common/f2kt.h"

/* The Session Manager key below HKLM, and its SubSystems subkey. */
#define SM_KEY "SYSTEM\\CurrentControlSet\\Control\\Session Manager"
#define SUB_KEY SM_KEY "\\SubSystems"
#define MISSING_KEY SM_KEY "\\NoSuchSubKey"

/* A type or size the call may write starts as a marker, so a line shows
 * whether the call wrote it. */
#define UNSET 0xF2F2F2F2u

/* The Ex/Enum queries, through GetProcAddress. */
typedef struct { DWORD dwLowDateTime; DWORD dwHighDateTime; } f2kt_filetime, *f2kt_pfiletime;
typedef LONG (WINAPI *qik_a_fn)(HKEY, LPSTR, LPDWORD, LPDWORD, LPDWORD, LPDWORD,
                                LPDWORD, LPDWORD, LPDWORD, LPDWORD, LPDWORD,
                                f2kt_pfiletime);
typedef LONG (WINAPI *qik_w_fn)(HKEY, LPWSTR, LPDWORD, LPDWORD, LPDWORD, LPDWORD,
                                LPDWORD, LPDWORD, LPDWORD, LPDWORD, LPDWORD,
                                f2kt_pfiletime);
typedef LONG (WINAPI *ev_a_fn)(HKEY, DWORD, LPSTR, LPDWORD, LPDWORD, LPDWORD,
                               LPBYTE, LPDWORD);
typedef LONG (WINAPI *ev_w_fn)(HKEY, DWORD, LPWSTR, LPDWORD, LPDWORD, LPDWORD,
                               LPBYTE, LPDWORD);

static qik_a_fn query_info_a;
static qik_w_fn query_info_w;
static ev_a_fn enum_value_a;
static ev_w_fn enum_value_w;

/* The data shape of a REG_EXPAND_SZ entry: the image's base name, the
 * parameter count and whether every parameter is name=value, plus
 * whether the data expands %SystemRoot%. */
static void entry_shape(const char *data)
{
    char image[MAX_PATH];
    int params = 0;
    int named = 1;
    int i;
    int cut;
    int in_param;

    if (data == NULL) {
        line("data: (null)");
        return;
    }
    line("data: expand=%%SystemRoot%% %s", strstr(data, "%SystemRoot%") != NULL ? "yes" : "no");
    /* The image is the first blank-separated token; its base name after
     * its last backslash prints. */
    for (i = 0; data[i] != '\0' && data[i] != ' ' && i < MAX_PATH - 1; i++) {
        image[i] = data[i];
    }
    image[i] = '\0';
    cut = 0;
    for (i = 0; image[i] != '\0'; i++) {
        if (image[i] == '\\') {
            cut = i + 1;
        }
    }
    /* The parameters are the remaining blank-separated tokens; each is
     * "named" when it carries an '=' inside its own token. */
    in_param = 0;
    for (; data[i] != '\0'; i++) {
        if (data[i] == ' ') {
            in_param = 0;
        } else if (!in_param) {
            int len;
            const char *eq;
            const char *sp;
            in_param = 1;
            params++;
            sp = strchr(data + i, ' ');
            len = sp != NULL ? (int)(sp - (data + i)) : (int)strlen(data + i);
            eq = strchr(data + i, '=');
            if (eq == NULL || (int)(eq - (data + i)) >= len) {
                named = 0;
            }
        }
    }
    line("data: image=%s params=%d allnamed=%s", image + cut, params, yesno(named));
}

/* Walk a REG_MULTI_SZ: its string count, then each string raw (the list
 * holds value names, which are configuration, not machine, facts). */
static void multi_shape_a(const char *data, DWORD cb)
{
    int count = 0;
    DWORD i = 0;

    if (data == NULL) {
        line("multi: (null)");
        return;
    }
    while (i < cb && data[i] != '\0') {
        line("multi[%d]: %s", count, data + i);
        i += (DWORD)strlen(data + i) + 1;
        count++;
    }
    line("multi: count=%d end=%s", count, i < cb ? "yes" : "no");
}

static void multi_shape_w(const WCHAR *data, DWORD cb)
{
    int count = 0;
    DWORD i = 0;

    if (data == NULL) {
        line("multi: (null)");
        return;
    }
    while (i < cb / 2 && data[i] != 0) {
        DWORD len = 0;
        line("multi[%d]: %s", count, wsn(data + i, -1));
        while (data[i + len] != 0) {
            len++;
        }
        i += len + 1;
        count++;
    }
    line("multi: count=%d end=%s", count, i < cb / 2 ? "yes" : "no");
}

/* Query one value's type and data size, A form; a missing value leaves
 * both at their markers. */
static void query_shape_a(HKEY key, const char *name)
{
    DWORD type = UNSET;
    DWORD cb = UNSET;
    char buf[1024];
    LONG r;

    arm();
    r = RegQueryValueExA(key, name, NULL, &type, buf, &cb);
    line("RegQueryValueExA(\"%s\"): ret=%ld err=%s type=%lu cb=%lu",
         name, r, leif(r != 0),
         r == 0 ? type : 0xF2F2F2F2u, r == 0 ? cb : 0xF2F2F2F2u);
    if (r == 0 && type == REG_MULTI_SZ) {
        multi_shape_a(buf, cb);
    } else if (r == 0 && (type == REG_EXPAND_SZ || type == REG_SZ)) {
        entry_shape(buf);
    }
}

static void query_shape_w(HKEY key, const WCHAR *name)
{
    DWORD type = UNSET;
    DWORD cb = UNSET;
    WCHAR buf[1024];
    LONG r;

    arm();
    r = RegQueryValueExW(key, name, NULL, &type, (LPBYTE)buf, &cb);
    line("RegQueryValueExW(\"%s\"): ret=%ld err=%s type=%lu cb=%lu",
         wsn(name, -1), r, leif(r != 0),
         r == 0 ? type : 0xF2F2F2F2u, r == 0 ? cb : 0xF2F2F2F2u);
    if (r == 0 && type == REG_MULTI_SZ) {
        multi_shape_w(buf, cb);
    }
}

static void sec_open(void)
{
    HKEY h;
    LONG r;

    arm();
    r = RegOpenKeyExA(HKEY_LOCAL_MACHINE, SUB_KEY, 0, KEY_READ, &h);
    line("RegOpenKeyExA(SubSystems): ret=%ld err=%s open=%s", r, leif(r != 0), yesno(r == 0));
    if (r == 0) {
        RegCloseKey(h);
    }
    arm();
    r = RegOpenKeyExW(HKEY_LOCAL_MACHINE, L"SYSTEM\\CurrentControlSet\\Control\\Session Manager\\SubSystems",
                      0, KEY_READ, &h);
    line("RegOpenKeyExW(SubSystems): ret=%ld err=%s open=%s", r, leif(r != 0), yesno(r == 0));
    if (r == 0) {
        RegCloseKey(h);
    }
    arm();
    r = RegOpenKeyExA(HKEY_LOCAL_MACHINE, SM_KEY, 0, KEY_READ, &h);
    line("RegOpenKeyExA(Session Manager): ret=%ld err=%s open=%s", r, leif(r != 0), yesno(r == 0));
    if (r == 0) {
        RegCloseKey(h);
    }
    arm();
    r = RegOpenKeyExA(HKEY_LOCAL_MACHINE, MISSING_KEY, 0, KEY_READ, &h);
    line("RegOpenKeyExA(no such subkey): ret=%ld err=%s open=%s", r, leif(r != 0), yesno(r == 0));
    if (r == 0) {
        RegCloseKey(h);
    }
}

static void sec_values(void)
{
    HKEY h;
    LONG r;
    DWORD values = UNSET;
    DWORD max_name = UNSET;
    DWORD i;
    char name[256];
    WCHAR wname[256];
    DWORD cch;
    DWORD type;

    r = RegOpenKeyExA(HKEY_LOCAL_MACHINE, SUB_KEY, 0, KEY_READ, &h);
    line("open SubSystems: ret=%ld", r);
    if (r != 0) {
        return;
    }
    arm();
    r = query_info_a(h, NULL, NULL, NULL, NULL, NULL, NULL, &values, &max_name, NULL, NULL, NULL);
    line("RegQueryInfoKeyA: ret=%ld err=%s values=%lu maxname=%lu", r, leif(r != 0), values, max_name);
    for (i = 0; i < values && i < 64; i++) {
        cch = sizeof name;
        type = UNSET;
        arm();
        r = enum_value_a(h, i, name, &cch, NULL, &type, NULL, NULL);
        name[cch < sizeof name ? cch : sizeof name - 1] = '\0';
        line("RegEnumValueA(%lu): ret=%ld err=%s name=%s type=%lu", i, r, leif(r != 0), name, type);
    }
    arm();
    r = query_info_w(h, NULL, NULL, NULL, NULL, NULL, NULL, &values, &max_name, NULL, NULL, NULL);
    line("RegQueryInfoKeyW: ret=%ld err=%s values=%lu maxname=%lu", r, leif(r != 0), values, max_name);
    for (i = 0; i < values && i < 64; i++) {
        cch = sizeof wname / sizeof wname[0];
        type = UNSET;
        arm();
        r = enum_value_w(h, i, wname, &cch, NULL, &type, NULL, NULL);
        wname[cch < sizeof wname / sizeof wname[0] ? cch : sizeof wname / sizeof wname[0] - 1] = 0;
        line("RegEnumValueW(%lu): ret=%ld err=%s name=%s type=%lu", i, r, leif(r != 0), wsn(wname, -1), type);
    }
    RegCloseKey(h);
}

static void sec_lists(void)
{
    HKEY h;

    if (RegOpenKeyExA(HKEY_LOCAL_MACHINE, SUB_KEY, 0, KEY_READ, &h) != 0) {
        line("open SubSystems: failed");
        return;
    }
    query_shape_a(h, "Required");
    query_shape_w(h, L"Required");
    query_shape_a(h, "Optional");
    query_shape_w(h, L"Optional");
    /* The Kmode entry's type, when the machine carries one. */
    query_shape_a(h, "Kmode");
    RegCloseKey(h);
}

/* One named entry's data shape, from a list string. */
static void entry_of(HKEY key, const char *name)
{
    DWORD type = UNSET;
    DWORD cb = UNSET;
    char buf[1024];
    LONG r;

    arm();
    r = RegQueryValueExA(key, name, NULL, &type, buf, &cb);
    line("entry \"%s\": ret=%ld err=%s type=%lu cb=%lu", name, r, leif(r != 0), type, cb);
    if (r == 0 && (type == REG_EXPAND_SZ || type == REG_SZ)) {
        entry_shape(buf);
    }
}

static void sec_entries(void)
{
    HKEY h;
    char buf[1024];
    DWORD type;
    DWORD cb;
    DWORD i;
    const char *list;

    if (RegOpenKeyExA(HKEY_LOCAL_MACHINE, SUB_KEY, 0, KEY_READ, &h) != 0) {
        line("open SubSystems: failed");
        return;
    }
    {
        const char *lists[2];
        int li;
        lists[0] = "Required";
        lists[1] = "Optional";
        for (li = 0; li < 2; li++) {
            list = lists[li];
            type = UNSET;
            cb = sizeof buf;
            arm();
            if (RegQueryValueExA(h, list, NULL, &type, buf, &cb) != 0 || type != REG_MULTI_SZ) {
                line("list %s: not a REG_MULTI_SZ", list);
                continue;
            }
            for (i = 0; i < cb && buf[i] != '\0'; i += (DWORD)strlen(buf + i) + 1) {
                entry_of(h, buf + i);
            }
        }
    }
    RegCloseKey(h);
}

static void sec_smkey(void)
{
    HKEY h;
    char buf[1024];
    DWORD type;
    DWORD cb;
    LONG r;

    if (RegOpenKeyExA(HKEY_LOCAL_MACHINE, SM_KEY, 0, KEY_READ, &h) != 0) {
        line("open Session Manager: failed");
        return;
    }
    /* Whether a real Windows 2000 hive carries an Initial Command at
     * all: the red path pins the missing value's ret and that type and
     * cb stay at their markers. */
    query_shape_a(h, "Initial Command");
    type = UNSET;
    cb = sizeof buf;
    arm();
    r = RegQueryValueExA(h, "BootExecute", NULL, &type, buf, &cb);
    line("RegQueryValueExA(\"BootExecute\"): ret=%ld err=%s type=%lu cb=%lu", r, leif(r != 0), type, cb);
    if (r == 0 && type == REG_MULTI_SZ) {
        multi_shape_a(buf, cb);
    } else if (r == 0) {
        entry_shape(buf);
    }
    RegCloseKey(h);
}

static const section_t sections[] = {
    { "open", sec_open, F2KT_ALWAYS },
    { "values", sec_values, F2KT_ALWAYS },
    { "lists", sec_lists, F2KT_ALWAYS },
    { "entries", sec_entries, F2KT_ALWAYS },
    { "smkey", sec_smkey, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    HMODULE advapi32;

    advapi32 = GetModuleHandleA("advapi32.dll");
    query_info_a = (qik_a_fn)GetProcAddress(advapi32, "RegQueryInfoKeyA");
    query_info_w = (qik_w_fn)GetProcAddress(advapi32, "RegQueryInfoKeyW");
    enum_value_a = (ev_a_fn)GetProcAddress(advapi32, "RegEnumValueA");
    enum_value_w = (ev_w_fn)GetProcAddress(advapi32, "RegEnumValueW");
    return run_sections("subsystems", sections, argc, argv);
}
