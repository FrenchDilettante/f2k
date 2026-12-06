/*
 * sminfo - what user mode can see of the session manager, smss.exe, and of
 * the system it builds before any program runs: the processes it starts
 * (csrss.exe, winlogon.exe), their command lines and environments, its
 * configuration (HKLM\SYSTEM\CurrentControlSet\Control\Session Manager),
 * the object namespace (\, \KnownDlls, \Windows, \??), the DOS device
 * names, and what Win32 makes of a native image.
 *
 * The program is named sminfo.exe, not smss.exe, so that it is never
 * taken for the session manager; it still finds processes by name with
 * its own id left out.
 *
 * Nothing machine-specific prints: no process id but the System process's
 * 8, no handle, address, time, size or computer name. A path under the
 * Windows directory prints with <windir> for that directory (as utility's
 * do); values that depend on the machine (the paging file's sizes, the
 * processor's identity, the registered processors, the system Path, the
 * boot options) print their type only, or a relation. Only the names of
 * a fixed list print from a listing (\, \Windows, \??), as the real
 * machine holds names F2K never will; \KnownDlls prints whole once
 * (knownall), as the list the capture's Windows 2000 builds (book
 * question B6), apart from the fixed-list section F2K's own copy follows
 * (knowndir).
 *
 * Run as an administrator (the capture account is one): cmdline and the
 * second half of access enable SeDebugPrivilege, and disable it again
 * before they end. Nothing is ever terminated, written or created but a
 * suspended child of this program's own, should CreateProcess of a native
 * image ever start one (native: it is terminated at once).
 *
 * Sections (run all with no argument, or one by name):
 *
 *   procs      NtQuerySystemInformation(SystemProcessInformation) and the
 *              ToolHelp snapshot: the System process (pid 8), smss.exe,
 *              csrss.exe and winlogon.exe: how many of each, each one's
 *              parent (System for smss, smss for the other two), its base
 *              priority, and whether it runs more than one thread
 *   cmdline    with SeDebugPrivilege: smss's, csrss's and winlogon's
 *              process parameters read through ReadProcessMemory: the
 *              command line, the image path, the current directory, and
 *              their environments (which of a fixed list of names each
 *              holds, and its SystemRoot)
 *   access     OpenProcess on smss.exe and csrss.exe with
 *              PROCESS_QUERY_INFORMATION and with PROCESS_TERMINATE alone,
 *              without and with SeDebugPrivilege enabled (the handles are
 *              only closed)
 *   images     the PE headers of system32's smss.exe, csrss.exe and
 *              winlogon.exe, read from the files: subsystem, image base,
 *              and the DLLs smss and csrss import
 *   smkey      the Session Manager key's own values by name (BootExecute,
 *              CriticalSectionTimeout, ExcludeFromKnownDlls, GlobalFlag,
 *              Initial Command, LicensedProcessors, ObjectDirectories,
 *              PendingFileRenameOperations, ProtectionMode,
 *              RegisteredProcessors) and its DOS Devices subkey's
 *   smenv      its Environment subkey's values by name
 *   knownkey   its KnownDLLs subkey: every value, sorted by name
 *   subsys     its SubSystems subkey's values, and Memory Management's
 *              PagingFiles (its type, and the shape of its first string)
 *   startopts  Control's SystemStartOptions and SystemBootDevice: their
 *              types, and the boot device's ARC form
 *   rootdir    NtOpenDirectoryObject and NtQueryDirectoryObject of \: the
 *              type of each of a fixed list of names; the DosDevices and
 *              SystemRoot links' targets
 *   knowndir   \KnownDlls: the DLLs F2K ships, each a Section; the
 *              KnownDllPath link's target
 *   knownall   \KnownDlls whole, sorted by name, with types
 *   windir     \Windows: ApiPort, SbApiPort, WindowStations
 *   dosdir     \??: the drive and device names, their types; C:'s target
 *   dosdev     QueryDosDeviceA (and W) of C:, NUL, AUX, PRN, PIPE,
 *              MAILSLOT, UNC, COM1, LPT1 and a name no device has; a
 *              buffer too short; the whole list
 *   native     CreateProcessA and W of system32's smss.exe and csrss.exe
 *   initreg    NtInitializeRegistry(REG_INIT_BOOT_SM), smss's own call,
 *              made a second time
 *   environ    this program's environment: the variables Windows 2000's
 *              Session Manager and logon put there (OS,
 *              NUMBER_OF_PROCESSORS, PROCESSOR_ARCHITECTURE, Os2LibPath,
 *              TEMP, TMP, windir, ComSpec, SystemRoot, SystemDrive,
 *              PATHEXT)
 *
 * The native calls (NtOpenDirectoryObject, NtQueryDirectoryObject,
 * NtOpenSymbolicLinkObject, NtQuerySymbolicLinkObject, NtClose,
 * NtQuerySystemInformation, NtQueryInformationProcess,
 * NtInitializeRegistry) and QueryDosDeviceA/W are reached through
 * GetProcAddress, so the program loads where an export is missing, and
 * their structures are declared here from public documentation (Nebbett's
 * Windows NT/2000 Native API Reference), MSVC 6's headers having none.
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat sminfo):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% sminfo.c advapi32.lib
 */

#include "../common/f2kt.h"
#include <tlhelp32.h>
#include <stdlib.h>

/* --- what MSVC 6's headers lack ------------------------------------ */

/* UNICODE_STRING. */
typedef struct {
    USHORT Length;
    USHORT MaximumLength;
    WCHAR *Buffer;
} ustring_t;

/* OBJECT_ATTRIBUTES. */
typedef struct {
    ULONG Length;
    HANDLE RootDirectory;
    ustring_t *ObjectName;
    ULONG Attributes;
    PVOID SecurityDescriptor;
    PVOID SecurityQualityOfService;
} objattr_t;

/* OBJECT_DIRECTORY_INFORMATION: NtQueryDirectoryObject's entries. */
typedef struct {
    ustring_t Name;
    ustring_t TypeName;
} dirinfo_t;

/* PROCESS_BASIC_INFORMATION, NtQueryInformationProcess's class 0. */
typedef struct {
    LONG ExitStatus;
    PVOID PebBaseAddress;
    ULONG AffinityMask;
    LONG BasePriority;
    ULONG UniqueProcessId;
    ULONG InheritedFromUniqueProcessId;
} basic_t;

/* SYSTEM_PROCESS_INFORMATION's head (the toolhelp fixture declares the
 * whole of it). */
typedef struct {
    ULONG NextEntryOffset;              /* 0x00 */
    ULONG NumberOfThreads;              /* 0x04 */
    ULONG Reserved1[6];                 /* 0x08 */
    LARGE_INTEGER CreateTime;           /* 0x20 */
    LARGE_INTEGER UserTime;             /* 0x28 */
    LARGE_INTEGER KernelTime;           /* 0x30 */
    ustring_t ImageName;                /* 0x38 */
    LONG BasePriority;                  /* 0x40 */
    ULONG UniqueProcessId;              /* 0x44 */
    ULONG InheritedFromUniqueProcessId; /* 0x48 */
} sys_process_t;

#define OBJ_CASE_INSENSITIVE 0x40
#define DIRECTORY_QUERY 0x0001
#define DIRECTORY_TRAVERSE 0x0002
#define SYMBOLIC_LINK_QUERY 0x0001
#define NO_MORE_ENTRIES ((LONG)0x8000001A)
#define INFO_LENGTH_MISMATCH ((LONG)0xC0000004)
#define SYSTEM_PROCESS_INFO 5
#define PROCESS_BASIC_INFO 0
#define REG_INIT_BOOT_SM 0

/* RTL_USER_PROCESS_PARAMETERS: the offsets read, and the flag saying its
 * pointers are addresses (normalized), not offsets from its start. */
#define PP_FLAGS 0x08
#define PP_CURDIR 0x24
#define PP_IMAGE 0x38
#define PP_CMDLINE 0x40
#define PP_ENVIRONMENT 0x48
#define PP_HEAD 0x4C
#define PP_NORMALIZED 0x01
/* The PEB's ProcessParameters. */
#define PEB_PARAMS 0x10

typedef LONG (WINAPI *open_object_fn)(HANDLE *, ACCESS_MASK, objattr_t *);
typedef LONG (WINAPI *query_dir_fn)(HANDLE, PVOID, ULONG, BOOLEAN, BOOLEAN, PULONG, PULONG);
typedef LONG (WINAPI *query_link_fn)(HANDLE, ustring_t *, PULONG);
typedef LONG (WINAPI *close_fn)(HANDLE);
typedef LONG (WINAPI *query_system_fn)(ULONG, PVOID, ULONG, PULONG);
typedef LONG (WINAPI *query_process_fn)(HANDLE, ULONG, PVOID, ULONG, PULONG);
typedef LONG (WINAPI *init_registry_fn)(USHORT);
typedef DWORD (WINAPI *query_dos_a_fn)(LPCSTR, LPSTR, DWORD);
typedef DWORD (WINAPI *query_dos_w_fn)(LPCWSTR, LPWSTR, DWORD);

static open_object_fn open_dir;         /* NtOpenDirectoryObject */
static query_dir_fn query_dir;          /* NtQueryDirectoryObject */
static open_object_fn open_link;        /* NtOpenSymbolicLinkObject */
static query_link_fn query_link;        /* NtQuerySymbolicLinkObject */
static close_fn nt_close;               /* NtClose */
static query_system_fn query_system;    /* NtQuerySystemInformation */
static query_process_fn query_process;  /* NtQueryInformationProcess */
static init_registry_fn init_registry;  /* NtInitializeRegistry */
static query_dos_a_fn query_dos_a;      /* QueryDosDeviceA */
static query_dos_w_fn query_dos_w;      /* QueryDosDeviceW */

static char windir[MAX_PATH];           /* GetWindowsDirectoryA's */
static char sysdir[MAX_PATH];           /* GetSystemDirectoryA's */
static DWORD self_pid;

/* --- helpers ------------------------------------------------------- */

static void resolve(void)
{
    HMODULE nt = GetModuleHandleA("ntdll.dll");
    HMODULE k32 = GetModuleHandleA("kernel32.dll");

    open_dir = (open_object_fn)GetProcAddress(nt, "NtOpenDirectoryObject");
    query_dir = (query_dir_fn)GetProcAddress(nt, "NtQueryDirectoryObject");
    open_link = (open_object_fn)GetProcAddress(nt, "NtOpenSymbolicLinkObject");
    query_link = (query_link_fn)GetProcAddress(nt, "NtQuerySymbolicLinkObject");
    nt_close = (close_fn)GetProcAddress(nt, "NtClose");
    query_system = (query_system_fn)GetProcAddress(nt, "NtQuerySystemInformation");
    query_process = (query_process_fn)GetProcAddress(nt, "NtQueryInformationProcess");
    init_registry = (init_registry_fn)GetProcAddress(nt, "NtInitializeRegistry");
    query_dos_a = (query_dos_a_fn)GetProcAddress(k32, "QueryDosDeviceA");
    query_dos_w = (query_dos_w_fn)GetProcAddress(k32, "QueryDosDeviceW");
    GetWindowsDirectoryA(windir, MAX_PATH);
    GetSystemDirectoryA(sysdir, MAX_PATH);
    self_pid = GetCurrentProcessId();
}

/* `s` with every occurrence of the Windows directory, in any case,
 * replaced by "<windir>". Rotates through a few buffers. */
static const char *subst(const char *s)
{
    static char bufs[4][1024];
    static int next;
    char *b = bufs[next++ & 3];
    int wlen = lstrlenA(windir);
    int n = 0;

    while (*s != '\0' && n < (int)sizeof bufs[0] - 10) {
        if (wlen > 0 && _strnicmp(s, windir, wlen) == 0) {
            memcpy(b + n, "<windir>", 8);
            n += 8;
            s += wlen;
        } else {
            b[n++] = *s++;
        }
    }
    b[n] = '\0';
    return b;
}

/* A counted wide string as bytes (as ws() prints it) into `out`. */
static void narrow(const WCHAR *s, int units, char *out, int size)
{
    lstrcpynA(out, wsn(s, units), size);
}

/* The final component of a path. */
static const char *base_name(const char *path)
{
    const char *b = path;
    const char *p;

    for (p = path; *p != '\0'; p++) {
        if (*p == '\\' || *p == '/') {
            b = p + 1;
        }
    }
    return b;
}

static void init_attr(objattr_t *oa, ustring_t *name, HANDLE root, const WCHAR *text)
{
    name->Length = (USHORT)(lstrlenW(text) * sizeof(WCHAR));
    name->MaximumLength = (USHORT)(name->Length + sizeof(WCHAR));
    name->Buffer = (WCHAR *)text;
    oa->Length = sizeof *oa;
    oa->RootDirectory = root;
    oa->ObjectName = name;
    oa->Attributes = OBJ_CASE_INSENSITIVE;
    oa->SecurityDescriptor = NULL;
    oa->SecurityQualityOfService = NULL;
}

/* --- the object namespace ------------------------------------------ */

#define MAX_ENTRIES 512

typedef struct {
    char name[80];
    char type[40];
} entry_t;

static entry_t entries[MAX_ENTRIES];
static int entry_count;
static HANDLE listed_dir;

static int entry_order(const void *a, const void *b)
{
    return _stricmp(((const entry_t *)a)->name, ((const entry_t *)b)->name);
}

/* Open directory `path` and read all its entries into entries[], one at
 * a time (ReturnSingleEntry). Prints the open's status and the status the
 * listing ends with; the directory stays open in listed_dir (closed by
 * close_listed). */
static int list_dir(const WCHAR *path)
{
    static BYTE buf[2048];
    objattr_t oa;
    ustring_t name;
    ULONG context = 0;
    ULONG length = 0;
    LONG st;
    BOOLEAN restart = TRUE;
    dirinfo_t *info;

    entry_count = 0;
    listed_dir = NULL;
    if (open_dir == NULL || query_dir == NULL) {
        line("NtOpenDirectoryObject or NtQueryDirectoryObject: no such export");
        return 0;
    }
    init_attr(&oa, &name, NULL, path);
    st = open_dir(&listed_dir, DIRECTORY_QUERY | DIRECTORY_TRAVERSE, &oa);
    line("NtOpenDirectoryObject(%s): status 0x%08lX", ws(path), (ULONG)st);
    if (st < 0) {
        listed_dir = NULL;
        return 0;
    }
    for (;;) {
        memset(buf, 0, sizeof buf);
        st = query_dir(listed_dir, buf, sizeof buf, TRUE, restart, &context, &length);
        restart = FALSE;
        if (st != 0 || entry_count == MAX_ENTRIES) {
            break;
        }
        info = (dirinfo_t *)buf;
        narrow(info->Name.Buffer, info->Name.Length / 2, entries[entry_count].name,
               sizeof entries[0].name);
        narrow(info->TypeName.Buffer, info->TypeName.Length / 2, entries[entry_count].type,
               sizeof entries[0].type);
        entry_count++;
    }
    line("NtQueryDirectoryObject: the listing ends with 0x%08lX, at least one entry %s",
         (ULONG)st, yesno(entry_count > 0));
    return 1;
}

static void close_listed(void)
{
    if (listed_dir != NULL && nt_close != NULL) {
        nt_close(listed_dir);
    }
    listed_dir = NULL;
}

/* One fixed name of the last listing: its type, or absent. */
static void show_entry(const char *name)
{
    int i;

    for (i = 0; i < entry_count; i++) {
        if (_stricmp(entries[i].name, name) == 0) {
            line("entry %s: %s", name, entries[i].type);
            return;
        }
    }
    line("entry %s: absent", name);
}

/* A symbolic link's target, `name` relative to `root` (NULL: a full
 * path), into `out`; returns its status. */
static LONG link_target(HANDLE root, const WCHAR *path, char *out, int size)
{
    WCHAR target[512];
    objattr_t oa;
    ustring_t name;
    ustring_t value;
    HANDLE h = NULL;
    ULONG length = 0;
    LONG st;

    out[0] = '\0';
    if (open_link == NULL || query_link == NULL) {
        lstrcpynA(out, "(no such export)", size);
        return -1;
    }
    init_attr(&oa, &name, root, path);
    st = open_link(&h, SYMBOLIC_LINK_QUERY, &oa);
    if (st < 0) {
        return st;
    }
    value.Length = 0;
    value.MaximumLength = sizeof target;
    value.Buffer = target;
    st = query_link(h, &value, &length);
    if (st >= 0) {
        narrow(target, value.Length / 2, out, size);
    }
    if (nt_close != NULL) {
        nt_close(h);
    }
    return st;
}

static void show_link(HANDLE root, const char *label, const WCHAR *path)
{
    char target[512];
    LONG st = link_target(root, path, target, sizeof target);

    if (st < 0) {
        line("link %s: status 0x%08lX", label, (ULONG)st);
    } else {
        line("link %s -> %s", label, subst(target));
    }
}

/* --- processes ----------------------------------------------------- */

typedef struct {
    const char *name;
    int count;              /* how many, this program left out */
    DWORD pid;
    DWORD parent;
    LONG base;
    ULONG threads;
} proc_t;

static proc_t procs[] = {
    { "System", 0, 0, 0, 0, 0 },
    { "smss.exe", 0, 0, 0, 0, 0 },
    { "csrss.exe", 0, 0, 0, 0, 0 },
    { "winlogon.exe", 0, 0, 0, 0, 0 },
};

#define P_SYSTEM 0
#define P_SMSS 1
#define P_CSRSS 2
#define P_WINLOGON 3
#define P_COUNT 4

/* Fill procs[] from NtQuerySystemInformation(SystemProcessInformation). */
static int scan_processes(void)
{
    ULONG size = 0x40000;
    BYTE *buf = NULL;
    ULONG length = 0;
    LONG st = INFO_LENGTH_MISMATCH;
    sys_process_t *p;
    char name[80];
    int i;

    for (i = 0; i < P_COUNT; i++) {
        procs[i].count = 0;
    }
    if (query_system == NULL) {
        line("NtQuerySystemInformation: no such export");
        return 0;
    }
    while (st == INFO_LENGTH_MISMATCH && size <= 0x800000) {
        buf = (BYTE *)HeapAlloc(GetProcessHeap(), 0, size);
        if (buf == NULL) {
            break;
        }
        st = query_system(SYSTEM_PROCESS_INFO, buf, size, &length);
        if (st == INFO_LENGTH_MISMATCH) {
            HeapFree(GetProcessHeap(), 0, buf);
            buf = NULL;
            size *= 2;
        }
    }
    if (buf == NULL || st < 0) {
        line("NtQuerySystemInformation(SystemProcessInformation): status 0x%08lX", (ULONG)st);
        if (buf != NULL) {
            HeapFree(GetProcessHeap(), 0, buf);
        }
        return 0;
    }
    p = (sys_process_t *)buf;
    for (;;) {
        narrow(p->ImageName.Buffer, p->ImageName.Length / 2, name, sizeof name);
        for (i = 0; i < P_COUNT; i++) {
            if (p->UniqueProcessId != self_pid && _stricmp(base_name(name), procs[i].name) == 0) {
                procs[i].count++;
                procs[i].pid = p->UniqueProcessId;
                procs[i].parent = p->InheritedFromUniqueProcessId;
                procs[i].base = p->BasePriority;
                procs[i].threads = p->NumberOfThreads;
            }
        }
        if (p->NextEntryOffset == 0) {
            break;
        }
        p = (sys_process_t *)((BYTE *)p + p->NextEntryOffset);
    }
    HeapFree(GetProcessHeap(), 0, buf);
    return 1;
}

/* Whether `pid` is one of procs[]'s, and which, by name. */
static const char *proc_name(DWORD pid)
{
    int i;

    for (i = 0; i < P_COUNT; i++) {
        if (procs[i].count > 0 && procs[i].pid == pid) {
            return procs[i].name;
        }
    }
    return "another";
}

/* Enable or disable a privilege in the process token; prints the
 * adjustment when `print`. */
static void set_privilege(const char *privilege, BOOL enable, int print)
{
    HANDLE token;
    TOKEN_PRIVILEGES tp;
    BOOL ok;

    arm();
    if (!OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &token)) {
        line("OpenProcessToken: ret=0 err=%s", leif(1));
        return;
    }
    memset(&tp, 0, sizeof tp);
    tp.PrivilegeCount = 1;
    LookupPrivilegeValueA(NULL, privilege, &tp.Privileges[0].Luid);
    tp.Privileges[0].Attributes = enable ? SE_PRIVILEGE_ENABLED : 0;
    arm();
    ok = AdjustTokenPrivileges(token, FALSE, &tp, 0, NULL, NULL);
    if (print) {
        line("AdjustTokenPrivileges(%s %s): ret=%d err=%s", privilege,
             enable ? "enabled" : "disabled", ok, leif(ok == 0));
    }
    CloseHandle(token);
}

/* Whether the process token holds a privilege, and whether it is enabled. */
static void show_privilege(const char *privilege)
{
    HANDLE token;
    BYTE buf[2048];
    TOKEN_PRIVILEGES *tp = (TOKEN_PRIVILEGES *)buf;
    LUID luid;
    DWORD length = 0;
    DWORD i;
    int held = 0;
    int enabled = 0;

    if (!OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &token)) {
        return;
    }
    LookupPrivilegeValueA(NULL, privilege, &luid);
    if (GetTokenInformation(token, TokenPrivileges, buf, sizeof buf, &length)) {
        for (i = 0; i < tp->PrivilegeCount; i++) {
            if (tp->Privileges[i].Luid.LowPart == luid.LowPart
                && tp->Privileges[i].Luid.HighPart == luid.HighPart) {
                held = 1;
                enabled = (tp->Privileges[i].Attributes & SE_PRIVILEGE_ENABLED) != 0;
            }
        }
    }
    line("%s: held %s, enabled %s", privilege, yesno(held), yesno(enabled));
    CloseHandle(token);
}

/* --- the registry -------------------------------------------------- */

#define SHOW_FULL 0
#define SHOW_TYPE 1

#define SM_KEY "SYSTEM\\CurrentControlSet\\Control\\Session Manager"

static const char *type_name(DWORD type)
{
    static char other[24];

    switch (type) {
    case REG_NONE: return "REG_NONE";
    case REG_SZ: return "REG_SZ";
    case REG_EXPAND_SZ: return "REG_EXPAND_SZ";
    case REG_BINARY: return "REG_BINARY";
    case REG_DWORD: return "REG_DWORD";
    case REG_MULTI_SZ: return "REG_MULTI_SZ";
    }
    sprintf(other, "type %lu", type);
    return other;
}

/* A value's data as printed: a DWORD in hex, a string quoted, a
 * MULTI_SZ's strings each quoted ("(empty)" for none), anything else by
 * its size. Paths under the Windows directory print with <windir>. */
static const char *value_text(DWORD type, const BYTE *data, DWORD size)
{
    static char b[1024];
    const char *s;
    int n = 0;

    b[0] = '\0';
    switch (type) {
    case REG_DWORD:
        sprintf(b, "0x%08lX", size >= 4 ? *(const DWORD *)data : 0);
        break;
    case REG_SZ:
    case REG_EXPAND_SZ:
        _snprintf(b, sizeof b - 1, "\"%s\"", subst((const char *)data));
        b[sizeof b - 1] = '\0';
        break;
    case REG_MULTI_SZ:
        for (s = (const char *)data; *s != '\0' && n < (int)sizeof b - 300; s += lstrlenA(s) + 1) {
            n += _snprintf(b + n, sizeof b - 1 - n, "%s\"%s\"", n > 0 ? " " : "", subst(s));
        }
        if (n == 0) {
            lstrcpyA(b, "(empty)");
        }
        break;
    default:
        sprintf(b, "%lu bytes", size);
        break;
    }
    return b;
}

/* One value by name: absent (RegQueryValueExA's answer), or its type and,
 * for SHOW_FULL, its data. */
static void show_value(HKEY key, const char *label, const char *name, int mode)
{
    BYTE data[2048];
    DWORD type = 0;
    DWORD size = sizeof data - 2;
    LONG r;

    r = RegQueryValueExA(key, name, NULL, &type, data, &size);
    if (r != ERROR_SUCCESS) {
        line("%s: absent ret=%ld", label, r);
        return;
    }
    data[size] = 0;
    data[size + 1] = 0;
    if (mode == SHOW_TYPE) {
        line("%s: %s", label, type_name(type));
    } else {
        line("%s: %s %s", label, type_name(type), value_text(type, data, size));
    }
}

/* Open HKLM\<path> for reading, printing a failure. */
static HKEY open_key(const char *path)
{
    HKEY key = NULL;
    LONG r = RegOpenKeyExA(HKEY_LOCAL_MACHINE, path, 0, KEY_READ, &key);

    if (r != ERROR_SUCCESS) {
        line("RegOpenKeyExA(HKLM\\%s): ret=%ld", path, r);
        return NULL;
    }
    return key;
}

/* --- remote process parameters ------------------------------------- */

static int read_remote(HANDLE process, DWORD address, void *buf, DWORD size)
{
    DWORD done = 0;

    return ReadProcessMemory(process, (LPCVOID)address, buf, size, &done) && done == size;
}

/* A UNICODE_STRING of the parameters block at `params`, read from
 * `process`, into `out`. */
static int remote_string(HANDLE process, const BYTE *head, DWORD params, int at, char *out, int size)
{
    WCHAR text[1024];
    USHORT length = *(const USHORT *)(head + at);
    DWORD buffer = *(const DWORD *)(head + at + 4);

    out[0] = '\0';
    if ((*(const DWORD *)(head + PP_FLAGS) & PP_NORMALIZED) == 0 && buffer != 0) {
        buffer += params;
    }
    if (length > sizeof text) {
        length = sizeof text;
    }
    if (length == 0) {
        return 1;
    }
    if (!read_remote(process, buffer, text, length)) {
        return 0;
    }
    narrow(text, length / 2, out, size);
    return 1;
}

/* The names whose presence each environment prints. */
static const char *const env_names[] = {
    "Path", "SystemRoot", "windir", "ComSpec", "OS", "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE", "TEMP", "SystemDrive", NULL
};

/* An environment block read from `process` at `address`: which of
 * env_names it holds, and its SystemRoot. */
static void show_remote_environment(HANDLE process, const char *who, DWORD address)
{
    static WCHAR env[16384];
    char held[512];
    char entry[512];
    char root[512];
    DWORD got = 0;
    const WCHAR *w;
    int i;
    int n = 0;
    int found;

    memset(env, 0, sizeof env);
    while (got < sizeof env - 1024 && read_remote(process, address + got, (BYTE *)env + got, 1024)) {
        got += 1024;
        for (w = env; (BYTE *)(w + 1) < (BYTE *)env + got; w++) {
            if (w[0] == 0 && w[1] == 0) {
                break;
            }
        }
        if ((BYTE *)(w + 1) < (BYTE *)env + got) {
            break;
        }
    }
    if (got == 0) {
        arm();
        line("%s environment: ReadProcessMemory failed err=%s", who, leif(1));
        return;
    }
    root[0] = '\0';
    held[0] = '\0';
    for (i = 0; env_names[i] != NULL; i++) {
        found = 0;
        for (w = env; *w != 0; w += lstrlenW(w) + 1) {
            narrow(w, -1, entry, sizeof entry);
            if (_strnicmp(entry, env_names[i], lstrlenA(env_names[i])) == 0
                && entry[lstrlenA(env_names[i])] == '=') {
                found = 1;
                if (i == 1) {
                    lstrcpynA(root, entry + lstrlenA(env_names[i]) + 1, sizeof root);
                }
            }
        }
        n += _snprintf(held + n, sizeof held - 1 - n, "%s%s %s", n > 0 ? ", " : "", env_names[i],
                       yesno(found));
    }
    line("%s environment: %s", who, held);
    line("%s SystemRoot=%s", who, subst(root));
}

static void show_parameters(int which)
{
    HANDLE process;
    basic_t basic;
    BYTE head[PP_HEAD];
    DWORD params = 0;
    char text[1024];
    const char *who = procs[which].name;
    LONG st;

    if (procs[which].count == 0) {
        line("%s: not listed", who);
        return;
    }
    arm();
    process = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, FALSE, procs[which].pid);
    if (process == NULL) {
        line("%s: OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ) failed err=%s", who, leif(process == NULL));
        return;
    }
    st = query_process != NULL ? query_process(process, PROCESS_BASIC_INFO, &basic, sizeof basic, NULL) : -1;
    if (st < 0 || !read_remote(process, (DWORD)basic.PebBaseAddress + PEB_PARAMS, &params, 4)
        || !read_remote(process, params, head, sizeof head)) {
        arm();
        line("%s: its process parameters unread (status 0x%08lX) err=%s", who, (ULONG)st, leif(1));
        CloseHandle(process);
        return;
    }
    line("%s: parameters normalized %s", who, yesno((*(DWORD *)(head + PP_FLAGS) & PP_NORMALIZED) != 0));
    if (remote_string(process, head, params, PP_CMDLINE, text, sizeof text)) {
        line("%s command line: %s", who, subst(text));
    }
    if (remote_string(process, head, params, PP_IMAGE, text, sizeof text)) {
        line("%s image path: %s", who, subst(text));
    }
    if (remote_string(process, head, params, PP_CURDIR, text, sizeof text)) {
        line("%s current directory: %s", who, subst(text));
    }
    show_remote_environment(process, who, *(DWORD *)(head + PP_ENVIRONMENT));
    CloseHandle(process);
}

/* --- PE images ----------------------------------------------------- */

/* The whole of system32's `name`, from the heap (NULL, printed, if it
 * cannot be read). */
static BYTE *read_image(const char *name, DWORD *size)
{
    char path[MAX_PATH];
    HANDLE h;
    BYTE *buf;
    DWORD done = 0;

    _snprintf(path, sizeof path - 1, "%s\\%s", sysdir, name);
    path[sizeof path - 1] = '\0';
    arm();
    h = CreateFileA(path, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, 0, NULL);
    if (h == INVALID_HANDLE_VALUE) {
        line("%s: open failed err=%s", name, leif(h == INVALID_HANDLE_VALUE));
        return NULL;
    }
    *size = GetFileSize(h, NULL);
    buf = (BYTE *)HeapAlloc(GetProcessHeap(), HEAP_ZERO_MEMORY, *size + 16);
    if (buf == NULL || !ReadFile(h, buf, *size, &done, NULL) || done != *size) {
        line("%s: read failed", name);
        if (buf != NULL) {
            HeapFree(GetProcessHeap(), 0, buf);
        }
        CloseHandle(h);
        return NULL;
    }
    CloseHandle(h);
    return buf;
}

/* A relative virtual address as a file offset (0: in no section). */
static DWORD file_offset(const BYTE *image, DWORD size, const IMAGE_NT_HEADERS *nt, DWORD rva)
{
    const IMAGE_SECTION_HEADER *s = (const IMAGE_SECTION_HEADER *)((const BYTE *)&nt->OptionalHeader
                                                                     + nt->FileHeader.SizeOfOptionalHeader);
    WORD i;
    DWORD extent;

    for (i = 0; i < nt->FileHeader.NumberOfSections; i++, s++) {
        if ((const BYTE *)(s + 1) > image + size) {
            return 0;
        }
        extent = s->SizeOfRawData > s->Misc.VirtualSize ? s->SizeOfRawData : s->Misc.VirtualSize;
        if (rva >= s->VirtualAddress && rva < s->VirtualAddress + extent) {
            return rva - s->VirtualAddress + s->PointerToRawData;
        }
    }
    return 0;
}

static void show_image(const char *name, int imports)
{
    DWORD size = 0;
    BYTE *image = read_image(name, &size);
    const IMAGE_DOS_HEADER *dos;
    const IMAGE_NT_HEADERS *nt;
    const IMAGE_IMPORT_DESCRIPTOR *d;
    DWORD at;
    DWORD dll;
    char list[512];
    char lower[64];
    int n = 0;
    int i;

    if (image == NULL) {
        return;
    }
    dos = (const IMAGE_DOS_HEADER *)image;
    if (size < 0x200 || dos->e_magic != IMAGE_DOS_SIGNATURE || (DWORD)dos->e_lfanew > size - sizeof *nt) {
        line("%s: no PE header", name);
        HeapFree(GetProcessHeap(), 0, image);
        return;
    }
    nt = (const IMAGE_NT_HEADERS *)(image + dos->e_lfanew);
    line("%s: subsystem %u, image base 0x%08lX", name, nt->OptionalHeader.Subsystem,
         nt->OptionalHeader.ImageBase);
    if (imports) {
        list[0] = '\0';
        at = file_offset(image, size, nt,
                         nt->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT].VirtualAddress);
        for (d = (const IMAGE_IMPORT_DESCRIPTOR *)(image + at);
             at != 0 && (const BYTE *)(d + 1) <= image + size && d->Name != 0; d++) {
            dll = file_offset(image, size, nt, d->Name);
            if (dll == 0 || dll >= size) {
                break;
            }
            lstrcpynA(lower, (const char *)(image + dll), sizeof lower);
            for (i = 0; lower[i] != '\0'; i++) {
                if (lower[i] >= 'A' && lower[i] <= 'Z') {
                    lower[i] = (char)(lower[i] - 'A' + 'a');
                }
            }
            n += _snprintf(list + n, sizeof list - 1 - n, " %s", lower);
        }
        line("%s imports:%s", name, n > 0 ? list : " (none)");
    }
    HeapFree(GetProcessHeap(), 0, image);
}

/* --- sections ------------------------------------------------------ */

static void sec_procs(void)
{
    HANDLE snap;
    PROCESSENTRY32 pe;
    BOOL more;
    int i;

    if (!scan_processes()) {
        return;
    }
    line("System: listed %s, pid 8 %s", yesno(procs[P_SYSTEM].count == 1), yesno(procs[P_SYSTEM].pid == 8));
    for (i = P_SMSS; i < P_COUNT; i++) {
        if (procs[i].count == 0) {
            line("%s: instances 0", procs[i].name);
            continue;
        }
        line("%s: instances %d, parent %s, base priority %ld, more than one thread %s", procs[i].name,
             procs[i].count, proc_name(procs[i].parent), procs[i].base, yesno(procs[i].threads > 1));
    }
    arm();
    snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
    if (snap == INVALID_HANDLE_VALUE) {
        line("CreateToolhelp32Snapshot: failed err=%s", leif(snap == INVALID_HANDLE_VALUE));
        return;
    }
    pe.dwSize = sizeof pe;
    for (more = Process32First(snap, &pe); more; more = Process32Next(snap, &pe)) {
        for (i = P_SMSS; i < P_COUNT; i++) {
            if (pe.th32ProcessID != self_pid && _stricmp(base_name(pe.szExeFile), procs[i].name) == 0) {
                line("Process32 %s: parent %s, pcPriClassBase %ld, more than one thread %s", procs[i].name,
                     proc_name(pe.th32ParentProcessID), pe.pcPriClassBase, yesno(pe.cntThreads > 1));
            }
        }
    }
    CloseHandle(snap);
}

static void sec_cmdline(void)
{
    int i;

    if (!scan_processes()) {
        return;
    }
    set_privilege(SE_DEBUG_NAME, TRUE, 1);
    for (i = P_SMSS; i < P_COUNT; i++) {
        show_parameters(i);
    }
    set_privilege(SE_DEBUG_NAME, FALSE, 0);
}

static void open_rights(int which, DWORD access, const char *right)
{
    HANDLE h;

    if (procs[which].count == 0) {
        line("OpenProcess(%s, %s): not listed", procs[which].name, right);
        return;
    }
    arm();
    h = OpenProcess(access, FALSE, procs[which].pid);
    line("OpenProcess(%s, %s): opened %s err=%s", procs[which].name, right, yesno(h != NULL), leif(h == NULL));
    if (h != NULL) {
        CloseHandle(h);
    }
}

static void sec_access(void)
{
    int pass;

    if (!scan_processes()) {
        return;
    }
    show_privilege(SE_DEBUG_NAME);
    for (pass = 0; pass < 2; pass++) {
        if (pass == 1) {
            set_privilege(SE_DEBUG_NAME, TRUE, 1);
        }
        open_rights(P_SMSS, PROCESS_QUERY_INFORMATION, "PROCESS_QUERY_INFORMATION");
        open_rights(P_SMSS, PROCESS_TERMINATE, "PROCESS_TERMINATE");
        open_rights(P_CSRSS, PROCESS_QUERY_INFORMATION, "PROCESS_QUERY_INFORMATION");
        open_rights(P_CSRSS, PROCESS_TERMINATE, "PROCESS_TERMINATE");
    }
    set_privilege(SE_DEBUG_NAME, FALSE, 1);
}

static void sec_images(void)
{
    show_image("smss.exe", 1);
    show_image("csrss.exe", 1);
    show_image("winlogon.exe", 0);
}

static void sec_smkey(void)
{
    static const char *const names[] = {
        "BootExecute", "CriticalSectionTimeout", "ExcludeFromKnownDlls", "GlobalFlag",
        "Initial Command", "ObjectDirectories", "PendingFileRenameOperations", "ProtectionMode", NULL
    };
    static const char *const devices[] = { "AUX", "MAILSLOT", "NUL", "PIPE", "PRN", "UNC", NULL };
    char label[64];
    HKEY key = open_key(SM_KEY);
    int i;

    if (key == NULL) {
        return;
    }
    for (i = 0; names[i] != NULL; i++) {
        show_value(key, names[i], names[i], SHOW_FULL);
    }
    show_value(key, "LicensedProcessors", "LicensedProcessors", SHOW_TYPE);
    show_value(key, "RegisteredProcessors", "RegisteredProcessors", SHOW_TYPE);
    RegCloseKey(key);
    key = open_key(SM_KEY "\\DOS Devices");
    if (key == NULL) {
        return;
    }
    for (i = 0; devices[i] != NULL; i++) {
        _snprintf(label, sizeof label - 1, "DOS Devices\\%s", devices[i]);
        label[sizeof label - 1] = '\0';
        show_value(key, label, devices[i], SHOW_FULL);
    }
    RegCloseKey(key);
}

static void sec_smenv(void)
{
    static const char *const full[] = {
        "ComSpec", "NUMBER_OF_PROCESSORS", "OS", "Os2LibPath", "PATHEXT", "PROCESSOR_ARCHITECTURE",
        "TEMP", "TMP", "windir", NULL
    };
    static const char *const typed[] = {
        "Path", "PROCESSOR_IDENTIFIER", "PROCESSOR_LEVEL", "PROCESSOR_REVISION", NULL
    };
    HKEY key = open_key(SM_KEY "\\Environment");
    int i;

    if (key == NULL) {
        return;
    }
    for (i = 0; full[i] != NULL; i++) {
        show_value(key, full[i], full[i], SHOW_FULL);
    }
    for (i = 0; typed[i] != NULL; i++) {
        show_value(key, typed[i], typed[i], SHOW_TYPE);
    }
    RegCloseKey(key);
}

typedef struct {
    char name[64];
    DWORD type;
    char data[MAX_PATH];
} kvalue_t;

static int kvalue_order(const void *a, const void *b)
{
    return _stricmp(((const kvalue_t *)a)->name, ((const kvalue_t *)b)->name);
}

static void sec_knownkey(void)
{
    static kvalue_t values[64];
    HKEY key = open_key(SM_KEY "\\KnownDLLs");
    DWORD index;
    DWORD name_size;
    DWORD data_size;
    int count = 0;
    int i;

    if (key == NULL) {
        return;
    }
    for (index = 0; count < 64; index++) {
        name_size = sizeof values[0].name;
        data_size = sizeof values[0].data - 2;
        memset(&values[count], 0, sizeof values[0]);
        if (RegEnumValueA(key, index, values[count].name, &name_size, NULL, &values[count].type,
                          (BYTE *)values[count].data, &data_size) != ERROR_SUCCESS) {
            break;
        }
        count++;
    }
    RegCloseKey(key);
    qsort(values, count, sizeof values[0], kvalue_order);
    line("KnownDLLs: %d values", count);
    for (i = 0; i < count; i++) {
        line("%s: %s %s", values[i].name, type_name(values[i].type),
             value_text(values[i].type, (const BYTE *)values[i].data, lstrlenA(values[i].data) + 1));
    }
}

static void sec_subsys(void)
{
    static const char *const names[] = { "Debug", "Kmode", "Optional", "Os2", "Posix", "Required", "Windows", NULL };
    BYTE data[2048];
    DWORD type = 0;
    DWORD size = sizeof data - 2;
    HKEY key = open_key(SM_KEY "\\SubSystems");
    char *s;
    char *end;
    int i;
    int shaped;

    if (key == NULL) {
        return;
    }
    for (i = 0; names[i] != NULL; i++) {
        show_value(key, names[i], names[i], SHOW_FULL);
    }
    RegCloseKey(key);
    key = open_key(SM_KEY "\\Memory Management");
    if (key == NULL) {
        return;
    }
    memset(data, 0, sizeof data);
    if (RegQueryValueExA(key, "PagingFiles", NULL, &type, data, &size) != ERROR_SUCCESS) {
        line("PagingFiles: absent");
        RegCloseKey(key);
        return;
    }
    /* The first string: a path, a blank, a number, a blank, a number. */
    s = (char *)data;
    end = strchr(s, ' ');
    shaped = end != NULL && _strnicmp(s, "C:\\pagefile.sys ", 16) == 0;
    if (shaped) {
        strtoul(end + 1, &end, 10);
        shaped = *end == ' ';
    }
    if (shaped) {
        strtoul(end + 1, &end, 10);
        shaped = *end == '\0';
    }
    line("PagingFiles: %s, the first C:\\pagefile.sys and two sizes %s", type_name(type), yesno(shaped));
    RegCloseKey(key);
}

static void sec_startopts(void)
{
    char data[512];
    DWORD type = 0;
    DWORD size = sizeof data - 1;
    HKEY key = open_key("SYSTEM\\CurrentControlSet\\Control");

    if (key == NULL) {
        return;
    }
    show_value(key, "SystemStartOptions", "SystemStartOptions", SHOW_TYPE);
    show_value(key, "SystemBootDevice", "SystemBootDevice", SHOW_TYPE);
    memset(data, 0, sizeof data);
    if (RegQueryValueExA(key, "SystemBootDevice", NULL, &type, (BYTE *)data, &size) == ERROR_SUCCESS) {
        line("SystemBootDevice starts multi(0)disk(0)rdisk(0)partition(: %s",
             yesno(_strnicmp(data, "multi(0)disk(0)rdisk(0)partition(", 33) == 0));
    }
    RegCloseKey(key);
}

static void sec_rootdir(void)
{
    static const char *const names[] = {
        "??", "ArcName", "BaseNamedObjects", "Callback", "DbgSsApiPort", "DbgUiApiPort", "Device",
        "DosDevices", "Driver", "FileSystem", "KnownDlls", "ObjectTypes", "RPC Control", "SmApiPort",
        "SystemRoot", "Windows", NULL
    };
    char target[512];
    int i;
    int len;
    LONG st;

    if (!list_dir(L"\\")) {
        return;
    }
    for (i = 0; names[i] != NULL; i++) {
        show_entry(names[i]);
    }
    show_link(listed_dir, "\\DosDevices", L"DosDevices");
    st = link_target(listed_dir, L"SystemRoot", target, sizeof target);
    if (st < 0) {
        line("link \\SystemRoot: status 0x%08lX", (ULONG)st);
    } else {
        len = lstrlenA(target) - lstrlenA(base_name(windir));
        line("link \\SystemRoot: starts \\Device\\ %s, ends with the Windows directory's name %s",
             yesno(_strnicmp(target, "\\Device\\", 8) == 0),
             yesno(len > 0 && target[len - 1] == '\\' && _stricmp(target + len, base_name(windir)) == 0));
    }
    close_listed();
}

static void sec_knowndir(void)
{
    static const char *const names[] = {
        "advapi32.dll", "comdlg32.dll", "gdi32.dll", "imagehlp.dll", "kernel32.dll", "ole32.dll",
        "oleaut32.dll", "rpcrt4.dll", "shell32.dll", "user32.dll", "version.dll", NULL
    };
    int i;

    if (!list_dir(L"\\KnownDlls")) {
        return;
    }
    for (i = 0; names[i] != NULL; i++) {
        show_entry(names[i]);
    }
    show_entry("KnownDllPath");
    show_link(listed_dir, "KnownDllPath", L"KnownDllPath");
    close_listed();
}

static void sec_knownall(void)
{
    int i;

    if (!list_dir(L"\\KnownDlls")) {
        return;
    }
    qsort(entries, entry_count, sizeof entries[0], entry_order);
    line("\\KnownDlls: %d entries", entry_count);
    for (i = 0; i < entry_count; i++) {
        line("%s: %s", entries[i].name, entries[i].type);
    }
    close_listed();
}

static void sec_windir(void)
{
    if (!list_dir(L"\\Windows")) {
        return;
    }
    show_entry("ApiPort");
    show_entry("SbApiPort");
    show_entry("WindowStations");
    close_listed();
}

static void sec_dosdir(void)
{
    static const char *const names[] = { "AUX", "C:", "MAILSLOT", "NUL", "PIPE", "PRN", "UNC", NULL };
    char target[512];
    LONG st;
    int i;

    if (!list_dir(L"\\??")) {
        return;
    }
    for (i = 0; names[i] != NULL; i++) {
        show_entry(names[i]);
    }
    st = link_target(listed_dir, L"C:", target, sizeof target);
    if (st < 0) {
        line("link C:: status 0x%08lX", (ULONG)st);
    } else {
        line("link C:: starts \\Device\\HarddiskVolume %s", yesno(_strnicmp(target, "\\Device\\HarddiskVolume", 22) == 0));
    }
    close_listed();
}

static void dos_a(const char *name)
{
    char buf[1024];
    DWORD r;

    memset(buf, 0, sizeof buf);
    arm();
    r = query_dos_a(name, buf, sizeof buf);
    if (r == 0) {
        line("QueryDosDeviceA(%s): ret=0 err=%s", name, leif(r == 0));
    } else if (strcmp(name, "C:") == 0) {
        line("QueryDosDeviceA(%s): ret=len+2 %s err=%s, starts \\Device\\HarddiskVolume %s", name,
             yesno(r == (DWORD)lstrlenA(buf) + 2), leif(r == 0), yesno(_strnicmp(buf, "\\Device\\HarddiskVolume", 22) == 0));
    } else if (strcmp(name, "COM1") == 0 || strcmp(name, "LPT1") == 0) {
        line("QueryDosDeviceA(%s): found, starts \\Device\\ %s", name, yesno(_strnicmp(buf, "\\Device\\", 8) == 0));
    } else {
        line("QueryDosDeviceA(%s): ret=%lu err=%s %s", name, r, leif(r == 0), buf);
    }
}

static void sec_dosdev(void)
{
    static const char *const names[] = {
        "C:", "NUL", "AUX", "PRN", "PIPE", "MAILSLOT", "UNC", "COM1", "LPT1", "F2KNONE", NULL
    };
    static char all[65536];
    WCHAR wbuf[256];
    char buf[8];
    const char *s;
    DWORD r;
    int i;
    int c = 0;
    int nul = 0;
    int pipe = 0;

    if (query_dos_a == NULL || query_dos_w == NULL) {
        line("QueryDosDeviceA or QueryDosDeviceW: no such export");
        return;
    }
    for (i = 0; names[i] != NULL; i++) {
        dos_a(names[i]);
    }
    memset(wbuf, 0, sizeof wbuf);
    arm();
    r = query_dos_w(L"NUL", wbuf, 256);
    line("QueryDosDeviceW(NUL): ret=%lu err=%s %s", r, leif(r == 0), ws(wbuf));
    arm();
    r = query_dos_w(L"F2KNONE", wbuf, 256);
    line("QueryDosDeviceW(F2KNONE): ret=%lu err=%s", r, leif(r == 0));
    arm();
    r = query_dos_a("NUL", buf, 5);
    line("QueryDosDeviceA(NUL) into 5 characters: ret=%lu err=%s", r, leif(r == 0));
    arm();
    r = query_dos_a(NULL, all, sizeof all);
    for (s = all; r > 0 && *s != '\0' && s < all + sizeof all; s += lstrlenA(s) + 1) {
        c |= _stricmp(s, "C:") == 0;
        nul |= _stricmp(s, "NUL") == 0;
        pipe |= _stricmp(s, "PIPE") == 0;
    }
    line("QueryDosDeviceA(NULL): nonzero %s err=%s, lists C: %s, NUL %s, PIPE %s", yesno(r > 0), leif(r == 0),
         yesno(c), yesno(nul), yesno(pipe));
}

static void create_native(const char *name)
{
    char path[MAX_PATH];
    WCHAR wpath[MAX_PATH];
    STARTUPINFOA si;
    STARTUPINFOW siw;
    PROCESS_INFORMATION pi;
    BOOL ok;

    _snprintf(path, sizeof path - 1, "%s\\%s", sysdir, name);
    path[sizeof path - 1] = '\0';
    MultiByteToWideChar(CP_ACP, 0, path, -1, wpath, MAX_PATH);
    memset(&si, 0, sizeof si);
    si.cb = sizeof si;
    memset(&siw, 0, sizeof siw);
    siw.cb = sizeof siw;
    arm();
    ok = CreateProcessA(path, path, NULL, NULL, FALSE, CREATE_SUSPENDED, NULL, NULL, &si, &pi);
    line("CreateProcessA(%s): ret=%d err=%s", name, ok, leif(ok == 0));
    if (ok) {
        TerminateProcess(pi.hProcess, 1);
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
    }
    arm();
    ok = CreateProcessW(wpath, wpath, NULL, NULL, FALSE, CREATE_SUSPENDED, NULL, NULL, &siw, &pi);
    line("CreateProcessW(%s): ret=%d err=%s", name, ok, leif(ok == 0));
    if (ok) {
        TerminateProcess(pi.hProcess, 1);
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
    }
}

static void sec_native(void)
{
    create_native("smss.exe");
    create_native("csrss.exe");
}

static void sec_initreg(void)
{
    LONG st;

    if (init_registry == NULL) {
        line("NtInitializeRegistry: no such export");
        return;
    }
    st = init_registry(REG_INIT_BOOT_SM);
    line("NtInitializeRegistry(REG_INIT_BOOT_SM) a second time: status 0x%08lX", (ULONG)st);
}

static void sec_environ(void)
{
    static const char *const full[] = {
        "OS", "NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE", "Os2LibPath", "windir", "ComSpec",
        "SystemRoot", "SystemDrive", "PATHEXT", NULL
    };
    static const char *const present[] = { "TEMP", "TMP", NULL };
    char value[1024];
    DWORD r;
    int i;

    for (i = 0; full[i] != NULL; i++) {
        arm();
        r = GetEnvironmentVariableA(full[i], value, sizeof value);
        if (r == 0 || r >= sizeof value) {
            line("%s: absent err=%s", full[i], leif(r == 0));
        } else {
            line("%s=%s", full[i], subst(value));
        }
    }
    for (i = 0; present[i] != NULL; i++) {
        r = GetEnvironmentVariableA(present[i], value, sizeof value);
        line("%s: present %s", present[i], yesno(r > 0 && r < sizeof value));
    }
}

/* --- main ---------------------------------------------------------- */

static const section_t sections[] = {
    { "procs", sec_procs, F2KT_ALWAYS },
    { "cmdline", sec_cmdline, F2KT_ALWAYS },
    { "access", sec_access, F2KT_ALWAYS },
    { "images", sec_images, F2KT_ALWAYS },
    { "smkey", sec_smkey, F2KT_ALWAYS },
    { "smenv", sec_smenv, F2KT_ALWAYS },
    { "knownkey", sec_knownkey, F2KT_ALWAYS },
    { "subsys", sec_subsys, F2KT_ALWAYS },
    { "startopts", sec_startopts, F2KT_ALWAYS },
    { "rootdir", sec_rootdir, F2KT_ALWAYS },
    { "knowndir", sec_knowndir, F2KT_ALWAYS },
    { "knownall", sec_knownall, F2KT_ALWAYS },
    { "windir", sec_windir, F2KT_ALWAYS },
    { "dosdir", sec_dosdir, F2KT_ALWAYS },
    { "dosdev", sec_dosdev, F2KT_ALWAYS },
    { "native", sec_native, F2KT_ALWAYS },
    { "initreg", sec_initreg, F2KT_ALWAYS },
    { "environ", sec_environ, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    SetErrorMode(SEM_NOGPFAULTERRORBOX | SEM_FAILCRITICALERRORS);
    resolve();
    return run_sections("sminfo", sections, argc, argv);
}
