/*
 * csrinfo - what a Win32 program can see of the Win32 subsystem server,
 * csrss.exe: the process itself, ntdll's client side of it, the read-only
 * shared section every client maps, the API numbers kernel32 and user32
 * send, the console's window, hard errors and DOS device names.
 *
 * The fixture leads F2K's csrss plan (.scratch/plans/csrss.md, slice C0):
 * F2K runs no csrss yet, so every block but `exports` waits for one of its
 * slices. Each section's comment names the book question (the plan's section 9.2) its
 * capture settles.
 *
 * The program is named csrinfo.exe, not csrss.exe, so that it is never
 * taken for the subsystem server; it still leaves its own entry out of
 * the listing by its process id.
 *
 * ntdll's Csr* exports, NtQuerySystemInformation, NtQueryInformationProcess
 * and NtRaiseHardError, advapi32's token calls and the kernel32 and user32
 * calls MSVC 6's libraries may lack are reached through GetProcAddress, so
 * the program loads wherever kernel32, user32 and ntdll do. The native
 * structures are declared here from public documentation (Nebbett's
 * Windows NT/2000 Native API Reference, ReactOS's csrss headers for the
 * capture buffer and the API message), MSVC 6's headers having none.
 *
 * Nothing machine-specific prints: no process or thread id, handle or
 * window value. Addresses print only where Windows 2000 fixes them (the
 * shared section's base, as spawn prints the PEB's); other places print
 * as offsets or relations ("inside the view"). A path prints with the
 * Windows directory as <windir>.
 *
 * Sections (run all with no argument, or one by name; harderr only when
 * named):
 *
 *   list     NtQuerySystemInformation(SystemProcessInformation): smss.exe
 *            and csrss.exe listed once each, csrss's parent smss, the
 *            listing's order (smss, csrss, this program), csrss's base
 *            priority, its thread count as a band and its threads' base
 *            priorities; OpenProcess of csrss without and with
 *            SeDebugPrivilege; through that handle, csrss's command line
 *            and its modules in load order (book questions 1, 11, 15)
 *   exports  GetProcAddress of ntdll's 13 Csr* exports by name and by
 *            ordinal (7 to 19), of XP's CsrGetProcessId and
 *            CsrCaptureMessageMultiUnicodeStringsInPlace (absent), of
 *            NtRaiseHardError and NtSetDefaultHardErrorPort; kernel32's
 *            GetConsoleWindow, DefineDosDeviceA/W, QueryDosDeviceA/W and
 *            XP's AttachConsole
 *   peb      the PEB's ReadOnlySharedMemoryBase, ReadOnlySharedMemoryHeap
 *            and ReadOnlyStaticServerData (PEB+0x4C, 0x50, 0x54 on
 *            Windows 2000: +0x2C is KernelCallbackTable); VirtualQuery of
 *            the view and its size; the four servers' static data slots;
 *            BASE_STATIC_SERVER_DATA's first strings against
 *            GetWindowsDirectoryW and GetSystemDirectoryW and its version
 *            words; KUSER_SHARED_DATA's NtSystemRoot; csrss's own PEB+0x4C
 *            and its view's protection (book questions 7, 13)
 *   capture  CsrAllocateCaptureBuffer(2, 100): the header's fields and the
 *            region it lies in (the port heap, not the shared section);
 *            CsrAllocateMessagePointer of 10 bytes and of 0;
 *            CsrCaptureMessageBuffer; CsrCaptureMessageString;
 *            CsrFreeCaptureBuffer; CsrCaptureTimeout; CsrProbeForRead and
 *            CsrProbeForWrite's exceptions
 *   api      CsrClientCallServer by hand: BasepSetProcessShutdownParam
 *            (0x1000C) and BasepGetProcessShutdownParam (0x1000D) against
 *            kernel32's Set/GetProcessShutdownParameters, the reply's
 *            header (lengths, type, sender); an unknown basesrv API
 *            (0x10063), an unknown server (0x000F0000), an unknown csrsrv
 *            API (0x00000063); CsrIdentifyAlertableThread and CsrNewThread
 *            (book questions 4, 5)
 *   sends    the API numbers kernel32 and user32 send, recorded by
 *            replacing their import of CsrClientCallServer with a
 *            recorder that calls it on: CreateThread with the thread run to
 *            its end, GetTempFileNameA with uUnique 0, Set/Get-
 *            ProcessShutdownParameters, DefineDosDeviceA, QueryDosDeviceA,
 *            CreateFileA of CONOUT$, GetConsoleMode, GetConsoleTitleA,
 *            CloseHandle of the console handle, EndTask(NULL); then
 *            ExitProcess's, printed from the recorder as the process ends
 *            (book questions 4, 6, 12, 14)
 *   conwin   GetConsoleWindow: a window, its class, its process and thread
 *            (csrss's); the desktop window's process; a child with a
 *            console of its own (CREATE_NEW_CONSOLE): whether its console
 *            window's thread is csrss's and the same as this console's
 *            (book questions 1, 2)
 *   harderr  NtRaiseHardError(STATUS_ACCESS_VIOLATION) with OptionOk and
 *            OptionOkCancel, MessageBoxA with MB_SERVICE_NOTIFICATION,
 *            NtRaiseHardError under SetErrorMode(SEM_FAILCRITICALERRORS),
 *            with HARDERROR_OVERRIDE_ERRORMODE, and under
 *            SEM_NOGPFAULTERRORBOX: the response, and the box: its
 *            process, caption, text, buttons (book question 9)
 *   dosdev   DefineDosDeviceA of F2KX three times (two DOS paths and a raw
 *            target: a stack), QueryDosDeviceA after each, a short buffer,
 *            DDD_REMOVE_DEFINITION of the newest, DDD_EXACT_MATCH_ON_REMOVE
 *            of the oldest and of a target never defined, the last removed
 *            and once more; a name with a backslash; the W forms; a free
 *            drive letter defined and removed, with and without
 *            DDD_NO_BROADCAST_SYSTEM: the WM_DEVICECHANGE (and any
 *            WM_SETTINGCHANGE) a hidden top-level window receives
 *            (book question 14)
 *
 * Nothing waits for a person. harderr's boxes are pressed by the program:
 * each call runs on a worker thread while the main thread looks, every
 * 100 ms, for a new top-level dialog window (class #32770, not there
 * before the call), records it and posts it the command of the button to
 * press (WM_CLOSE should the box outlast the command 2 s). A box never
 * found within 5 s, or a call still blocked 5 s after its box went, stops
 * the section with a line saying so (the call is left blocked; the process
 * ends with the section), so the capture never hangs: the owner closes a
 * box left on the screen by hand. harderr is named-only, so a run with no
 * argument shows no box. conwin's child opens a console window for its
 * short life; dosdev's drive letter is the highest free one and is
 * removed before the section ends.
 *
 * Every wait is bounded; the section runs in well under 10 s.
 */

#include "../common/f2kt.h"
#include <stdlib.h>

/* --- what MSVC 6's headers lack ------------------------------------ */

typedef LONG status_t;                  /* NTSTATUS */

/* UNICODE_STRING and STRING (winternl.h). */
typedef struct {
    USHORT Length;
    USHORT MaximumLength;
    WCHAR *Buffer;
} ustring_t;

typedef struct {
    USHORT Length;
    USHORT MaximumLength;
    CHAR *Buffer;
} astring_t;

/* CLIENT_ID: the process's id, then the thread's. */
typedef struct {
    ULONG UniqueProcess;
    ULONG UniqueThread;
} client_id_t;

/* SYSTEM_THREAD_INFORMATION (Nebbett's SYSTEM_THREADS), 0x40 bytes. */
typedef struct {
    LARGE_INTEGER KernelTime;           /* 0x00 */
    LARGE_INTEGER UserTime;             /* 0x08 */
    LARGE_INTEGER CreateTime;           /* 0x10 */
    ULONG WaitTime;                     /* 0x18 */
    PVOID StartAddress;                 /* 0x1C */
    client_id_t ClientId;               /* 0x20 */
    LONG Priority;                      /* 0x28 */
    LONG BasePriority;                  /* 0x2C */
    ULONG ContextSwitches;              /* 0x30 */
    ULONG ThreadState;                  /* 0x34 */
    ULONG WaitReason;                   /* 0x38 */
} sys_thread_t;

/* SYSTEM_PROCESS_INFORMATION (Nebbett's SYSTEM_PROCESSES for Windows
 * 2000), as toolhelp declares it: 0xB8 bytes, its threads after it. */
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
    ULONG HandleCount;                  /* 0x4C */
    ULONG Reserved2[26];                /* 0x50: SessionId, VM and I/O counters */
} sys_process_t;                        /* 0xB8 */

/* PROCESS_BASIC_INFORMATION, NtQueryInformationProcess's class 0. */
typedef struct {
    LONG ExitStatus;
    BYTE *PebBaseAddress;
    ULONG AffinityMask;
    LONG BasePriority;
    ULONG UniqueProcessId;
    ULONG InheritedFromUniqueProcessId;
} basic_info_t;

/* PORT_MESSAGE, 0x18 bytes. */
typedef struct {
    USHORT DataLength;
    USHORT TotalLength;
    USHORT Type;
    USHORT DataInfoOffset;
    client_id_t ClientId;
    ULONG MessageId;
    ULONG ClientViewSize;
} port_message_t;

/* CSR_API_MSG: the port message, then the CSR header, then the API's own
 * message (u). Basesrv's shutdown parameter messages are two ULONGs. */
typedef struct {
    port_message_t h;                   /* 0x00 */
    void *CaptureBuffer;                /* 0x18 */
    ULONG ApiNumber;                    /* 0x1C */
    LONG ReturnValue;                   /* 0x20 */
    ULONG Reserved;                     /* 0x24 */
    ULONG u[64];                        /* 0x28 */
} csr_msg_t;

/* The capture buffer's header (CSR_CAPTURE_HEADER): its size, the buffer
 * it follows, the count of message pointers, the free space's start, then
 * one offset per message pointer. */
typedef struct {
    ULONG Length;
    void *RelatedCaptureBuffer;
    ULONG CountMessagePointers;
    BYTE *FreeSpace;
    ULONG MessagePointerOffsets[1];
} capture_header_t;

/* The exports. */
typedef status_t (WINAPI *query_system_fn)(ULONG, PVOID, ULONG, PULONG);
typedef status_t (WINAPI *query_process_fn)(HANDLE, ULONG, PVOID, ULONG, PULONG);
typedef status_t (WINAPI *raise_hard_error_fn)(status_t, ULONG, ULONG, ULONG *, ULONG, ULONG *);
typedef status_t (WINAPI *csr_call_fn)(csr_msg_t *, void *, ULONG, ULONG);
typedef capture_header_t *(WINAPI *csr_alloc_fn)(ULONG, ULONG);
typedef ULONG (WINAPI *csr_alloc_pointer_fn)(capture_header_t *, ULONG, void **);
typedef void (WINAPI *csr_capture_buffer_fn)(capture_header_t *, void *, ULONG, void **);
typedef void (WINAPI *csr_capture_string_fn)(capture_header_t *, const char *, ULONG, ULONG, astring_t *);
typedef void (WINAPI *csr_free_fn)(capture_header_t *);
typedef LARGE_INTEGER *(WINAPI *csr_timeout_fn)(LONG, LARGE_INTEGER *);
typedef void (WINAPI *csr_probe_fn)(void *, ULONG, ULONG);
typedef status_t (WINAPI *csr_status_fn)(void);
typedef HWND (WINAPI *console_window_fn)(void);
typedef BOOL (WINAPI *end_task_fn)(HWND, BOOL, BOOL);
typedef BOOL (WINAPI *open_token_fn)(HANDLE, DWORD, HANDLE *);
typedef BOOL (WINAPI *adjust_privileges_fn)(HANDLE, BOOL, TOKEN_PRIVILEGES *, DWORD, TOKEN_PRIVILEGES *, DWORD *);

static query_system_fn query_system;
static query_process_fn query_process;
static raise_hard_error_fn raise_hard_error;
static csr_call_fn csr_call;
static csr_alloc_fn csr_alloc;
static csr_alloc_pointer_fn csr_alloc_pointer;
static csr_capture_buffer_fn csr_capture_buffer;
static csr_capture_string_fn csr_capture_string;
static csr_free_fn csr_free;
static csr_timeout_fn csr_timeout;
static csr_probe_fn csr_probe_read;
static csr_probe_fn csr_probe_write;
static csr_status_fn csr_identify_alertable;
static csr_status_fn csr_new_thread;
static console_window_fn console_window;
static end_task_fn end_task;

static HMODULE ntdll;
static HMODULE k32;
static HMODULE u32;
static DWORD self_pid;
static char self_path[MAX_PATH];

#define SYSTEM_PROCESS_INFO 5
#define INFO_LENGTH_MISMATCH ((status_t)0xC0000004)
#define STATUS_ACCESS_VIOLATION_ ((status_t)0xC0000005)
#define HARDERROR_OVERRIDE_ERRORMODE 0x10000000
#define OPTION_OK 1
#define OPTION_OK_CANCEL 2
#define SERVICE_NOTIFICATION 0x00200000L    /* MB_SERVICE_NOTIFICATION, NT 4 and later */
#define SE_DEBUG 20                         /* SeDebugPrivilege's LUID */
#define KUSER_NT_SYSTEM_ROOT ((const WCHAR *)0x7FFE0030)
#ifndef DDD_NO_BROADCAST_SYSTEM
#define DDD_NO_BROADCAST_SYSTEM 0x00000008
#endif
#ifndef WM_DEVICECHANGE
#define WM_DEVICECHANGE 0x0219
#endif
#ifndef WM_SETTINGCHANGE
#define WM_SETTINGCHANGE 0x001A
#endif
#define CONKID_EVENT "F2KCsrssConKidGo"
#define CONKID_TITLE "F2K csrss conkid"

/* --- the process listing ------------------------------------------- */

static BYTE *chain;
static ULONG chain_size;

static void free_chain(void)
{
    if (chain != NULL) {
        VirtualFree(chain, 0, MEM_RELEASE);
    }
    chain = NULL;
    chain_size = 0;
}

/* The listing into a buffer of 64 KiB, doubled while too small (up to
 * 16 MiB). Returns the call's status, -1 with no buffer or no export. */
static status_t query_chain(void)
{
    ULONG size = 64 * 1024;
    ULONG len;
    status_t status = -1;

    free_chain();
    if (query_system == NULL) {
        return -1;
    }
    while (size <= 16 * 1024 * 1024) {
        chain = (BYTE *)VirtualAlloc(NULL, size, MEM_COMMIT, PAGE_READWRITE);
        if (chain == NULL) {
            return -1;
        }
        chain_size = size;
        len = 0;
        status = query_system(SYSTEM_PROCESS_INFO, chain, size, &len);
        if (status != INFO_LENGTH_MISMATCH) {
            return status;
        }
        free_chain();
        size *= 2;
    }
    return status;
}

/* The entry after `p` (the first for NULL), or NULL at the end or where an
 * entry would leave the buffer. */
static sys_process_t *chain_next(sys_process_t *p)
{
    ULONG at;
    sys_process_t *e;

    if (p == NULL) {
        at = 0;
    } else if (p->NextEntryOffset == 0) {
        return NULL;
    } else {
        at = (ULONG)((BYTE *)p - chain) + p->NextEntryOffset;
    }
    if (chain == NULL || at >= chain_size || chain_size - at < sizeof(sys_process_t)) {
        return NULL;
    }
    e = (sys_process_t *)(chain + at);
    if (e->NumberOfThreads > (chain_size - at - sizeof(sys_process_t)) / sizeof(sys_thread_t)) {
        return NULL;
    }
    return e;
}

static sys_thread_t *threads_of(sys_process_t *p)
{
    return (sys_thread_t *)(p + 1);
}

/* Whether an entry's image name is `name` (ASCII), in any case. */
static int name_is(const sys_process_t *p, const char *name)
{
    USHORT n = (USHORT)(p->ImageName.Length / 2);
    USHORT i;
    WCHAR a, b;

    if (p->ImageName.Buffer == NULL || n != strlen(name)) {
        return 0;
    }
    for (i = 0; i < n; i++) {
        a = p->ImageName.Buffer[i];
        b = (WCHAR)(unsigned char)name[i];
        if (a >= 'A' && a <= 'Z') {
            a = (WCHAR)(a - 'A' + 'a');
        }
        if (b >= 'A' && b <= 'Z') {
            b = (WCHAR)(b - 'A' + 'a');
        }
        if (a != b) {
            return 0;
        }
    }
    return 1;
}

/* The listing's system csrss.exe (any csrss.exe but this program), or
 * NULL; `count` gets how many there are. Needs a current chain. */
static sys_process_t *find_csrss(int *count)
{
    sys_process_t *p;
    sys_process_t *found = NULL;
    int n = 0;

    for (p = chain_next(NULL); p != NULL; p = chain_next(p)) {
        if (p->UniqueProcessId != self_pid && name_is(p, "csrss.exe")) {
            n++;
            found = p;
        }
    }
    if (count != NULL) {
        *count = n;
    }
    return found;
}

/* The system csrss's process id, from a fresh listing (0 if none). */
static DWORD csrss_pid(void)
{
    sys_process_t *c;
    DWORD pid = 0;

    if (query_chain() == 0) {
        c = find_csrss(NULL);
        if (c != NULL) {
            pid = c->UniqueProcessId;
        }
    }
    free_chain();
    return pid;
}

/* Whether `tid` is one of the system csrss's threads (a fresh listing). */
static int csrss_thread(DWORD tid)
{
    sys_process_t *c;
    ULONG i;
    int found = 0;

    if (tid != 0 && query_chain() == 0) {
        c = find_csrss(NULL);
        for (i = 0; c != NULL && i < c->NumberOfThreads; i++) {
            if (threads_of(c)[i].ClientId.UniqueThread == tid) {
                found = 1;
            }
        }
    }
    free_chain();
    return found;
}

/* --- csrss opened for reading -------------------------------------- */

/* Enable SeDebugPrivilege in the process token. Returns whether
 * AdjustTokenPrivileges succeeded. */
static int enable_debug(void)
{
    HMODULE adv = LoadLibraryA("advapi32.dll");
    open_token_fn open_token;
    adjust_privileges_fn adjust;
    HANDLE token;
    TOKEN_PRIVILEGES tp;
    int ok = 0;

    if (adv == NULL) {
        return 0;
    }
    open_token = (open_token_fn)GetProcAddress(adv, "OpenProcessToken");
    adjust = (adjust_privileges_fn)GetProcAddress(adv, "AdjustTokenPrivileges");
    if (open_token == NULL || adjust == NULL) {
        return 0;
    }
    if (!open_token(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &token)) {
        return 0;
    }
    tp.PrivilegeCount = 1;
    tp.Privileges[0].Luid.LowPart = SE_DEBUG;
    tp.Privileges[0].Luid.HighPart = 0;
    tp.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
    ok = adjust(token, FALSE, &tp, sizeof tp, NULL, NULL) && GetLastError() == ERROR_SUCCESS;
    CloseHandle(token);
    return ok;
}

/* The system csrss opened for query and read, SeDebugPrivilege enabled
 * first; NULL if it cannot be. */
static HANDLE open_csrss(void)
{
    DWORD pid = csrss_pid();

    if (pid == 0) {
        return NULL;
    }
    enable_debug();
    return OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, FALSE, pid);
}

/* The PEB's address in a process, or NULL. */
static BYTE *peb_of(HANDLE process)
{
    basic_info_t bi;
    ULONG len;

    if (query_process == NULL) {
        return NULL;
    }
    memset(&bi, 0, sizeof bi);
    if (query_process(process, 0, &bi, sizeof bi, &len) != 0) {
        return NULL;
    }
    return bi.PebBaseAddress;
}

static int read_at(HANDLE process, const void *at, void *into, DWORD size)
{
    DWORD got = 0;

    return ReadProcessMemory(process, at, into, size, &got) && got == size;
}

/* A wide string read from another process, up to `max` units. */
static int read_ustring(HANDLE process, const ustring_t *s, WCHAR *into, int max)
{
    int n = s->Length / 2;

    if (n >= max) {
        n = max - 1;
    }
    if (s->Buffer == NULL || !read_at(process, s->Buffer, into, (DWORD)n * 2)) {
        into[0] = 0;
        return 0;
    }
    into[n] = 0;
    return 1;
}

/* A wide string as printed, with the Windows directory's prefix as
 * <windir> (matched in any case). */
static const char *wpath(const WCHAR *s)
{
    static char buf[1100];
    WCHAR win[MAX_PATH];
    UINT n = GetWindowsDirectoryW(win, MAX_PATH);

    if (n != 0 && n < MAX_PATH && _wcsnicmp(s, win, n) == 0) {
        _snprintf(buf, sizeof buf - 1, "<windir>%s", ws(s + n));
    } else {
        _snprintf(buf, sizeof buf - 1, "%s", ws(s));
    }
    buf[sizeof buf - 1] = '\0';
    return buf;
}

/* --- list ---------------------------------------------------------- */

static void print_priorities(sys_process_t *c)
{
    LONG seen[32];
    int n = 0;
    int i, j;
    ULONG t;
    LONG v;
    char buf[256];
    int at = 0;

    for (t = 0; t < c->NumberOfThreads; t++) {
        v = threads_of(c)[t].BasePriority;
        for (i = 0; i < n && seen[i] != v; i++) {
        }
        if (i == n && n < 32) {
            seen[n++] = v;
        }
    }
    for (i = 1; i < n; i++) {
        for (j = i; j > 0 && seen[j - 1] > seen[j]; j--) {
            v = seen[j];
            seen[j] = seen[j - 1];
            seen[j - 1] = v;
        }
    }
    buf[0] = '\0';
    for (i = 0; i < n && at < (int)sizeof buf - 8; i++) {
        at += sprintf(buf + at, " %ld", seen[i]);
    }
    line("csrss's threads' base priorities, distinct, ascending:%s", buf);
}

/* csrss's command line and modules, read through its PEB. */
static void print_insides(HANDLE h)
{
    BYTE *peb = peb_of(h);
    BYTE *params;
    BYTE *ldr;
    BYTE *head;
    BYTE *at;
    BYTE entry[0x34];
    ustring_t cmd;
    ustring_t name;
    WCHAR text[1024];
    char mods[900];
    int used = 0;
    int i, k;

    if (peb == NULL || !read_at(h, peb + 0x10, &params, 4) || !read_at(h, params + 0x40, &cmd, sizeof cmd)) {
        line("csrss's PEB: not read");
        return;
    }
    if ((ULONG)cmd.Buffer < (ULONG)params) {
        cmd.Buffer = (WCHAR *)(params + (ULONG)cmd.Buffer);   /* not normalized */
    }
    read_ustring(h, &cmd, text, 1024);
    line("csrss's command line: %s", wpath(text));

    if (!read_at(h, peb + 0x0C, &ldr, 4) || !read_at(h, ldr + 0x0C, &at, 4)) {
        line("csrss's modules: not read");
        return;
    }
    head = ldr + 0x0C;
    mods[0] = '\0';
    for (i = 0; i < 64 && at != head; i++) {
        if (!read_at(h, at, entry, sizeof entry)) {
            break;
        }
        memcpy(&name, entry + 0x2C, sizeof name);
        read_ustring(h, &name, text, 64);
        for (k = 0; text[k] != 0; k++) {
            if (text[k] >= 'a' && text[k] <= 'z') {
                text[k] = (WCHAR)(text[k] - 'a' + 'A');
            }
        }
        used += _snprintf(mods + used, sizeof mods - used - 1, " %s", ws(text));
        if (used >= (int)sizeof mods - 70) {
            break;
        }
        memcpy(&at, entry, 4);
    }
    line("csrss's modules in load order:%s", mods);
}

static void sec_list(void)
{
    sys_process_t *p;
    sys_process_t *smss = NULL;
    sys_process_t *csrss = NULL;
    int n_smss = 0;
    int n_csrss = 0;
    int i = 0;
    int i_smss = -1;
    int i_csrss = -1;
    int i_self = -1;
    status_t status;
    HANDLE h;
    DWORD pid;

    status = query_chain();
    if (status != 0) {
        line("NtQuerySystemInformation(SystemProcessInformation): status=0x%08lX", (unsigned long)status);
        return;
    }
    for (p = chain_next(NULL); p != NULL; p = chain_next(p), i++) {
        if (p->UniqueProcessId == self_pid) {
            i_self = i;
        } else if (name_is(p, "smss.exe")) {
            n_smss++;
            smss = p;
            i_smss = i;
        } else if (name_is(p, "csrss.exe")) {
            n_csrss++;
            csrss = p;
            i_csrss = i;
        }
    }
    line("smss.exe listed: %d time(s)", n_smss);
    line("csrss.exe listed, this program aside: %d time(s)", n_csrss);
    if (smss == NULL || csrss == NULL) {
        free_chain();
        return;
    }
    line("csrss's parent is smss: %s", yesno(csrss->InheritedFromUniqueProcessId == smss->UniqueProcessId));
    line("listed in the order smss, csrss, this program: %s", yesno(i_smss < i_csrss && i_csrss < i_self));
    line("csrss's base priority: %ld", csrss->BasePriority);
    line("csrss's threads: at least 2 %s", yesno(csrss->NumberOfThreads >= 2));
    print_priorities(csrss);
    pid = csrss->UniqueProcessId;
    free_chain();

    arm();
    h = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, FALSE, pid);
    line("OpenProcess(csrss, query and read), SeDebugPrivilege disabled: a handle %s err=%s", yesno(h != NULL), leif(h == NULL));
    if (h != NULL) {
        CloseHandle(h);
    }
    line("SeDebugPrivilege enabled: %s", yesno(enable_debug()));
    arm();
    h = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, FALSE, pid);
    line("OpenProcess(csrss, query and read), SeDebugPrivilege enabled: a handle %s err=%s", yesno(h != NULL), leif(h == NULL));
    if (h == NULL) {
        return;
    }
    print_insides(h);
    CloseHandle(h);
}

/* --- exports ------------------------------------------------------- */

/* ntdll's Csr* exports in Windows 2000 (5.0.2195), ordinals 7 to 19. */
static const char *const csr_exports[] = {
    "CsrAllocateCaptureBuffer", "CsrAllocateMessagePointer", "CsrCaptureMessageBuffer",
    "CsrCaptureMessageString", "CsrCaptureTimeout", "CsrClientCallServer",
    "CsrClientConnectToServer", "CsrFreeCaptureBuffer", "CsrIdentifyAlertableThread",
    "CsrNewThread", "CsrProbeForRead", "CsrProbeForWrite", "CsrSetPriorityClass", NULL
};

static void absent(HMODULE dll, const char *dll_name, const char *name)
{
    FARPROC f;

    arm();
    f = GetProcAddress(dll, name);
    line("%s!%s: %s err=%s", dll_name, name, f != NULL ? "found" : "NULL", leif(f == NULL));
}

static void sec_exports(void)
{
    int i;
    int found = 0;
    int same = 0;
    FARPROC by_name;

    for (i = 0; csr_exports[i] != NULL; i++) {
        by_name = GetProcAddress(ntdll, csr_exports[i]);
        if (by_name != NULL) {
            found++;
        } else {
            line("  %s: NULL", csr_exports[i]);
        }
        if (by_name != NULL && GetProcAddress(ntdll, (LPCSTR)(DWORD)(7 + i)) == by_name) {
            same++;
        }
    }
    line("ntdll's 13 Csr* exports by name: %d found", found);
    line("by ordinal 7 to 19, each its name's in alphabetical order: %d of 13", same);
    absent(ntdll, "ntdll", "CsrGetProcessId");
    absent(ntdll, "ntdll", "CsrCaptureMessageMultiUnicodeStringsInPlace");
    absent(ntdll, "ntdll", "NtRaiseHardError");
    absent(ntdll, "ntdll", "NtSetDefaultHardErrorPort");
    absent(k32, "kernel32", "GetConsoleWindow");
    absent(k32, "kernel32", "AttachConsole");
    absent(k32, "kernel32", "DefineDosDeviceA");
    absent(k32, "kernel32", "DefineDosDeviceW");
    absent(k32, "kernel32", "QueryDosDeviceA");
    absent(k32, "kernel32", "QueryDosDeviceW");
}

/* --- peb ----------------------------------------------------------- */

static ULONG view_base;
static ULONG view_size;

static int in_view(const void *p)
{
    return (ULONG)p >= view_base && (ULONG)p - view_base < view_size;
}

static const char *where(const void *p)
{
    if (p == NULL) {
        return "NULL";
    }
    return in_view(p) ? "inside the view" : "outside the view";
}

static const char *protect_name(DWORD p)
{
    static char buf[16];

    switch (p) {
    case PAGE_READONLY: return "PAGE_READONLY";
    case PAGE_READWRITE: return "PAGE_READWRITE";
    case PAGE_WRITECOPY: return "PAGE_WRITECOPY";
    case PAGE_NOACCESS: return "PAGE_NOACCESS";
    }
    sprintf(buf, "0x%lX", p);
    return buf;
}

static const char *type_name(DWORD t)
{
    static char buf[16];

    switch (t) {
    case MEM_MAPPED: return "MEM_MAPPED";
    case MEM_PRIVATE: return "MEM_PRIVATE";
    case MEM_IMAGE: return "MEM_IMAGE";
    }
    sprintf(buf, "0x%lX", t);
    return buf;
}

/* A counted wide string against a zero-terminated one, in any case. */
static int ustr_is(const ustring_t *s, const WCHAR *z)
{
    int n = s->Length / 2;

    return (int)wcslen(z) == n && _wcsnicmp(s->Buffer, z, n) == 0;
}

static void print_static(const ULONG *slots)
{
    const ustring_t *base;
    const USHORT *version;
    WCHAR dir[MAX_PATH];
    WCHAR named[64];
    int n;

    line("the servers' static data: csrsrv %s, basesrv %s, consrv %s, usersrv %s", where((void *)slots[0]),
         where((void *)slots[1]), where((void *)slots[2]), where((void *)slots[3]));
    if (!in_view((void *)slots[1])) {
        return;
    }
    base = (const ustring_t *)slots[1];
    GetWindowsDirectoryW(dir, MAX_PATH);
    line("BASE_STATIC_SERVER_DATA's first string is GetWindowsDirectoryW's: %s, its buffer %s",
         yesno(ustr_is(&base[0], dir)), where(base[0].Buffer));
    GetSystemDirectoryW(dir, MAX_PATH);
    line("its second is GetSystemDirectoryW's: %s", yesno(ustr_is(&base[1], dir)));
    n = base[2].Length / 2;
    if (n > 63) {
        n = 63;
    }
    memcpy(named, base[2].Buffer, n * 2);
    named[n] = 0;
    line("its third: %s", ws(named));
    version = (const USHORT *)&base[3];
    line("the three words after them: %u.%u.%u", version[0], version[1], version[2]);
}

static void sec_peb(void)
{
    BYTE *peb = peb_of(GetCurrentProcess());
    ULONG heap = 0;
    ULONG *slots = NULL;
    MEMORY_BASIC_INFORMATION mbi;
    ULONG at;
    HANDLE h;
    BYTE *csrss_peb;
    ULONG theirs;
    WCHAR dir[MAX_PATH];

    if (peb == NULL) {
        line("NtQueryInformationProcess(ProcessBasicInformation): no PEB");
        return;
    }
    view_base = *(ULONG *)(peb + 0x4C);
    heap = *(ULONG *)(peb + 0x50);
    slots = *(ULONG **)(peb + 0x54);
    line("ReadOnlySharedMemoryBase (PEB+0x4C): 0x%08lX", view_base);
    line("ReadOnlySharedMemoryHeap (PEB+0x50) is the base: %s", yesno(heap == view_base));
    if (view_base == 0 || VirtualQuery((void *)view_base, &mbi, sizeof mbi) != sizeof mbi) {
        return;
    }
    line("VirtualQuery of the base: AllocationBase the base %s, %s, %s, %s",
         yesno((ULONG)mbi.AllocationBase == view_base), mbi.State == MEM_COMMIT ? "MEM_COMMIT" : "not committed",
         protect_name(mbi.Protect), type_name(mbi.Type));
    view_size = 0;
    at = view_base;
    while (VirtualQuery((void *)at, &mbi, sizeof mbi) == sizeof mbi && (ULONG)mbi.AllocationBase == view_base) {
        view_size += mbi.RegionSize;
        at += mbi.RegionSize;
    }
    line("the view's size: %lu KB", view_size / 1024);
    line("ReadOnlyStaticServerData (PEB+0x54): %s", where(slots));
    if (in_view(slots)) {
        __try {
            print_static(slots);
        } __except (EXCEPTION_EXECUTE_HANDLER) {
            line("reading the static data: exception 0x%08lX", (unsigned long)GetExceptionCode());
        }
    }
    GetWindowsDirectoryW(dir, MAX_PATH);
    line("KUSER_SHARED_DATA's NtSystemRoot is GetWindowsDirectoryW's: %s",
         yesno(_wcsicmp(KUSER_NT_SYSTEM_ROOT, dir) == 0));

    h = open_csrss();
    csrss_peb = h != NULL ? peb_of(h) : NULL;
    if (csrss_peb == NULL || !read_at(h, csrss_peb + 0x4C, &theirs, 4)) {
        line("csrss's PEB: not read");
    } else {
        line("csrss's PEB+0x4C is this program's: %s", yesno(theirs == view_base));
        if (VirtualQueryEx(h, (void *)theirs, &mbi, sizeof mbi) == sizeof mbi) {
            line("in csrss, VirtualQueryEx of the base: %s, %s", protect_name(mbi.Protect), type_name(mbi.Type));
        }
    }
    if (h != NULL) {
        CloseHandle(h);
    }
}

/* --- capture ------------------------------------------------------- */

static ULONG off(const void *p, const void *base)
{
    return (ULONG)((const BYTE *)p - (const BYTE *)base);
}

static const char *exception_of(csr_probe_fn probe, void *at, ULONG length, ULONG alignment)
{
    static char buf[24];

    __try {
        probe(at, length, alignment);
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        sprintf(buf, "exception 0x%08lX", (unsigned long)GetExceptionCode());
        return buf;
    }
    return "no exception";
}

static void sec_capture(void)
{
    capture_header_t *cb;
    MEMORY_BASIC_INFORMATION mbi;
    BYTE *peb = peb_of(GetCurrentProcess());
    ULONG shared;
    ULONG r;
    void *fields[2];
    astring_t s;
    LARGE_INTEGER li;
    LARGE_INTEGER *lp;
    BYTE *page;
    DWORD old;

    if (csr_alloc == NULL || csr_alloc_pointer == NULL || csr_free == NULL) {
        line("the capture exports: not found");
        return;
    }
    shared = peb != NULL ? *(ULONG *)(peb + 0x4C) : 0;
    cb = csr_alloc(2, 100);
    line("CsrAllocateCaptureBuffer(2, 100): a buffer %s", yesno(cb != NULL));
    if (cb == NULL) {
        return;
    }
    line("  Length %lu, RelatedCaptureBuffer NULL %s, CountMessagePointers %lu, FreeSpace at +%lu, the offsets 0 %s",
         cb->Length, yesno(cb->RelatedCaptureBuffer == NULL), cb->CountMessagePointers, off(cb->FreeSpace, cb),
         yesno(cb->MessagePointerOffsets[0] == 0 && cb->MessagePointerOffsets[1] == 0));
    if (VirtualQuery(cb, &mbi, sizeof mbi) == sizeof mbi) {
        line("  its region: %s, %s, the shared section's %s", type_name(mbi.Type), protect_name(mbi.Protect),
             yesno((ULONG)mbi.AllocationBase == shared));
    }
    fields[0] = fields[1] = (void *)1;
    r = csr_alloc_pointer(cb, 10, &fields[0]);
    line("CsrAllocateMessagePointer(10): returned %lu, the pointer at +%lu, CountMessagePointers %lu, FreeSpace at +%lu,"
         " offset 0 the field's address %s", r, off(fields[0], cb), cb->CountMessagePointers, off(cb->FreeSpace, cb),
         yesno(cb->MessagePointerOffsets[0] == (ULONG)&fields[0]));
    r = csr_alloc_pointer(cb, 0, &fields[1]);
    line("CsrAllocateMessagePointer(0): returned %lu, the pointer NULL %s, CountMessagePointers %lu, FreeSpace at +%lu,"
         " offset 1 %s", r, yesno(fields[1] == NULL), cb->CountMessagePointers, off(cb->FreeSpace, cb),
         cb->MessagePointerOffsets[1] == 0 ? "0" :
         cb->MessagePointerOffsets[1] == (ULONG)&fields[1] ? "the field's address" : "other");
    csr_free(cb);
    line("CsrFreeCaptureBuffer: returned");

    if (csr_capture_buffer != NULL) {
        cb = csr_alloc(1, 16);
        if (cb != NULL) {
            csr_capture_buffer(cb, "hello", 6, &fields[0]);
            line("CsrCaptureMessageBuffer(\"hello\", 6) into (1, 16): Length %lu, the pointer at +%lu, the bytes %s,"
                 " FreeSpace at +%lu", cb->Length, off(fields[0], cb),
                 memcmp(fields[0], "hello", 6) == 0 ? "copied" : "not copied", off(cb->FreeSpace, cb));
            csr_free(cb);
        }
    }
    if (csr_capture_string != NULL) {
        cb = csr_alloc(1, 16);
        if (cb != NULL) {
            memset(&s, 0, sizeof s);
            csr_capture_string(cb, "abc", 3, 8, &s);
            if (s.Buffer == NULL) {
                line("CsrCaptureMessageString(\"abc\", 3, 8): Length %u, MaximumLength %u, no buffer", s.Length,
                     s.MaximumLength);
            } else {
                line("CsrCaptureMessageString(\"abc\", 3, 8): Length %u, MaximumLength %u, the buffer at +%lu,"
                     " \"%.3s\", then a NUL %s", s.Length, s.MaximumLength, off(s.Buffer, cb), s.Buffer,
                     yesno(s.Buffer[3] == '\0'));
            }
            csr_free(cb);
        }
    }
    if (csr_timeout != NULL) {
        li.QuadPart = 1;
        lp = csr_timeout(1000, &li);
        line("CsrCaptureTimeout(1000): the argument back %s, %ld:%lu", yesno(lp == &li), li.HighPart, li.LowPart);
        lp = csr_timeout(-1, &li);
        line("CsrCaptureTimeout(-1): NULL %s", yesno(lp == NULL));
    }
    if (csr_probe_read != NULL && csr_probe_write != NULL) {
        page = (BYTE *)VirtualAlloc(NULL, 4096, MEM_COMMIT, PAGE_READWRITE);
        if (page == NULL) {
            return;
        }
        line("CsrProbeForRead(aligned, 4, 4): %s", exception_of(csr_probe_read, page, 4, 4));
        line("CsrProbeForRead(odd, 4, 4): %s", exception_of(csr_probe_read, page + 1, 4, 4));
        line("CsrProbeForRead(odd, 0, 4): %s", exception_of(csr_probe_read, page + 1, 0, 4));
        line("CsrProbeForRead(0x10, 4, 1): %s", exception_of(csr_probe_read, (void *)0x10, 4, 1));
        VirtualProtect(page, 4096, PAGE_READONLY, &old);
        line("CsrProbeForWrite(a read-only page, 4, 1): %s", exception_of(csr_probe_write, page, 4, 1));
        VirtualFree(page, 0, MEM_RELEASE);
    }
}

/* --- api ----------------------------------------------------------- */

static void call_line(const char *label, ULONG api)
{
    csr_msg_t m;
    status_t st;

    memset(&m, 0, sizeof m);
    st = csr_call(&m, NULL, api, 8);
    line("%s (0x%08lX): status=0x%08lX", label, api, (unsigned long)st);
}

static void sec_api(void)
{
    csr_msg_t m;
    status_t st;
    DWORD level = 0;
    DWORD flags = 0;
    DWORD server;
    status_t r;

    if (csr_call == NULL) {
        line("CsrClientCallServer: not found");
        return;
    }
    server = csrss_pid();
    memset(&m, 0, sizeof m);
    m.u[0] = 0x234;
    m.u[1] = SHUTDOWN_NORETRY;
    st = csr_call(&m, NULL, 0x1000C, 8);
    GetProcessShutdownParameters(&level, &flags);
    line("BasepSetProcessShutdownParam (0x1000C), 0x234 and SHUTDOWN_NORETRY: status=0x%08lX;"
         " GetProcessShutdownParameters then: 0x%lX, 0x%lX", (unsigned long)st, level, flags);

    SetProcessShutdownParameters(0x280, 0);
    memset(&m, 0, sizeof m);
    m.u[0] = m.u[1] = 0xFFFFFFFF;
    st = csr_call(&m, NULL, 0x1000D, 8);
    GetProcessShutdownParameters(&level, &flags);
    line("BasepGetProcessShutdownParam (0x1000D): status=0x%08lX, 0x%lX, 0x%lX; GetProcessShutdownParameters: 0x%lX, 0x%lX",
         (unsigned long)st, m.u[0], m.u[1], level, flags);
    line("  the reply: ReturnValue the status %s, DataLength 0x%X, TotalLength 0x%X, Type %u, from csrss %s",
         yesno(m.ReturnValue == st), m.h.DataLength, m.h.TotalLength, m.h.Type,
         yesno(server != 0 && m.h.ClientId.UniqueProcess == server));

    call_line("an unknown basesrv API", 0x10063);
    call_line("an unknown server", 0x000F0000);
    call_line("an unknown csrsrv API", 0x00000063);
    if (csr_identify_alertable != NULL) {
        r = csr_identify_alertable();
        line("CsrIdentifyAlertableThread: status=0x%08lX", (unsigned long)r);
    }
    if (csr_new_thread != NULL) {
        r = csr_new_thread();
        line("CsrNewThread: status=0x%08lX", (unsigned long)r);
    }
}

/* --- sends --------------------------------------------------------- */

#define MAX_SENT 32

static csr_call_fn real_call;
static volatile LONG sent_count;
static ULONG sent_api[MAX_SENT];
static volatile LONG recording;
static volatile LONG at_exit;
static volatile LONG printing;

/* The recorder in kernel32's and user32's import of CsrClientCallServer:
 * notes the API number, then makes the call. At the process's end it
 * prints each number instead (never one its own print sends). */
static status_t WINAPI recorder(csr_msg_t *m, void *capture, ULONG api, ULONG length)
{
    LONG i;

    if (recording) {
        i = InterlockedIncrement((LONG *)&sent_count) - 1;
        if (i < MAX_SENT) {
            sent_api[i] = api;
        }
    }
    if (at_exit && InterlockedExchange((LONG *)&printing, 1) == 0) {
        line("at the process's end, sent: 0x%08lX", api);
        printing = 0;
    }
    return real_call(m, capture, api, length);
}

/* Replace a module's import of `target` from ntdll with the recorder.
 * Returns whether it found one. */
static int hook_imports(HMODULE module, FARPROC target)
{
    BYTE *base = (BYTE *)module;
    IMAGE_NT_HEADERS *nt;
    IMAGE_DATA_DIRECTORY *dir;
    IMAGE_IMPORT_DESCRIPTOR *d;
    FARPROC *slot;
    DWORD old;
    int found = 0;

    if (base == NULL) {
        return 0;
    }
    nt = (IMAGE_NT_HEADERS *)(base + ((IMAGE_DOS_HEADER *)base)->e_lfanew);
    dir = &nt->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT];
    if (dir->VirtualAddress == 0) {
        return 0;
    }
    for (d = (IMAGE_IMPORT_DESCRIPTOR *)(base + dir->VirtualAddress); d->Name != 0; d++) {
        if (_stricmp((const char *)(base + d->Name), "ntdll.dll") != 0) {
            continue;
        }
        for (slot = (FARPROC *)(base + d->FirstThunk); *slot != NULL; slot++) {
            if (*slot == target && VirtualProtect(slot, sizeof *slot, PAGE_EXECUTE_READWRITE, &old)) {
                *slot = (FARPROC)recorder;
                VirtualProtect(slot, sizeof *slot, old, &old);
                found = 1;
            }
        }
    }
    return found;
}

/* Run by the C runtime's exit, just before its ExitProcess. */
static void arm_exit(void)
{
    at_exit = 1;
}

static void record(void)
{
    sent_count = 0;
    recording = 1;
}

/* What was sent since record(), as printed. */
static const char *sent(void)
{
    static char buf[MAX_SENT * 12 + 8];
    LONG i;
    LONG n;
    int at = 0;

    recording = 0;
    n = sent_count;
    if (n == 0) {
        return "none";
    }
    if (n > MAX_SENT) {
        n = MAX_SENT;
    }
    buf[0] = '\0';
    for (i = 0; i < n; i++) {
        at += sprintf(buf + at, "%s0x%08lX", i == 0 ? "" : " ", sent_api[i]);
    }
    return buf;
}

static DWORD WINAPI quick_thread(LPVOID unused)
{
    (void)unused;
    return 0;
}

static void sec_sends(void)
{
    HANDLE th;
    DWORD id;
    char dir[MAX_PATH];
    char name[MAX_PATH];
    char buf[256];
    UINT u;
    BOOL r;
    DWORD level, flags, mode, n;
    HANDLE con;
    int in_k32, in_u32;

    real_call = csr_call;
    if (real_call == NULL) {
        line("CsrClientCallServer: not found");
        return;
    }
    in_k32 = hook_imports(k32, (FARPROC)real_call);
    in_u32 = hook_imports(u32, (FARPROC)real_call);
    line("CsrClientCallServer imported by kernel32 %s, by user32 %s", yesno(in_k32), yesno(in_u32));

    record();
    th = CreateThread(NULL, 0, quick_thread, NULL, 0, &id);
    if (th != NULL) {
        WaitForSingleObject(th, WAIT_MS);
        CloseHandle(th);
    }
    line("CreateThread, the thread run to its end: sent %s", sent());

    GetTempPathA(sizeof dir, dir);
    record();
    u = GetTempFileNameA(dir, "f2k", 0, name);
    line("GetTempFileNameA(uUnique 0): a number %s, sent %s", yesno(u != 0), sent());
    if (u != 0) {
        DeleteFileA(name);
    }

    record();
    r = SetProcessShutdownParameters(0x280, 0);
    line("SetProcessShutdownParameters: ret=%d, sent %s", r, sent());
    record();
    r = GetProcessShutdownParameters(&level, &flags);
    line("GetProcessShutdownParameters: ret=%d, sent %s", r, sent());

    record();
    r = DefineDosDeviceA(0, "F2KS", "C:\\F2KS");
    line("DefineDosDeviceA: ret=%d, sent %s", r, sent());
    record();
    n = QueryDosDeviceA("F2KS", buf, sizeof buf);
    line("QueryDosDeviceA: a target %s, sent %s", yesno(n != 0), sent());
    record();
    r = DefineDosDeviceA(DDD_REMOVE_DEFINITION, "F2KS", NULL);
    line("DefineDosDeviceA(DDD_REMOVE_DEFINITION): ret=%d, sent %s", r, sent());

    record();
    con = CreateFileA("CONOUT$", GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, NULL,
                      OPEN_EXISTING, 0, NULL);
    line("CreateFileA(CONOUT$): a handle %s, sent %s", yesno(con != INVALID_HANDLE_VALUE), sent());
    if (con != INVALID_HANDLE_VALUE) {
        record();
        r = GetConsoleMode(con, &mode);
        line("GetConsoleMode: ret=%d, sent %s", r, sent());
        record();
        n = GetConsoleTitleA(buf, sizeof buf);
        line("GetConsoleTitleA: a title %s, sent %s", yesno(n != 0), sent());
        record();
        r = CloseHandle(con);
        line("CloseHandle of it: ret=%d, sent %s", r, sent());
    }
    if (end_task != NULL) {
        record();
        r = end_task(NULL, FALSE, FALSE);
        line("EndTask(NULL, FALSE, FALSE): ret=%d, sent %s", r, sent());
    }
    line("the process's end follows");
    atexit(arm_exit);
}

/* --- conwin -------------------------------------------------------- */

/* A child's mode: its console (made by CREATE_NEW_CONSOLE, titled by its
 * parent) stays until the parent sets the event, or 5 s. */
static int conkid(void)
{
    HANDLE go = OpenEventA(SYNCHRONIZE, FALSE, CONKID_EVENT);

    if (go != NULL) {
        WaitForSingleObject(go, WAIT_MS);
        CloseHandle(go);
    }
    return 0;
}

static void sec_conwin(void)
{
    HWND w;
    HWND kid_window = NULL;
    char cls[64];
    DWORD pid = 0;
    DWORD tid;
    DWORD kid_tid = 0;
    DWORD server = csrss_pid();
    HANDLE go;
    STARTUPINFOA si;
    PROCESS_INFORMATION pi;
    char cmd[MAX_PATH + 32];
    int i;

    if (console_window == NULL) {
        line("GetConsoleWindow: not found");
        return;
    }
    w = console_window();
    line("GetConsoleWindow: a window %s, IsWindow %d", yesno(w != NULL), IsWindow(w));
    if (w == NULL) {
        return;
    }
    cls[0] = '\0';
    GetClassNameA(w, cls, sizeof cls);
    line("its class: %s", cls);
    tid = GetWindowThreadProcessId(w, &pid);
    line("its process is csrss: %s, its thread one of csrss's: %s", yesno(server != 0 && pid == server),
         yesno(csrss_thread(tid)));
    pid = 0;
    GetWindowThreadProcessId(GetDesktopWindow(), &pid);
    line("the desktop window's process is csrss: %s", yesno(server != 0 && pid == server));

    go = CreateEventA(NULL, TRUE, FALSE, CONKID_EVENT);
    memset(&si, 0, sizeof si);
    si.cb = sizeof si;
    si.lpTitle = CONKID_TITLE;
    sprintf(cmd, "\"%s\" --conkid", self_path);
    if (go == NULL || !CreateProcessA(NULL, cmd, NULL, NULL, FALSE, CREATE_NEW_CONSOLE, NULL, NULL, &si, &pi)) {
        line("a child with a console of its own: not started");
        if (go != NULL) {
            CloseHandle(go);
        }
        return;
    }
    for (i = 0; i < 30 && kid_window == NULL; i++) {
        Sleep(100);
        kid_window = FindWindowA("ConsoleWindowClass", CONKID_TITLE);
    }
    if (kid_window != NULL) {
        kid_tid = GetWindowThreadProcessId(kid_window, NULL);
    }
    line("a child with a console of its own: its window found %s, its thread one of csrss's %s, this console's %s",
         yesno(kid_window != NULL), yesno(csrss_thread(kid_tid)), yesno(kid_tid != 0 && kid_tid == tid));
    SetEvent(go);
    if (WaitForSingleObject(pi.hProcess, WAIT_MS) != WAIT_OBJECT_0) {
        TerminateProcess(pi.hProcess, 1);
    }
    CloseHandle(pi.hProcess);
    CloseHandle(pi.hThread);
    CloseHandle(go);
}

/* --- harderr ------------------------------------------------------- */

#define BOX_TICK_MS 100
#define BOX_TRIES 50                    /* five seconds for the box */
#define BOX_GRACE_TRIES 20              /* two seconds for it to go */
#define MAX_BEFORE 64

static struct {
    int message_box;                    /* MessageBoxA instead of NtRaiseHardError */
    status_t status;
    ULONG option;
    ULONG response;
    status_t result;
    int ret;
} job;

static HWND before[MAX_BEFORE];
static int before_count;
static HWND new_box;

static WCHAR read_text[] = L"read";
static ustring_t read_string;

static DWORD WINAPI job_run(LPVOID unused)
{
    ULONG params[3];

    (void)unused;
    if (job.message_box) {
        job.ret = MessageBoxA(NULL, "F2K: a service notification.", "F2K service box", MB_OK | SERVICE_NOTIFICATION);
        return 0;
    }
    read_string.Length = 8;
    read_string.MaximumLength = 10;
    read_string.Buffer = read_text;
    params[0] = 0x12345678;
    params[1] = 0x00000010;
    params[2] = (ULONG)&read_string;
    job.result = raise_hard_error(job.status, 3, 4, params, job.option, &job.response);
    return 0;
}

static int is_dialog(HWND w)
{
    char cls[16];

    cls[0] = '\0';
    GetClassNameA(w, cls, sizeof cls);
    return strcmp(cls, "#32770") == 0;
}

static BOOL CALLBACK note_before(HWND w, LPARAM unused)
{
    (void)unused;
    if (is_dialog(w) && before_count < MAX_BEFORE) {
        before[before_count++] = w;
    }
    return TRUE;
}

static BOOL CALLBACK find_new(HWND w, LPARAM unused)
{
    int i;

    (void)unused;
    if (!is_dialog(w) || !IsWindowVisible(w)) {
        return TRUE;
    }
    for (i = 0; i < before_count; i++) {
        if (before[i] == w) {
            return TRUE;
        }
    }
    new_box = w;
    return FALSE;
}

static int box_outlasts(HWND box, int tries)
{
    int i;

    for (i = 0; i < tries; i++) {
        Sleep(BOX_TICK_MS);
        if (!IsWindow(box)) {
            return 0;
        }
    }
    return 1;
}

/* A control's text through WM_GETTEXT (marshalled across processes). */
static void control_text(HWND c, char *into, int size)
{
    DWORD got = 0;

    into[0] = '\0';
    if (!SendMessageTimeoutA(c, WM_GETTEXT, size, (LPARAM)into, SMTO_ABORTIFHUNG, 500, &got)) {
        into[0] = '\0';
    }
}

/* The box's message (its static control 0xFFFF, as MessageBox makes it),
 * its line breaks as "|"; and its buttons' texts, in order. */
static void box_texts(HWND box, char *message, int size, char *buttons, int bsize)
{
    HWND c;
    char cls[16];
    char text[64];
    char *p;
    int at = 0;

    message[0] = '\0';
    c = GetDlgItem(box, 0xFFFF);
    if (c != NULL) {
        control_text(c, message, size);
    }
    for (p = message; *p != '\0'; p++) {
        if (*p == '\r') {
            *p = '|';
        }
        if (*p == '\n') {
            *p = ' ';
        }
    }
    buttons[0] = '\0';
    for (c = GetWindow(box, GW_CHILD); c != NULL; c = GetWindow(c, GW_HWNDNEXT)) {
        cls[0] = '\0';
        GetClassNameA(c, cls, sizeof cls);
        if (_stricmp(cls, "Button") != 0 || at > bsize - 70) {
            continue;
        }
        control_text(c, text, sizeof text);
        at += _snprintf(buttons + at, bsize - at - 1, "%s\"%s\"", at == 0 ? "" : " ", text);
    }
}

/* Run the job on a worker thread, find its box and press `answer`. Prints
 * the box's line(s) (`text`: its message too). Returns 0 when the section
 * must stop (a call still blocked). */
static int run_job(int answer, int text)
{
    HANDLE th;
    DWORD id;
    DWORD pid = 0;
    DWORD server = csrss_pid();
    HWND box = NULL;
    char caption[128];
    char message[512];
    char buttons[200];
    int i;

    before_count = 0;
    EnumWindows(note_before, 0);
    th = CreateThread(NULL, 0, job_run, NULL, 0, &id);
    if (th == NULL) {
        line("  the worker: not started");
        return 0;
    }
    for (i = 0; i < BOX_TRIES && box == NULL; i++) {
        if (WaitForSingleObject(th, BOX_TICK_MS) == WAIT_OBJECT_0) {
            break;
        }
        new_box = NULL;
        EnumWindows(find_new, 0);
        box = new_box;
    }
    if (box != NULL) {
        GetWindowThreadProcessId(box, &pid);
        caption[0] = '\0';
        GetWindowTextA(box, caption, sizeof caption);
        box_texts(box, message, sizeof message, buttons, sizeof buttons);
        PostMessageA(box, WM_COMMAND, MAKEWPARAM(answer, BN_CLICKED), (LPARAM)GetDlgItem(box, answer));
        if (box_outlasts(box, BOX_GRACE_TRIES)) {
            PostMessageA(box, WM_CLOSE, 0, 0);
        }
        line("  the box: found yes, csrss's %s, caption \"%s\", buttons %s", yesno(server != 0 && pid == server),
             caption, buttons);
        if (text) {
            line("  its text: \"%s\"", message);
        }
    } else {
        line("  the box: found no");
    }
    if (WaitForSingleObject(th, WAIT_MS) != WAIT_OBJECT_0) {
        line("  the call still blocked 5 s on: the section stops");
        return 0;
    }
    CloseHandle(th);
    return 1;
}

static int raise_case(const char *label, status_t status, ULONG option, int answer, int text)
{
    job.message_box = 0;
    job.status = status;
    job.option = option;
    job.response = 0xFFFF;
    job.result = -1;
    line("%s:", label);
    if (!run_job(answer, text)) {
        return 0;
    }
    line("  returned: status=0x%08lX response %lu", (unsigned long)job.result, job.response);
    return 1;
}

static void harderr_cases(void)
{
    if (!raise_case("NtRaiseHardError(STATUS_ACCESS_VIOLATION, OptionOk), OK pressed", STATUS_ACCESS_VIOLATION_,
                    OPTION_OK, IDOK, 1)) {
        return;
    }
    if (!raise_case("NtRaiseHardError(STATUS_ACCESS_VIOLATION, OptionOkCancel), Cancel pressed",
                    STATUS_ACCESS_VIOLATION_, OPTION_OK_CANCEL, IDCANCEL, 0)) {
        return;
    }
    job.message_box = 1;
    job.ret = -1;
    line("MessageBoxA(MB_OK | MB_SERVICE_NOTIFICATION), OK pressed:");
    if (!run_job(IDOK, 1)) {
        return;
    }
    line("  returned: ret=%d", job.ret);

    SetErrorMode(SEM_FAILCRITICALERRORS);
    if (!raise_case("SetErrorMode(SEM_FAILCRITICALERRORS), NtRaiseHardError(OptionOk)", STATUS_ACCESS_VIOLATION_,
                    OPTION_OK, IDOK, 0)) {
        return;
    }
    if (!raise_case("the same with HARDERROR_OVERRIDE_ERRORMODE, OK pressed",
                    STATUS_ACCESS_VIOLATION_ | HARDERROR_OVERRIDE_ERRORMODE, OPTION_OK, IDOK, 0)) {
        return;
    }
    SetErrorMode(SEM_NOGPFAULTERRORBOX);
    raise_case("SetErrorMode(SEM_NOGPFAULTERRORBOX), NtRaiseHardError(OptionOk), OK pressed",
               STATUS_ACCESS_VIOLATION_, OPTION_OK, IDOK, 0);
}

static void sec_harderr(void)
{
    UINT old;

    if (raise_hard_error == NULL) {
        line("NtRaiseHardError: not found");
        return;
    }
    old = SetErrorMode(0);
    harderr_cases();
    SetErrorMode(old);
}

/* --- dosdev -------------------------------------------------------- */

#define DBT_ARRIVAL 0x8000
#define DBT_REMOVE_COMPLETE 0x8004
#define DBT_VOLUME 2

typedef struct {
    DWORD size;
    DWORD devicetype;
    DWORD reserved;
    DWORD unitmask;
    WORD flags;
} volume_broadcast_t;

static int got_change;
static WPARAM change_kind;
static int change_volume;
static DWORD change_mask;
static int got_setting;

static LRESULT CALLBACK dev_proc(HWND w, UINT msg, WPARAM wp, LPARAM lp)
{
    const volume_broadcast_t *v = (const volume_broadcast_t *)lp;

    if (msg == WM_DEVICECHANGE) {
        got_change = 1;
        change_kind = wp;
        if ((wp == DBT_ARRIVAL || wp == DBT_REMOVE_COMPLETE) && v != NULL && !IsBadReadPtr(v, sizeof *v)) {
            change_volume = v->devicetype == DBT_VOLUME;
            change_mask = v->unitmask;
        }
        return TRUE;
    }
    if (msg == WM_SETTINGCHANGE) {
        got_setting = 1;
    }
    return DefWindowProcA(w, msg, wp, lp);
}

/* Pump the thread's messages for up to `ms`, or until a WM_DEVICECHANGE
 * came when `until_change`. */
static void pump(DWORD ms, int until_change)
{
    DWORD start = GetTickCount();
    MSG m;

    while (GetTickCount() - start < ms) {
        while (PeekMessageA(&m, NULL, 0, 0, PM_REMOVE)) {
            DispatchMessageA(&m);
        }
        if (until_change && got_change) {
            return;
        }
        MsgWaitForMultipleObjects(0, NULL, FALSE, 50, QS_ALLINPUT);
    }
}

static void reset_changes(void)
{
    got_change = 0;
    change_kind = 0;
    change_volume = 0;
    change_mask = 0;
    got_setting = 0;
}

static void print_changes(const char *label, BOOL r, const char *err, DWORD letter_mask)
{
    line("%s: ret=%d err=%s; WM_DEVICECHANGE %s, wParam 0x%lX, a volume %s, the letter's unit mask alone %s;"
         " WM_SETTINGCHANGE %s", label, r, err, yesno(got_change), (unsigned long)change_kind, yesno(change_volume),
         yesno(change_mask == letter_mask), yesno(got_setting));
}

static const char *targets(const char *buf, DWORD n)
{
    static char out[600];
    int at = 0;
    DWORD i = 0;

    out[0] = '\0';
    while (i < n && buf[i] != '\0' && at < (int)sizeof out - 4) {
        at += _snprintf(out + at, sizeof out - at - 1, "%s%s", at == 0 ? "" : " | ", buf + i);
        i += (DWORD)strlen(buf + i) + 1;
    }
    out[sizeof out - 1] = '\0';
    return out;
}

static void query_a(int indent, const char *label, const char *name, DWORD size)
{
    char buf[512];
    DWORD n;

    memset(buf, 0, sizeof buf);
    arm();
    n = QueryDosDeviceA(name, buf, size);
    if (n != 0) {
        line("%s%s: ret=%lu err=%s %s", indent ? "  " : "", label, n, leif(n == 0), targets(buf, n));
    } else {
        line("%s%s: ret=%lu err=%s", indent ? "  " : "", label, n, leif(n == 0));
    }
}

static void define_a(const char *label, DWORD flags, const char *name, const char *target)
{
    BOOL r;

    arm();
    r = DefineDosDeviceA(flags, name, target);
    line("%s: ret=%d err=%s", label, r, leif(r == 0));
}

static void drive_letter(void)
{
    WNDCLASSA wc;
    HWND w;
    DWORD drives = GetLogicalDrives();
    char letter[3];
    char probe[MAX_PATH];
    DWORD mask = 0;
    int i;
    BOOL r;
    char err[16];

    for (i = 'Z' - 'A'; i >= 'G' - 'A' && mask == 0; i--) {
        letter[0] = (char)('A' + i);
        letter[1] = ':';
        letter[2] = '\0';
        if (!(drives & (1u << i)) && QueryDosDeviceA(letter, probe, sizeof probe) == 0) {
            mask = 1u << i;
        }
    }
    if (mask == 0) {
        line("a free drive letter: none");
        return;
    }
    memset(&wc, 0, sizeof wc);
    wc.lpfnWndProc = dev_proc;
    wc.hInstance = GetModuleHandleA(NULL);
    wc.lpszClassName = "F2KCsrssDev";
    RegisterClassA(&wc);
    w = CreateWindowExA(0, "F2KCsrssDev", "F2K csrss dosdev", WS_POPUP, 0, 0, 10, 10, NULL, NULL, wc.hInstance, NULL);
    if (w == NULL) {
        line("the listening window: not made");
        return;
    }
    pump(100, 0);

    reset_changes();
    arm();
    r = DefineDosDeviceA(0, letter, "C:\\F2KDRIVE");
    strcpy(err, leif(r == 0));
    pump(1000, 1);
    print_changes("a free drive letter defined", r, err, mask);
    reset_changes();
    arm();
    r = DefineDosDeviceA(DDD_REMOVE_DEFINITION, letter, NULL);
    strcpy(err, leif(r == 0));
    pump(1000, 1);
    print_changes("and removed", r, err, mask);

    reset_changes();
    arm();
    r = DefineDosDeviceA(DDD_NO_BROADCAST_SYSTEM, letter, "C:\\F2KDRIVE");
    strcpy(err, leif(r == 0));
    pump(500, 1);
    print_changes("defined with DDD_NO_BROADCAST_SYSTEM", r, err, mask);
    reset_changes();
    arm();
    r = DefineDosDeviceA(DDD_REMOVE_DEFINITION | DDD_NO_BROADCAST_SYSTEM, letter, NULL);
    strcpy(err, leif(r == 0));
    pump(500, 1);
    print_changes("and removed", r, err, mask);
    DestroyWindow(w);
}

static void sec_dosdev(void)
{
    WCHAR wbuf[256];
    DWORD n;
    BOOL r;
    int i;

    for (i = 0; i < 8 && DefineDosDeviceA(DDD_REMOVE_DEFINITION, "F2KX", NULL); i++) {
    }
    for (i = 0; i < 8 && DefineDosDeviceW(DDD_REMOVE_DEFINITION, L"F2KY", NULL); i++) {
    }
    query_a(0, "QueryDosDeviceA(F2KX) before", "F2KX", 512);
    define_a("DefineDosDeviceA(F2KX, C:\\F2KONE)", 0, "F2KX", "C:\\F2KONE");
    query_a(1, "QueryDosDeviceA", "F2KX", 512);
    define_a("DefineDosDeviceA(F2KX, C:\\F2KTWO)", 0, "F2KX", "C:\\F2KTWO");
    query_a(1, "QueryDosDeviceA", "F2KX", 512);
    query_a(1, "QueryDosDeviceA into 5 bytes", "F2KX", 5);
    define_a("DefineDosDeviceA(DDD_RAW_TARGET_PATH, F2KX, \\Device\\F2KRaw)", DDD_RAW_TARGET_PATH, "F2KX",
             "\\Device\\F2KRaw");
    query_a(1, "QueryDosDeviceA", "F2KX", 512);
    define_a("DefineDosDeviceA(DDD_REMOVE_DEFINITION, F2KX, NULL)", DDD_REMOVE_DEFINITION, "F2KX", NULL);
    query_a(1, "QueryDosDeviceA", "F2KX", 512);
    define_a("DefineDosDeviceA(DDD_REMOVE_DEFINITION | DDD_EXACT_MATCH_ON_REMOVE, F2KX, C:\\F2KONE)",
             DDD_REMOVE_DEFINITION | DDD_EXACT_MATCH_ON_REMOVE, "F2KX", "C:\\F2KONE");
    query_a(1, "QueryDosDeviceA", "F2KX", 512);
    define_a("DefineDosDeviceA(DDD_REMOVE_DEFINITION | DDD_EXACT_MATCH_ON_REMOVE, F2KX, C:\\F2KNONE)",
             DDD_REMOVE_DEFINITION | DDD_EXACT_MATCH_ON_REMOVE, "F2KX", "C:\\F2KNONE");
    query_a(1, "QueryDosDeviceA", "F2KX", 512);
    define_a("DefineDosDeviceA(DDD_REMOVE_DEFINITION, F2KX, NULL)", DDD_REMOVE_DEFINITION, "F2KX", NULL);
    query_a(1, "QueryDosDeviceA", "F2KX", 512);
    define_a("DefineDosDeviceA(DDD_REMOVE_DEFINITION, F2KX, NULL) again", DDD_REMOVE_DEFINITION, "F2KX", NULL);
    define_a("DefineDosDeviceA(F2K\\X, C:\\F2K)", 0, "F2K\\X", "C:\\F2K");

    arm();
    r = DefineDosDeviceW(0, L"F2KY", L"C:\\F2KW");
    line("DefineDosDeviceW(F2KY, C:\\F2KW): ret=%d err=%s", r, leif(r == 0));
    memset(wbuf, 0, sizeof wbuf);
    arm();
    n = QueryDosDeviceW(L"F2KY", wbuf, 256);
    if (n != 0) {
        line("  QueryDosDeviceW: ret=%lu err=%s %s", n, leif(n == 0), ws(wbuf));
    } else {
        line("  QueryDosDeviceW: ret=%lu err=%s", n, leif(n == 0));
    }
    arm();
    r = DefineDosDeviceW(DDD_REMOVE_DEFINITION, L"F2KY", NULL);
    line("DefineDosDeviceW(DDD_REMOVE_DEFINITION, F2KY, NULL): ret=%d err=%s", r, leif(r == 0));

    drive_letter();
}

/* --- main ---------------------------------------------------------- */

static const section_t sections[] = {
    { "list", sec_list, F2KT_ALWAYS },
    { "exports", sec_exports, F2KT_ALWAYS },
    { "peb", sec_peb, F2KT_ALWAYS },
    { "capture", sec_capture, F2KT_ALWAYS },
    { "api", sec_api, F2KT_ALWAYS },
    { "sends", sec_sends, F2KT_ALWAYS },
    { "conwin", sec_conwin, F2KT_ALWAYS },
    { "harderr", sec_harderr, F2KT_NAMED },
    { "dosdev", sec_dosdev, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    if (argc >= 2 && strcmp(argv[1], "--conkid") == 0) {
        return conkid();
    }
    self_pid = GetCurrentProcessId();
    GetModuleFileNameA(NULL, self_path, sizeof self_path);
    ntdll = GetModuleHandleA("ntdll.dll");
    k32 = GetModuleHandleA("kernel32.dll");
    u32 = GetModuleHandleA("user32.dll");
    query_system = (query_system_fn)GetProcAddress(ntdll, "NtQuerySystemInformation");
    query_process = (query_process_fn)GetProcAddress(ntdll, "NtQueryInformationProcess");
    raise_hard_error = (raise_hard_error_fn)GetProcAddress(ntdll, "NtRaiseHardError");
    csr_call = (csr_call_fn)GetProcAddress(ntdll, "CsrClientCallServer");
    csr_alloc = (csr_alloc_fn)GetProcAddress(ntdll, "CsrAllocateCaptureBuffer");
    csr_alloc_pointer = (csr_alloc_pointer_fn)GetProcAddress(ntdll, "CsrAllocateMessagePointer");
    csr_capture_buffer = (csr_capture_buffer_fn)GetProcAddress(ntdll, "CsrCaptureMessageBuffer");
    csr_capture_string = (csr_capture_string_fn)GetProcAddress(ntdll, "CsrCaptureMessageString");
    csr_free = (csr_free_fn)GetProcAddress(ntdll, "CsrFreeCaptureBuffer");
    csr_timeout = (csr_timeout_fn)GetProcAddress(ntdll, "CsrCaptureTimeout");
    csr_probe_read = (csr_probe_fn)GetProcAddress(ntdll, "CsrProbeForRead");
    csr_probe_write = (csr_probe_fn)GetProcAddress(ntdll, "CsrProbeForWrite");
    csr_identify_alertable = (csr_status_fn)GetProcAddress(ntdll, "CsrIdentifyAlertableThread");
    csr_new_thread = (csr_status_fn)GetProcAddress(ntdll, "CsrNewThread");
    console_window = (console_window_fn)GetProcAddress(k32, "GetConsoleWindow");
    end_task = (end_task_fn)GetProcAddress(u32, "EndTask");
    return run_sections("csrinfo", sections, argc, argv);
}
