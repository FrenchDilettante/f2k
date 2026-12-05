/*
 * memory - allocation, address space, and stacks.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   sysinfo  GetSystemInfo and GlobalMemoryStatus: page size,
 *            allocation granularity, the user address range
 *   malloc   the C runtime heap the way programs use it: thousands of
 *            small blocks (the small-block heap, its 32 KiB groups
 *            committed and decommitted underneath), more than 1 MiB of
 *            small blocks (a second reservation), large blocks of 4 and
 *            16 MiB and 32 MiB cumulatively, calloc zeroing over dirty
 *            memory, realloc growing a buffer by doubling from 2 KiB to
 *            4 MiB with its contents intact, _msize, _heapchk
 *   heap     the Win32 heap: the process heap, HeapSize, zeroing,
 *            HeapReAlloc in place and moving, private heaps that are
 *            distinct and independent (destroying one leaves the others
 *            and the CRT's blocks intact), a capped heap refusing to
 *            grow, HEAP_GENERATE_EXCEPTIONS, HeapValidate
 *   local    LocalAlloc/GlobalAlloc: fixed and moveable blocks, locks,
 *            sizes, reallocation, handles from pointers
 *   virtual  VirtualAlloc/VirtualFree/VirtualQuery: reservation
 *            granularity, partial commits, region queries, decommit and
 *            recommit (zeroed again), release, explicit addresses and
 *            their conflicts, many reservations, a 256 MiB reservation
 *            committed in pieces, invalid requests
 *   protect  VirtualProtect and its effects: read-only and no-access
 *            pages fault (caught with __try), guard pages fire once,
 *            IsBadReadPtr/IsBadWritePtr/IsBadCodePtr/IsBadStringPtrA
 *   image    the program image as VirtualQuery reports it: each
 *            section's protection, the image type, the headers
 *   mapping  CreateFileMapping over the paging file: two views alias,
 *            offset views and their granularity, named mappings,
 *            views outliving the handle, UnmapViewOfFile
 *   stack    stack growth on the main thread (recursion, a 64 KiB
 *            local, _alloca), the stack reservation and guard page, a
 *            child thread with a requested stack size, a child that
 *            overflows and catches it
 *   query    ntdll's NtQuerySection: SectionBasicInformation of
 *            paging-file sections (committed, SEC_RESERVE), a file's
 *            data section and its SEC_IMAGE section (the program's own
 *            file); SectionImageInformation of the image against the
 *            program's own headers; class 1 on data sections, lengths
 *            short and long, an unknown class, no length pointer, a
 *            handle without SECTION_QUERY, an event, NULL: the statuses
 *   guardcall a new thread's stack guard page handed whole to
 *            GetConsoleTitleA as its buffer, then a second thread's to
 *            GetConsoleTitleW: the call's answer, and whether the page
 *            was committed and a new guard page set below it, as a fault
 *            on the guard page in the thread's own code would have
 *   globalflags GlobalFlags over GMEM_ blocks: fixed and moveable,
 *            locked once and twice and unlocked (GlobalUnlock's answers,
 *            one unlock too many), 300 locks and unlocks (the lock
 *            count's ceiling), discardable and discarded by GlobalDiscard
 *            (winbase.h's macro over GlobalReAlloc), GlobalLock and
 *            GlobalReAlloc of the discarded block, a moveable block of
 *            0 bytes, GMEM_DDESHARE, GMEM_NOCOMPACT|GMEM_NODISCARD,
 *            GMEM_ZEROINIT, fixed and discardable, GlobalHandle of a
 *            pointer, a freed block, NULL; GlobalFlags reached through
 *            GetProcAddress, so the program still loads where kernel32
 *            lacks it
 *   handles  LocalAlloc/GlobalAlloc handle semantics: a freed moveable
 *            handle given to GlobalLock, GlobalUnlock, GlobalSize,
 *            GlobalReAlloc (with and without GMEM_MODIFY) and GlobalFree,
 *            and to LocalLock and LocalUnlock; GMEM_MODIFY making a fixed
 *            block moveable (the old pointer, the lock count) and a
 *            moveable one discardable and back; a locked moveable block
 *            grown without GMEM_MOVEABLE (it may only grow in place) and
 *            with it, a fixed block grown in place; flags outside
 *            GMEM_VALID_FLAGS and LMEM_VALID_FLAGS. Verdicts, never
 *            addresses; each call on a handle that may be stale runs
 *            under __try
 *   heapcap  a heap with a maximum size: blocks around 0x7FFF8 bytes
 *            (the largest MSDN gives such a heap) and past it, against a
 *            growable heap's; the error a full capped heap's refusal
 *            leaves; HEAP_GENERATE_EXCEPTIONS past the limit; HeapReAlloc
 *            of a NULL block on that heap and the process heap
 *   heaperr  the capped heap's largest block (0x7EFF8: Windows 2000's
 *            0x7F000 threshold holds the 8-byte header, rounded) and the
 *            next size, against a growable heap's; a block grown past it;
 *            HeapReAlloc and HeapFree of a freed block; GlobalUnlock and
 *            LocalUnlock of a fixed block
 *   largemem GlobalMemoryStatus against GlobalMemoryStatusEx (reached
 *            through GetProcAddress) and ntdll's basic information, on
 *            a machine with 3 GiB of RAM: which of the 32-bit fields
 *            are clamped for a program not linked /LARGEADDRESSAWARE
 *            (this one), and to what. Each field prints as a relation
 *            to 2 GiB and 4 GiB (below 0x7FFFFFFF, exactly 0x7FFFFFFF,
 *            exactly 0x80000000, between, exactly 0xFFFFFFFF), so the
 *            block holds on any 3 GiB machine. Listed as interactive so
 *            tests\capture.bat leaves it out: the owner runs
 *            "memory.exe largemem" by hand on a VM with 3 GiB of RAM
 *            and puts the block in overrides.txt
 *
 * The named mappings run twice: through the A calls, then through their
 * W twins on the same names (the W lines carry the W names, or "(W)");
 * image also finds its base through GetModuleHandleW, and protect probes
 * a wide literal with IsBadStringPtrW (its limit in characters).
 *
 * Build (real Windows 2000 machine, MSVC 6):
 *   cl /nologo memory.c
 */

#include "../common/f2kt.h"
#include <stdlib.h>
#include <malloc.h>
#include <errno.h>

#define KB 1024u
#define MB (1024u * 1024u)

/* --- helpers ------------------------------------------------------- */

static void fill(BYTE *p, DWORD n, DWORD seed)
{
    DWORD i;

    for (i = 0; i < n; i++) {
        p[i] = (BYTE)(seed + i * 31 + (i >> 8));
    }
}

static int check(const BYTE *p, DWORD n, DWORD seed)
{
    DWORD i;

    for (i = 0; i < n; i++) {
        if (p[i] != (BYTE)(seed + i * 31 + (i >> 8))) {
            return 0;
        }
    }
    return 1;
}

static int all_zero(const BYTE *p, DWORD n)
{
    DWORD i;

    for (i = 0; i < n; i++) {
        if (p[i] != 0) {
            return 0;
        }
    }
    return 1;
}

/* Touch one byte per page and the last byte; verify them back. */
static int touch_pages(BYTE *p, DWORD n, BYTE tag)
{
    DWORD i;

    for (i = 0; i < n; i += 4096) {
        p[i] = (BYTE)(tag + i / 4096);
    }
    p[n - 1] = tag;
    for (i = 0; i < n; i += 4096) {
        if (p[i] != (BYTE)(tag + i / 4096)) {
            return 0;
        }
    }
    return p[n - 1] == tag;
}

static DWORD lcg_state;

static DWORD lcg(void)
{
    lcg_state = lcg_state * 1103515245u + 12345u;
    return (lcg_state >> 8) & 0xFFFFFF;
}

static DWORD fs_dword(DWORD where)
{
    DWORD v;

    __asm {
        mov ecx, where
        mov eax, fs:[ecx]
        mov v, eax
    }
    return v;
}

static void query(const char *what, const void *addr)
{
    MEMORY_BASIC_INFORMATION mbi;
    DWORD n;

    arm();
    n = VirtualQuery(addr, &mbi, sizeof mbi);
    if (n == 0) {
        line("%s: VirtualQuery ret=0 err=%s", what, leif(n == 0));
        return;
    }
    line("%s: state 0x%lX protect 0x%lX type 0x%lX region 0x%lX allocprotect 0x%lX",
         what, mbi.State, mbi.Protect, mbi.Type, mbi.RegionSize, mbi.AllocationProtect);
}

/* --- sysinfo ------------------------------------------------------- */

static void sec_sysinfo(void)
{
    SYSTEM_INFO si;
    MEMORYSTATUS ms;

    GetSystemInfo(&si);
    line("page size 0x%lX granularity 0x%lX", si.dwPageSize, si.dwAllocationGranularity);
    line("application range 0x%08lX..0x%08lX",
         (DWORD)si.lpMinimumApplicationAddress, (DWORD)si.lpMaximumApplicationAddress);
    line("processor architecture %u, processors %lu", si.wProcessorArchitecture, si.dwNumberOfProcessors);

    ms.dwLength = sizeof ms;
    GlobalMemoryStatus(&ms);
    line("GlobalMemoryStatus: length %lu, total virtual 0x%08lX, physical at least 16 MiB %s",
         ms.dwLength, ms.dwTotalVirtual, yesno(ms.dwTotalPhys >= 16 * MB));
}

/* --- malloc -------------------------------------------------------- */

#define SMALL_BLOCKS 3000

static BYTE *blocks[SMALL_BLOCKS];
static DWORD sizes[SMALL_BLOCKS];

static void sec_malloc(void)
{
    int i, j, round;
    int ok, aligned, nulls;
    BYTE *p;
    BYTE *q;
    DWORD n;
    DWORD total;

    /* 1000 small blocks of 1..1000 bytes. */
    ok = 1;
    aligned = 1;
    nulls = 0;
    for (i = 0; i < 1000; i++) {
        sizes[i] = (DWORD)(i * 37) % 1000 + 1;
        blocks[i] = (BYTE *)malloc(sizes[i]);
        if (blocks[i] == NULL) {
            nulls++;
            continue;
        }
        aligned &= ((DWORD)blocks[i] & 7) == 0;
        fill(blocks[i], sizes[i], i);
    }
    for (i = 0; i < 1000; i++) {
        ok &= blocks[i] != NULL && check(blocks[i], sizes[i], i);
    }
    line("1000 small blocks: failures %d, 8-byte aligned %s, contents intact %s", nulls, yesno(aligned), yesno(ok));

    for (i = 1; i < 1000; i += 2) {
        free(blocks[i]);
        sizes[i] = (DWORD)(i * 53) % 900 + 17;
        blocks[i] = (BYTE *)malloc(sizes[i]);
        if (blocks[i] != NULL) {
            fill(blocks[i], sizes[i], i + 7);
        }
    }
    ok = 1;
    for (i = 0; i < 1000; i++) {
        ok &= blocks[i] != NULL && check(blocks[i], sizes[i], (i & 1) ? i + 7 : i);
    }
    line("odd blocks freed and reallocated: everything intact %s", yesno(ok));
    for (i = 0; i < 1000; i++) {
        free(blocks[i]);
        blocks[i] = NULL;
    }

    /* Churn: allocate 200, verify, free in a scrambled order; 20 rounds. */
    ok = 1;
    lcg_state = 1;
    for (round = 0; round < 20; round++) {
        for (i = 0; i < 200; i++) {
            sizes[i] = lcg() % 1016 + 1;
            blocks[i] = (BYTE *)malloc(sizes[i]);
            if (blocks[i] == NULL) {
                ok = 0;
            } else {
                fill(blocks[i], sizes[i], round * 1000 + i);
            }
        }
        for (i = 0; i < 200; i++) {
            j = (i * 7) % 200;
            ok &= blocks[j] != NULL && check(blocks[j], sizes[j], round * 1000 + j);
            free(blocks[j]);
            blocks[j] = NULL;
        }
    }
    line("20 rounds of 200 blocks freed in scrambled order: intact %s", yesno(ok));

    /* Past 1 MiB of small blocks: the small-block heap needs more regions. */
    for (round = 0; round < 2; round++) {
        nulls = 0;
        for (i = 0; i < SMALL_BLOCKS; i++) {
            sizes[i] = 500;
            blocks[i] = (BYTE *)malloc(500);
            if (blocks[i] == NULL) {
                nulls++;
            } else {
                fill(blocks[i], 500, i + round);
            }
        }
        ok = 1;
        for (i = 0; i < SMALL_BLOCKS; i++) {
            ok &= blocks[i] != NULL && check(blocks[i], 500, i + round);
            free(blocks[i]);
            blocks[i] = NULL;
        }
        line("1.5 MiB of 500-byte blocks, pass %d: failures %d, intact %s", round + 1, nulls, yesno(ok));
    }

    /* Large blocks. */
    p = (BYTE *)malloc(4 * MB);
    line("malloc(4 MiB): %s", p != NULL && touch_pages(p, 4 * MB, 0x41) ? "ok" : "failed");
    free(p);
    p = (BYTE *)malloc(16 * MB);
    line("malloc(16 MiB): %s", p != NULL && touch_pages(p, 16 * MB, 0x42) ? "ok" : "failed");
    free(p);
    nulls = 0;
    ok = 1;
    for (i = 0; i < 32; i++) {
        blocks[i] = (BYTE *)malloc(MB);
        if (blocks[i] == NULL) {
            nulls++;
        } else {
            ok &= touch_pages(blocks[i], MB, (BYTE)i);
        }
    }
    for (i = 0; i < 32; i++) {
        free(blocks[i]);
        blocks[i] = NULL;
    }
    line("32 blocks of 1 MiB live at once: failures %d, intact %s", nulls, yesno(ok));

    p = (BYTE *)malloc(0);
    q = (BYTE *)malloc(0);
    line("malloc(0): non-null %s, distinct %s", yesno(p != NULL && q != NULL), yesno(p != q));
    free(p);
    free(q);
    errno = 0;
    p = (BYTE *)malloc(0x7FFFFFF0);
    line("malloc(0x7FFFFFF0): null %s errno %d", yesno(p == NULL), errno);
    free(p);
    free(NULL);
    line("free(NULL): survived");

    /* calloc over dirty memory. */
    p = (BYTE *)malloc(4000);
    if (p != NULL) {
        memset(p, 0xFF, 4000);
    }
    free(p);
    p = (BYTE *)malloc(400);
    if (p != NULL) {
        memset(p, 0xFF, 400);
    }
    free(p);
    p = (BYTE *)calloc(1000, 4);
    q = (BYTE *)calloc(100, 4);
    line("calloc over freed dirty blocks: large zero %s, small zero %s",
         yesno(p != NULL && all_zero(p, 4000)), yesno(q != NULL && all_zero(q, 400)));
    free(p);
    free(q);

    /* realloc: double a buffer from 2 KiB to 4 MiB, contents intact. */
    n = 2 * KB;
    p = (BYTE *)malloc(n);
    ok = p != NULL;
    if (ok) {
        fill(p, n, 99);
    }
    total = n;
    while (ok && n < 4 * MB) {
        q = (BYTE *)realloc(p, n * 2);
        if (q == NULL) {
            ok = 0;
            break;
        }
        p = q;
        ok = check(p, n, 99);
        fill(p + n, n, 99 + n);
        ok &= check(p + n, n, 99 + n);
        /* Re-fill the whole buffer with one seed so the next check covers it. */
        fill(p, n * 2, 99);
        n *= 2;
        total = n;
    }
    line("realloc doubling 2 KiB -> 4 MiB: %s (reached %lu KiB)", ok ? "ok" : "failed", total / KB);
    q = ok ? (BYTE *)realloc(p, 100) : NULL;
    line("realloc shrink 4 MiB -> 100 bytes: %s", q != NULL && check(q, 100, 99) ? "ok" : "failed");
    free(q != NULL ? q : p);

    p = (BYTE *)realloc(NULL, 50);
    line("realloc(NULL, 50): non-null %s", yesno(p != NULL));
    q = (BYTE *)realloc(p, 0);
    line("realloc(p, 0): returned null %s", yesno(q == NULL));

    p = (BYTE *)malloc(500);
    fill(p, 500, 5);
    p = (BYTE *)realloc(p, 5000);
    ok = p != NULL && check(p, 500, 5);
    p = (BYTE *)realloc(p, 300);
    ok &= p != NULL && check(p, 300, 5);
    line("realloc across the small-block threshold and back: %s", ok ? "ok" : "failed");
    free(p);

    p = (BYTE *)malloc(100);
    q = (BYTE *)malloc(5000);
    line("_msize: malloc(100) -> %u, malloc(5000) -> %u", _msize(p), _msize(q));
    free(p);
    free(q);

    line("_heapchk: %d", _heapchk());
}

/* --- heap ---------------------------------------------------------- */

static void sec_heap(void)
{
    HANDLE ph, h1, h2, hx;
    BYTE *p, *q, *a, *b, *a1, *a2, *m, *pp, *big;
    DWORD sz;
    int count, ok, raised;
    DWORD code;
    BOOL r;

    ph = GetProcessHeap();
    line("GetProcessHeap: non-null %s", yesno(ph != NULL));

    p = (BYTE *)HeapAlloc(ph, 0, 100);
    arm();
    sz = HeapSize(ph, 0, p);
    line("HeapAlloc(100): 8-byte aligned %s, HeapSize %lu err=%s", yesno(((DWORD)p & 7) == 0), sz, leif(sz == (DWORD)-1));
    fill(p, 100, 1);

    q = (BYTE *)HeapAlloc(ph, HEAP_ZERO_MEMORY, 4096);
    line("HEAP_ZERO_MEMORY: zero %s", yesno(q != NULL && all_zero(q, 4096)));
    HeapFree(ph, 0, q);

    q = (BYTE *)HeapReAlloc(ph, 0, p, 10000);
    line("HeapReAlloc grow: contents %s, HeapSize %lu",
         q != NULL && check(q, 100, 1) ? "intact" : "lost", q != NULL ? HeapSize(ph, 0, q) : 0);
    p = q != NULL ? q : p;
    q = (BYTE *)HeapReAlloc(ph, HEAP_ZERO_MEMORY, p, 20000);
    line("HeapReAlloc grow with HEAP_ZERO_MEMORY: extension zero %s",
         yesno(q != NULL && check(q, 100, 1) && all_zero(q + 10000, 10000)));
    p = q != NULL ? q : p;
    q = (BYTE *)HeapReAlloc(ph, HEAP_REALLOC_IN_PLACE_ONLY, p, 50);
    line("HeapReAlloc in-place shrink: same block %s, HeapSize %lu", yesno(q == p), HeapSize(ph, 0, p));
    arm();
    r = HeapFree(ph, 0, p);
    line("HeapFree: ret=%d err=%s", r, leif(r == 0));

    a = (BYTE *)HeapAlloc(ph, 0, 64);
    b = (BYTE *)HeapAlloc(ph, 0, 64);
    arm();
    q = (BYTE *)HeapReAlloc(ph, HEAP_REALLOC_IN_PLACE_ONLY, a, 64 * KB);
    line("HeapReAlloc in-place growth into a neighbour: null %s err=%s", yesno(q == NULL), leif(q == NULL));
    HeapFree(ph, 0, a);
    HeapFree(ph, 0, b);

    h1 = HeapCreate(0, 0, 0);
    h2 = HeapCreate(0, 64 * KB, 128 * KB);
    line("HeapCreate: growable %s, capped %s, distinct from each other and the process heap %s",
         yesno(h1 != NULL), yesno(h2 != NULL), yesno(h1 != h2 && h1 != ph && h2 != ph));

    a1 = (BYTE *)HeapAlloc(h1, 0, 1000);
    a2 = (BYTE *)HeapAlloc(h2, 0, 1000);
    m = (BYTE *)malloc(1000);
    pp = (BYTE *)HeapAlloc(ph, 0, 1000);
    fill(a1, 1000, 11);
    fill(a2, 1000, 22);
    fill(m, 1000, 33);
    fill(pp, 1000, 44);
    line("blocks from four heaps are distinct: %s", yesno(a1 != a2 && a1 != m && a1 != pp && a2 != m && a2 != pp && m != pp));

    big = (BYTE *)HeapAlloc(h1, 0, 8 * MB);
    line("growable heap: 8 MiB block %s", big != NULL && touch_pages(big, 8 * MB, 0x55) ? "ok" : "failed");

    count = 0;
    while (count < 64 && HeapAlloc(h2, 0, 16 * KB) != NULL) {
        count++;
    }
    line("capped heap (128 KiB): 16 KiB blocks before refusal %d", count);
    arm();
    r = HeapValidate(h2, 0, NULL);
    line("HeapValidate(capped): ret=%d err=%s", r, leif(r == 0));

    arm();
    r = HeapDestroy(h1);
    line("HeapDestroy(growable): ret=%d err=%s", r, leif(r == 0));
    ok = check(a2, 1000, 22) && check(m, 1000, 33) && check(pp, 1000, 44);
    line("after destroying one heap the others are intact: %s", yesno(ok));
    arm();
    r = HeapDestroy(h2);
    line("HeapDestroy(capped): ret=%d err=%s", r, leif(r == 0));
    ok = check(m, 1000, 33) && check(pp, 1000, 44);
    line("CRT and process heap blocks still intact: %s", yesno(ok));
    free(m);
    HeapFree(ph, 0, pp);

    hx = HeapCreate(HEAP_GENERATE_EXCEPTIONS, 0, 64 * KB);
    raised = 0;
    code = 0;
    __try {
        for (count = 0; count < 64; count++) {
            HeapAlloc(hx, 0, 16 * KB);
        }
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        raised = 1;
        code = GetExceptionCode();
    }
    line("HEAP_GENERATE_EXCEPTIONS over the cap: raised %s code 0x%08lX", yesno(raised), code);
    HeapDestroy(hx);
}

/* --- local --------------------------------------------------------- */

static void sec_local(void)
{
    HLOCAL l, l2;
    HGLOBAL g, g2;
    BYTE *p;
    UINT flags;

    l = LocalAlloc(LMEM_FIXED | LMEM_ZEROINIT, 100);
    line("LocalAlloc(fixed, zeroinit): zero %s, LocalSize %u",
         yesno(l != NULL && all_zero((BYTE *)l, 100)), LocalSize(l));
    fill((BYTE *)l, 100, 3);
    l2 = LocalReAlloc(l, 5000, LMEM_MOVEABLE);
    line("LocalReAlloc(5000, moveable): contents %s, LocalSize %u",
         l2 != NULL && check((BYTE *)l2, 100, 3) ? "intact" : "lost", LocalSize(l2));
    line("LocalFree: returned null %s", yesno(LocalFree(l2 != NULL ? l2 : l) == NULL));

    l = LocalAlloc(LMEM_MOVEABLE, 200);
    p = (BYTE *)LocalLock(l);
    flags = LocalFlags(l);
    line("LocalAlloc(moveable): handle is not the pointer %s, lock count %u",
         yesno(p != NULL && (void *)p != (void *)l), flags & LMEM_LOCKCOUNT);
    line("LocalHandle(pointer) gives the handle back: %s", yesno(LocalHandle(p) == l));
    LocalUnlock(l);
    line("LocalFree(moveable): returned null %s", yesno(LocalFree(l) == NULL));

    g = GlobalAlloc(GMEM_FIXED, 100);
    line("GlobalAlloc(fixed): usable as a pointer %s, GlobalSize %lu",
         yesno(g != NULL && GlobalLock(g) == (void *)g), GlobalSize(g));
    GlobalUnlock(g);
    line("GlobalFree: returned null %s", yesno(GlobalFree(g) == NULL));

    g = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, 300);
    p = (BYTE *)GlobalLock(g);
    line("GlobalAlloc(moveable, zeroinit): zero %s, handle from pointer %s",
         yesno(p != NULL && all_zero(p, 300)), yesno(GlobalHandle(p) == g));
    fill(p, 300, 9);
    GlobalUnlock(g);
    g2 = GlobalReAlloc(g, 9000, GMEM_MOVEABLE);
    p = (BYTE *)GlobalLock(g2);
    line("GlobalReAlloc(9000): contents %s, GlobalSize %lu",
         p != NULL && check(p, 300, 9) ? "intact" : "lost", GlobalSize(g2));
    GlobalUnlock(g2);
    line("GlobalFree(moveable): returned null %s", yesno(GlobalFree(g2) == NULL));
}

/* --- globalflags --------------------------------------------------- */

/* GlobalFlags is reached through GetProcAddress: the program loads where
   kernel32 lacks it, its other sections intact. */
typedef UINT (WINAPI *global_flags_fn)(HGLOBAL block);

static global_flags_fn global_flags;

/* GlobalFlags of `g`: the flags in hex, its lock count apart, and the
   last error. */
static void show_global_flags(const char *label, HGLOBAL g)
{
    UINT f;
    const char *e;

    arm();
    f = global_flags(g);
    e = leif(f == 0);
    line("GlobalFlags(%s): 0x%04X (lock count %u, the rest 0x%04X) err=%s", label, f, f & GMEM_LOCKCOUNT,
         f & ~(UINT)GMEM_LOCKCOUNT, e);
}

static void sec_globalflags(void)
{
    HGLOBAL g, d;
    void *p;
    int i;
    BOOL r;
    const char *e;

    global_flags = (global_flags_fn)GetProcAddress(GetModuleHandleA("kernel32.dll"), "GlobalFlags");
    line("kernel32 exports GlobalFlags: %s", yesno(global_flags != NULL));
    if (global_flags == NULL) {
        return;
    }
    g = GlobalAlloc(GMEM_FIXED, 64);
    show_global_flags("GMEM_FIXED", g);
    GlobalLock(g);
    show_global_flags("GMEM_FIXED, locked once", g);
    GlobalUnlock(g);
    GlobalFree(g);

    g = GlobalAlloc(GMEM_MOVEABLE, 64);
    show_global_flags("GMEM_MOVEABLE", g);
    GlobalLock(g);
    show_global_flags("GMEM_MOVEABLE, locked once", g);
    GlobalLock(g);
    show_global_flags("GMEM_MOVEABLE, locked twice", g);
    arm();
    r = GlobalUnlock(g);
    e = leif(r == NULL);
    line("GlobalUnlock, of two locks: ret=%d err=%s", r, e);
    show_global_flags("GMEM_MOVEABLE, unlocked once", g);
    arm();
    r = GlobalUnlock(g);
    e = leif(r == NULL);
    line("GlobalUnlock, the last lock: ret=%d err=%s", r, e);
    show_global_flags("GMEM_MOVEABLE, unlocked", g);
    arm();
    r = GlobalUnlock(g);
    e = leif(r == NULL);
    line("GlobalUnlock, not locked: ret=%d err=%s", r, e);
    show_global_flags("GMEM_MOVEABLE, unlocked once too often", g);

    /* The lock count's ceiling: 300 locks, then 300 unlocks. */
    for (i = 0; i < 300; i++) {
        GlobalLock(g);
    }
    show_global_flags("GMEM_MOVEABLE, locked 300 times", g);
    for (i = 0; i < 299; i++) {
        GlobalUnlock(g);
    }
    show_global_flags("GMEM_MOVEABLE, then unlocked 299 times", g);
    arm();
    r = GlobalUnlock(g);
    e = leif(r == NULL);
    line("GlobalUnlock, the 300th: ret=%d err=%s", r, e);
    show_global_flags("GMEM_MOVEABLE, then unlocked 300 times", g);
    GlobalFree(g);

    g = GlobalAlloc(GMEM_MOVEABLE | GMEM_DISCARDABLE, 64);
    show_global_flags("GMEM_MOVEABLE|GMEM_DISCARDABLE", g);
    arm();
    d = GlobalDiscard(g);
    e = leif(d == NULL);
    line("GlobalDiscard: the same handle %s err=%s", yesno(d == g), e);
    show_global_flags("GMEM_MOVEABLE|GMEM_DISCARDABLE, discarded", g);
    arm();
    p = GlobalLock(g);
    e = leif(p == NULL);
    line("GlobalLock of the discarded block: ret null %s err=%s", yesno(p == NULL), e);
    if (p != NULL) {
        GlobalUnlock(g);
    }
    g = GlobalReAlloc(g, 32, GMEM_MOVEABLE);
    show_global_flags("the discarded block, reallocated to 32 bytes", g);
    GlobalFree(g);

    g = GlobalAlloc(GMEM_MOVEABLE, 0);
    show_global_flags("GMEM_MOVEABLE of 0 bytes", g);
    GlobalFree(g);

    g = GlobalAlloc(GMEM_MOVEABLE | GMEM_DDESHARE, 64);
    show_global_flags("GMEM_MOVEABLE|GMEM_DDESHARE", g);
    GlobalFree(g);
    g = GlobalAlloc(GMEM_MOVEABLE | GMEM_NOCOMPACT | GMEM_NODISCARD, 64);
    show_global_flags("GMEM_MOVEABLE|GMEM_NOCOMPACT|GMEM_NODISCARD", g);
    GlobalFree(g);
    g = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, 64);
    show_global_flags("GMEM_MOVEABLE|GMEM_ZEROINIT", g);
    GlobalFree(g);
    g = GlobalAlloc(GMEM_FIXED | GMEM_DISCARDABLE, 64);
    show_global_flags("GMEM_FIXED|GMEM_DISCARDABLE", g);
    GlobalFree(g);

    /* A block from GlobalAlloc's pointer, and handles that are no block. */
    g = GlobalAlloc(GMEM_MOVEABLE, 64);
    p = GlobalLock(g);
    show_global_flags("GlobalHandle of a locked block's pointer", GlobalHandle(p));
    GlobalUnlock(g);
    arm();
    d = GlobalFree(g);
    e = leif(d == NULL);
    line("GlobalFree(moveable): returned null %s err=%s", yesno(d == NULL), e);
    show_global_flags("a freed moveable block", g);
    show_global_flags("NULL", NULL);
}

/* --- virtual ------------------------------------------------------- */

static void sec_virtual(void)
{
    BYTE *p, *big, *c, *q;
    BYTE *many[64];
    int i, ok, nulls;
    BOOL r;

    arm();
    p = (BYTE *)VirtualAlloc(NULL, 1, MEM_RESERVE, PAGE_NOACCESS);
    line("reserve 1 byte: non-null %s, 64 KiB aligned %s err=%s",
         yesno(p != NULL), yesno(((DWORD)p & 0xFFFF) == 0), leif(p == NULL));
    query("reserved byte", p);
    arm();
    r = VirtualFree(p, 0, MEM_RELEASE);
    line("release: ret=%d err=%s", r, leif(r == 0));
    query("released", p);

    big = (BYTE *)VirtualAlloc(NULL, MB, MEM_RESERVE, PAGE_READWRITE);
    line("reserve 1 MiB: non-null %s", yesno(big != NULL));
    if (big == NULL) {
        return;
    }
    arm();
    c = (BYTE *)VirtualAlloc(big + 0x10000, 0x2000, MEM_COMMIT, PAGE_READWRITE);
    line("commit two pages inside: at the requested address %s err=%s", yesno(c == big + 0x10000), leif(c == NULL));
    query("region before the commit", big);
    query("committed pages", big + 0x10000);
    query("region after the commit", big + 0x12000);
    line("committed pages are zero: %s", yesno(c != NULL && all_zero(c, 0x2000)));
    if (c != NULL) {
        fill(c, 0x2000, 7);
    }
    arm();
    r = VirtualFree(big + 0x10000, 0x2000, MEM_DECOMMIT);
    line("decommit: ret=%d err=%s", r, leif(r == 0));
    query("decommitted", big + 0x10000);
    c = (BYTE *)VirtualAlloc(big + 0x10000, 0x2000, MEM_COMMIT, PAGE_READWRITE);
    line("recommit: zero again %s", yesno(c != NULL && all_zero(c, 0x2000)));
    if (c != NULL) {
        fill(c, 0x2000, 8);
    }
    q = (BYTE *)VirtualAlloc(big + 0x11000, 0x2000, MEM_COMMIT, PAGE_READWRITE);
    line("commit overlapping a committed page: ok %s, its contents kept %s",
         yesno(q == big + 0x11000), yesno(c != NULL && check(c, 0x2000, 8)));
    arm();
    r = VirtualFree(big, 0x1000, MEM_RELEASE);
    line("release with a nonzero size: ret=%d err=%s", r, leif(r == 0));
    arm();
    r = VirtualFree(big + 0x10000, 0, MEM_RELEASE);
    line("release not at the allocation base: ret=%d err=%s", r, leif(r == 0));
    arm();
    r = VirtualFree(big, 0, MEM_RELEASE);
    line("release the 1 MiB reservation: ret=%d err=%s", r, leif(r == 0));

    arm();
    p = (BYTE *)VirtualAlloc((void *)0x20000000, 0x10000, MEM_RESERVE, PAGE_READWRITE);
    line("reserve at 0x20000000: returned 0x%08lX err=%s", (DWORD)p, leif(p == NULL));
    arm();
    q = (BYTE *)VirtualAlloc((void *)0x20000000, 0x10000, MEM_RESERVE, PAGE_READWRITE);
    line("reserve the same range again: returned 0x%08lX err=%s", (DWORD)q, leif(q == NULL));
    VirtualFree(p, 0, MEM_RELEASE);
    arm();
    p = (BYTE *)VirtualAlloc((void *)0x30001234, 0x1000, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
    line("reserve+commit at 0x30001234: returned 0x%08lX err=%s", (DWORD)p, leif(p == NULL));
    query("its region", p != NULL ? p : (BYTE *)0x30001234);
    if (p != NULL) {
        VirtualFree((void *)((DWORD)p & 0xFFFF0000u), 0, MEM_RELEASE);
    }
    arm();
    p = (BYTE *)VirtualAlloc((void *)0x40000000, 0x1000, MEM_COMMIT, PAGE_READWRITE);
    line("commit without a reservation: returned 0x%08lX err=%s", (DWORD)p, leif(p == NULL));

    p = (BYTE *)VirtualAlloc(NULL, 3 * 4096, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
    line("reserve+commit 3 pages: zero %s", yesno(p != NULL && all_zero(p, 3 * 4096)));
    VirtualFree(p, 0, MEM_RELEASE);

    nulls = 0;
    ok = 1;
    for (i = 0; i < 64; i++) {
        many[i] = (BYTE *)VirtualAlloc(NULL, 64 * KB, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
        if (many[i] == NULL) {
            nulls++;
        } else {
            many[i][0] = (BYTE)i;
        }
    }
    for (i = 0; i < 64; i++) {
        if (many[i] != NULL) {
            ok &= many[i][0] == (BYTE)i;
            ok &= VirtualFree(many[i], 0, MEM_RELEASE) != 0;
        }
    }
    line("64 reservations of 64 KiB: failures %d, all distinct and released %s", nulls, yesno(ok));

    big = (BYTE *)VirtualAlloc(NULL, 256 * MB, MEM_RESERVE, PAGE_READWRITE);
    line("reserve 256 MiB: non-null %s", yesno(big != NULL));
    if (big != NULL) {
        ok = 1;
        for (i = 0; i < 16; i++) {
            c = (BYTE *)VirtualAlloc(big + i * 16 * MB, 256 * KB, MEM_COMMIT, PAGE_READWRITE);
            ok &= c != NULL && touch_pages(c, 256 * KB, (BYTE)i);
        }
        line("commit 16 pieces of 256 KiB across it: %s", ok ? "ok" : "failed");
        query("an uncommitted gap", big + 8 * MB);
        VirtualFree(big, 0, MEM_RELEASE);
    }

    arm();
    p = (BYTE *)VirtualAlloc(NULL, 0, MEM_RESERVE, PAGE_READWRITE);
    line("reserve 0 bytes: returned 0x%08lX err=%s", (DWORD)p, leif(p == NULL));
    arm();
    p = (BYTE *)VirtualAlloc(NULL, 4096, MEM_RESERVE, 0x7);
    line("reserve with a bad protection: returned 0x%08lX err=%s", (DWORD)p, leif(p == NULL));
    arm();
    p = (BYTE *)VirtualAlloc((void *)0x80000000, 4096, MEM_RESERVE, PAGE_READWRITE);
    line("reserve at 0x80000000: returned 0x%08lX err=%s", (DWORD)p, leif(p == NULL));
    query("0x80000000", (void *)0x80000000);
}

/* --- protect ------------------------------------------------------- */

static DWORD fault_code;
static DWORD fault_info[2];

static int fault_filter(EXCEPTION_POINTERS *ep)
{
    fault_code = ep->ExceptionRecord->ExceptionCode;
    fault_info[0] = ep->ExceptionRecord->NumberParameters > 0 ? ep->ExceptionRecord->ExceptionInformation[0] : 0;
    fault_info[1] = ep->ExceptionRecord->NumberParameters > 1 ? ep->ExceptionRecord->ExceptionInformation[1] : 0;
    return EXCEPTION_EXECUTE_HANDLER;
}

/* Write (or read) one byte at `p` under __try: 0 when it worked. */
static int probe(BYTE *p, int write)
{
    volatile BYTE v;

    fault_code = 0;
    __try {
        if (write) {
            *(volatile BYTE *)p = 0x5A;
        } else {
            v = *(volatile BYTE *)p;
        }
    } __except (fault_filter(GetExceptionInformation())) {
        return 1;
    }
    return 0;
}

static const char rdata_text[] = "read-only";
static const WCHAR rdata_wtext[] = L"read-only";

static int code_probe(void)
{
    return 1;
}

static void sec_protect(void)
{
    BYTE *p;
    DWORD old;
    BOOL r;
    int faulted;

    p = (BYTE *)VirtualAlloc(NULL, 0x3000, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
    if (p == NULL) {
        line("protect: VirtualAlloc failed");
        return;
    }
    fill(p, 0x3000, 1);

    arm();
    r = VirtualProtect(p, 0x1000, PAGE_READONLY, &old);
    line("VirtualProtect read-only: ret=%d old 0x%lX err=%s", r, old, leif(r == 0));
    query("read-only page", p);
    line("read-only page still reads: %s", yesno(!probe(p, 0) && check(p, 0x1000, 1)));
    faulted = probe(p, 1);
    line("write to it: faulted %s code 0x%08lX write %lu address matches %s",
         yesno(faulted), fault_code, fault_info[0], yesno(fault_info[1] == (DWORD)p));
    line("IsBadWritePtr %d IsBadReadPtr %d", IsBadWritePtr(p, 4), IsBadReadPtr(p, 4));

    arm();
    r = VirtualProtect(p + 0x1000, 0x1000, PAGE_NOACCESS, &old);
    line("VirtualProtect no-access: ret=%d old 0x%lX err=%s", r, old, leif(r == 0));
    faulted = probe(p + 0x1000, 0);
    line("read from it: faulted %s code 0x%08lX write %lu", yesno(faulted), fault_code, fault_info[0]);
    line("IsBadReadPtr %d", IsBadReadPtr(p + 0x1000, 4));

    arm();
    r = VirtualProtect(p + 0x2000, 0x1000, PAGE_READWRITE | PAGE_GUARD, &old);
    line("VirtualProtect guard: ret=%d old 0x%lX err=%s", r, old, leif(r == 0));
    faulted = probe(p + 0x2000, 0);
    line("first touch: faulted %s code 0x%08lX", yesno(faulted), fault_code);
    faulted = probe(p + 0x2000, 0);
    line("second touch: faulted %s", yesno(faulted));
    query("guard page after firing", p + 0x2000);

    arm();
    r = VirtualProtect(p, 0x3000, PAGE_READWRITE, &old);
    line("VirtualProtect all back to read-write: ret=%d old 0x%lX err=%s", r, old, leif(r == 0));
    line("contents survived the protection changes: %s", yesno(check(p, 0x3000, 1)));
    arm();
    r = VirtualProtect(p, 0x10000, PAGE_READWRITE, &old);
    line("VirtualProtect past the committed range: ret=%d err=%s", r, leif(r == 0));
    VirtualFree(p, 0, MEM_RELEASE);

    line("IsBadReadPtr(NULL) %d", IsBadReadPtr(NULL, 1));
    line("IsBadWritePtr(.rdata) %d", IsBadWritePtr((void *)rdata_text, 1));
    line("IsBadCodePtr(function) %d", IsBadCodePtr((FARPROC)code_probe));
    line("IsBadStringPtrA(literal) %d", IsBadStringPtrA(rdata_text, 64));
    line("IsBadStringPtrW(literal) %d", IsBadStringPtrW(rdata_wtext, 64));
    line("IsBadReadPtr(0x80000000) %d", IsBadReadPtr((void *)0x80000000, 1));
}

/* --- image --------------------------------------------------------- */

static void sec_image(void)
{
    BYTE *base = (BYTE *)GetModuleHandleA(NULL);
    IMAGE_NT_HEADERS *nt = (IMAGE_NT_HEADERS *)(base + ((IMAGE_DOS_HEADER *)base)->e_lfanew);
    IMAGE_SECTION_HEADER *sec = IMAGE_FIRST_SECTION(nt);
    MEMORY_BASIC_INFORMATION mbi;
    char name[9];
    WORD i;

    query("headers", base);
    VirtualQuery(base, &mbi, sizeof mbi);
    line("headers: allocation base is the image %s", yesno(mbi.AllocationBase == base));
    line("GetModuleHandleW(NULL): the same base %s", yesno((BYTE *)GetModuleHandleW(NULL) == base));
    for (i = 0; i < nt->FileHeader.NumberOfSections; i++) {
        memcpy(name, sec[i].Name, 8);
        name[8] = 0;
        VirtualQuery(base + sec[i].VirtualAddress, &mbi, sizeof mbi);
        line("section %s: protect 0x%lX type 0x%lX same allocation %s",
             name, mbi.Protect, mbi.Type, yesno(mbi.AllocationBase == base));
    }
    query("past the image end", base + nt->OptionalHeader.SizeOfImage);
}

/* --- mapping ------------------------------------------------------- */

/* The named mappings, through the A calls or (wide) their W twins. */
static void named_mappings(int wide)
{
    const char *aw = wide ? "W" : "A";
    const char *tag = wide ? " (W)" : "";
    HANDLE m2, m3, o;
    BYTE *v4;

    arm();
    m2 = wide ? CreateFileMappingW(INVALID_HANDLE_VALUE, NULL, PAGE_READWRITE, 0, 0x10000, L"F2K.memory.map")
              : CreateFileMappingA(INVALID_HANDLE_VALUE, NULL, PAGE_READWRITE, 0, 0x10000, "F2K.memory.map");
    line("named mapping%s: non-null %s err=%s", tag, yesno(m2 != NULL), leif(m2 == NULL));
    arm();
    m3 = wide ? CreateFileMappingW(INVALID_HANDLE_VALUE, NULL, PAGE_READWRITE, 0, 0x10000, L"F2K.memory.map")
              : CreateFileMappingA(INVALID_HANDLE_VALUE, NULL, PAGE_READWRITE, 0, 0x10000, "F2K.memory.map");
    line("named mapping again%s: non-null %s err=%s", tag, yesno(m3 != NULL), leif(m3 == NULL));
    if (m3 != NULL) {
        CloseHandle(m3);
    }
    o = wide ? OpenFileMappingW(FILE_MAP_READ, FALSE, L"F2K.memory.map")
             : OpenFileMappingA(FILE_MAP_READ, FALSE, "F2K.memory.map");
    if (m2 != NULL && o != NULL) {
        v4 = (BYTE *)MapViewOfFile(m2, FILE_MAP_WRITE, 0, 0, 0);
        v4[100] = 0xA5;
        UnmapViewOfFile(v4);
        v4 = (BYTE *)MapViewOfFile(o, FILE_MAP_READ, 0, 0, 0);
        line("OpenFileMapping%s sees the named mapping's data: %s", aw, yesno(v4 != NULL && v4[100] == 0xA5));
        UnmapViewOfFile(v4);
    }
    arm();
    m3 = wide ? OpenFileMappingW(FILE_MAP_READ, FALSE, L"F2K.memory.nosuch")
              : OpenFileMappingA(FILE_MAP_READ, FALSE, "F2K.memory.nosuch");
    line("OpenFileMapping%s(missing): null %s err=%s", aw, yesno(m3 == NULL), leif(m3 == NULL));
    if (m3 != NULL) {
        CloseHandle(m3);
    }
    /* Close every handle, so the W pass creates the name afresh. */
    if (o != NULL) {
        CloseHandle(o);
    }
    CloseHandle(m2);
}

static void sec_mapping(void)
{
    HANDLE m;
    BYTE *v1, *v2, *v3, *v4;
    MEMORY_BASIC_INFORMATION mbi;
    BOOL r;

    arm();
    m = CreateFileMappingA(INVALID_HANDLE_VALUE, NULL, PAGE_READWRITE, 0, MB, NULL);
    line("CreateFileMappingA(paging file, 1 MiB): non-null %s err=%s", yesno(m != NULL), leif(m == NULL));
    if (m == NULL) {
        return;
    }
    v1 = (BYTE *)MapViewOfFile(m, FILE_MAP_WRITE, 0, 0, 0);
    v2 = (BYTE *)MapViewOfFile(m, FILE_MAP_READ, 0, 0, 0);
    line("two views: both mapped %s, distinct %s, zero %s", yesno(v1 != NULL && v2 != NULL),
         yesno(v1 != v2), yesno(v1 != NULL && all_zero(v1, MB)));
    if (v1 == NULL || v2 == NULL) {
        return;
    }
    fill(v1, MB, 77);
    line("a write through one view shows in the other: %s", yesno(check(v2, MB, 77)));
    VirtualQuery(v1, &mbi, sizeof mbi);
    line("view: type 0x%lX protect 0x%lX region 0x%lX", mbi.Type, mbi.Protect, mbi.RegionSize);

    v3 = (BYTE *)MapViewOfFile(m, FILE_MAP_READ, 0, 0x10000, 0x1000);
    line("view at offset 64 KiB: sees the data %s", yesno(v3 != NULL && v3[0] == v1[0x10000]));
    arm();
    v4 = (BYTE *)MapViewOfFile(m, FILE_MAP_READ, 0, 0x1000, 0x1000);
    line("view at offset 4 KiB: null %s err=%s", yesno(v4 == NULL), leif(v4 == NULL));

    named_mappings(0);
    named_mappings(1);

    arm();
    r = CloseHandle(m);
    line("close the mapping handle with views mapped: ret=%d err=%s", r, leif(r == 0));
    line("views still valid: %s", yesno(check(v2, MB, 77)));
    arm();
    r = UnmapViewOfFile(v1);
    line("UnmapViewOfFile: ret=%d err=%s", r, leif(r == 0));
    line("the other view keeps the data: %s", yesno(check(v2, MB, 77)));
    arm();
    r = UnmapViewOfFile(v1);
    line("UnmapViewOfFile again: ret=%d err=%s", r, leif(r == 0));
    if (v3 != NULL) {
        UnmapViewOfFile(v3);
    }
    UnmapViewOfFile(v2);
}

/* --- stack --------------------------------------------------------- */

static DWORD recurse(DWORD depth)
{
    volatile BYTE pad[1024];

    pad[1023] = (BYTE)depth;
    pad[0] = (BYTE)depth;
    if (depth == 0) {
        return 0;
    }
    return recurse(depth - 1) + pad[0] - pad[1023];
}

static int big_local(void)
{
    volatile BYTE buf[64 * 1024];

    buf[0] = 1;
    buf[sizeof buf - 1] = 2;
    return buf[0] + buf[sizeof buf - 1];
}

static volatile DWORD overflow_depth;

static void overflow(void)
{
    volatile BYTE pad[1024];

    pad[0] = 1;
    overflow_depth++;
    overflow();
    pad[1023] = pad[0];
}

/* The stack reservation of the calling thread: its TEB stack base minus
 * the allocation base of the reservation holding a local. */
static DWORD reservation(void)
{
    MEMORY_BASIC_INFORMATION mbi;
    DWORD local = 0;

    VirtualQuery(&local, &mbi, sizeof mbi);
    return fs_dword(0x04) - (DWORD)mbi.AllocationBase;
}

typedef struct {
    DWORD depth_ok;
    DWORD reserve;
    DWORD code;
    DWORD survived;
} stack_report;

static DWORD WINAPI stack_child(LPVOID param)
{
    stack_report *r = (stack_report *)param;
    DWORD kb = r->depth_ok;

    r->depth_ok = recurse(kb) == 0;
    r->reserve = reservation();
    return 0;
}

static DWORD WINAPI overflow_child(LPVOID param)
{
    stack_report *r = (stack_report *)param;

    r->code = 0;
    __try {
        overflow();
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        r->code = GetExceptionCode();
    }
    r->survived = 1;
    return 0;
}

static void child(const char *what, LPTHREAD_START_ROUTINE fn, DWORD stack, stack_report *r)
{
    HANDLE h;
    DWORD w;

    h = CreateThread(NULL, stack, fn, r, 0, NULL);
    if (h == NULL) {
        line("%s: CreateThread failed err=%lu", what, GetLastError());
        return;
    }
    w = WaitForSingleObject(h, WAIT_MS);
    if (w != WAIT_OBJECT_0) {
        line("%s: wait %s", what, wr(w));
    }
    CloseHandle(h);
}

static void sec_stack(void)
{
    MEMORY_BASIC_INFORMATION mbi;
    BYTE *a;
    stack_report r;

    line("main: 256 KiB of recursion %s", recurse(256) == 0 ? "ok" : "failed");
    line("main: a 64 KiB local %s", big_local() == 3 ? "ok" : "failed");
    a = (BYTE *)_alloca(200 * KB);
    a[0] = 1;
    a[200 * KB - 1] = 2;
    line("main: _alloca(200 KiB) %s", a[0] + a[200 * KB - 1] == 3 ? "ok" : "failed");
    line("main: stack reservation 0x%lX", reservation());
    VirtualQuery((void *)(fs_dword(0x08) - 0x1000), &mbi, sizeof mbi);
    line("main: page below the stack limit: protect 0x%lX state 0x%lX", mbi.Protect, mbi.State);

    r.depth_ok = 200;
    child("child with a 256 KiB stack", stack_child, 256 * KB, &r);
    line("child with a 256 KiB stack: 200 KiB of recursion %s, reservation 0x%lX",
         r.depth_ok ? "ok" : "failed", r.reserve);
    r.depth_ok = 3 * 1024;
    child("child with a 4 MiB stack", stack_child, 4 * MB, &r);
    line("child with a 4 MiB stack: 3 MiB of recursion %s, reservation 0x%lX",
         r.depth_ok ? "ok" : "failed", r.reserve);
    r.depth_ok = 512;
    child("child with the default stack", stack_child, 0, &r);
    line("child with the default stack: 512 KiB of recursion %s, reservation 0x%lX",
         r.depth_ok ? "ok" : "failed", r.reserve);

    r.survived = 0;
    overflow_depth = 0;
    child("overflowing child", overflow_child, 0, &r);
    line("overflowing child: caught code 0x%08lX, survived %s", r.code, yesno(r.survived));
}

/* --- query --------------------------------------------------------- */

/* ntdll's NtQuerySection, which no import library declares: reached
 * through GetProcAddress. */
typedef LONG (WINAPI *query_section_fn)(HANDLE, ULONG, PVOID, ULONG, PULONG);

typedef struct {                    /* SectionBasicInformation (0) */
    DWORD BaseAddress;
    DWORD Attributes;
    LARGE_INTEGER Size;
} section_basic_t;

typedef struct {                    /* SectionImageInformation (1), NT 5.0 */
    DWORD TransferAddress;
    DWORD ZeroBits;
    DWORD MaximumStackSize;
    DWORD CommittedStackSize;
    DWORD SubSystemType;
    WORD SubSystemMinorVersion;
    WORD SubSystemMajorVersion;
    DWORD GpValue;
    WORD ImageCharacteristics;
    WORD DllCharacteristics;
    WORD Machine;
    BYTE ImageContainsCode;
    BYTE Spare1;
    DWORD LoaderFlags;
    DWORD Reserved[2];
} section_image_t;

static query_section_fn query_section;

static void basic(const char *label, HANDLE section)
{
    section_basic_t b;
    ULONG len = F2KT_UNTOUCHED;
    LONG st;

    memset(&b, 0xEE, sizeof b);
    st = query_section(section, 0, &b, sizeof b, &len);
    if (st != 0) {
        line("%s: basic 0x%08lX, length %lu", label, st, len);
        return;
    }
    line("%s: basic 0x%08lX, length %lu, base %s, attributes 0x%08lX, size 0x%lX%08lX", label, st, len,
         b.BaseAddress == 0 ? "0" : "nonzero", b.Attributes, b.Size.HighPart, b.Size.LowPart);
}

static void sec_query(void)
{
    char path[MAX_PATH];
    section_basic_t b;
    section_image_t im;
    IMAGE_NT_HEADERS *nt;
    BYTE *own;
    HANDLE paging, reserve, file, data, image, named, mapread, ev;
    ULONG len;
    LONG st;

    query_section = (query_section_fn)GetProcAddress(GetModuleHandleA("ntdll.dll"), "NtQuerySection");
    if (query_section == NULL) {
        line("ntdll's NtQuerySection: not found");
        return;
    }
    line("sizes: basic %u, image %u", (unsigned)sizeof b, (unsigned)sizeof im);
    paging = CreateFileMappingA(INVALID_HANDLE_VALUE, NULL, PAGE_READWRITE, 0, MB, NULL);
    basic("the paging file, 1 MiB, committed", paging);
    reserve = CreateFileMappingA(INVALID_HANDLE_VALUE, NULL, PAGE_READWRITE | SEC_RESERVE, 0, MB, NULL);
    basic("the paging file, 1 MiB, SEC_RESERVE", reserve);

    GetModuleFileNameA(NULL, path, sizeof path);
    file = CreateFileA(path, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, 0, NULL);
    data = CreateFileMappingA(file, NULL, PAGE_READONLY, 0, 0, NULL);
    basic("the program's file, read-only", data);
    image = CreateFileMappingA(file, NULL, PAGE_READONLY | SEC_IMAGE, 0, 0, NULL);
    basic("the program's file, SEC_IMAGE", image);

    own = (BYTE *)GetModuleHandleA(NULL);
    nt = (IMAGE_NT_HEADERS *)(own + ((IMAGE_DOS_HEADER *)own)->e_lfanew);
    memset(&b, 0, sizeof b);
    query_section(image, 0, &b, sizeof b, &len);
    line("  its base the image's ImageBase: %s, its size the image's SizeOfImage: %s",
         yesno(b.BaseAddress == nt->OptionalHeader.ImageBase),
         yesno(b.Size.LowPart == nt->OptionalHeader.SizeOfImage && b.Size.HighPart == 0));

    memset(&im, 0xEE, sizeof im);
    len = F2KT_UNTOUCHED;
    st = query_section(image, 1, &im, sizeof im, &len);
    line("the program's file, SEC_IMAGE: image 0x%08lX, length %lu", st, len);
    if (st == 0) {
        line("  TransferAddress the image's entry: %s",
             yesno(im.TransferAddress
                   == nt->OptionalHeader.ImageBase + nt->OptionalHeader.AddressOfEntryPoint));
        line("  ZeroBits %lu, stack reserve 0x%lX, commit 0x%lX, the header's: %s", im.ZeroBits,
             im.MaximumStackSize, im.CommittedStackSize,
             yesno(im.MaximumStackSize == nt->OptionalHeader.SizeOfStackReserve
                   && im.CommittedStackSize == nt->OptionalHeader.SizeOfStackCommit));
        line("  subsystem %lu, version %u.%u, GpValue 0x%lX", im.SubSystemType, im.SubSystemMajorVersion,
             im.SubSystemMinorVersion, im.GpValue);
        line("  characteristics 0x%04X (the header's 0x%04X), DLL characteristics 0x%04X, machine 0x%04X",
             im.ImageCharacteristics, nt->FileHeader.Characteristics, im.DllCharacteristics, im.Machine);
        line("  contains code %u, spare %u, loader flags 0x%lX, reserved 0x%lX 0x%lX", im.ImageContainsCode,
             im.Spare1, im.LoaderFlags, im.Reserved[0], im.Reserved[1]);
    }

    len = F2KT_UNTOUCHED;
    st = query_section(paging, 1, &im, sizeof im, &len);
    line("the paging file's section, class 1: 0x%08lX, length %lu", st, len);
    len = F2KT_UNTOUCHED;
    st = query_section(data, 1, &im, sizeof im, &len);
    line("the file's data section, class 1: 0x%08lX, length %lu", st, len);
    len = F2KT_UNTOUCHED;
    st = query_section(image, 0, &b, sizeof b - 1, &len);
    line("class 0, one byte short: 0x%08lX, length %lu", st, len);
    len = F2KT_UNTOUCHED;
    st = query_section(image, 0, &im, sizeof b + 4, &len);
    line("class 0, four bytes over: 0x%08lX, length %lu", st, len);
    len = F2KT_UNTOUCHED;
    st = query_section(image, 1, &im, sizeof im - 1, &len);
    line("class 1, one byte short: 0x%08lX, length %lu", st, len);
    len = F2KT_UNTOUCHED;
    st = query_section(image, 2, &im, sizeof im, &len);
    line("class 2: 0x%08lX, length %lu", st, len);
    st = query_section(image, 0, &b, sizeof b, NULL);
    line("class 0, no length pointer: 0x%08lX", st);

    named = CreateFileMappingA(INVALID_HANDLE_VALUE, NULL, PAGE_READWRITE, 0, 0x10000, "F2KQuerySection");
    mapread = OpenFileMappingA(FILE_MAP_READ, FALSE, "F2KQuerySection");
    basic("a handle opened with FILE_MAP_READ only", mapread);
    ev = CreateEventA(NULL, TRUE, FALSE, NULL);
    basic("an event's handle", ev);
    basic("NULL", NULL);

    CloseHandle(ev);
    CloseHandle(mapread);
    CloseHandle(named);
    CloseHandle(image);
    CloseHandle(data);
    CloseHandle(file);
    CloseHandle(reserve);
    CloseHandle(paging);
}

/* --- guardcall ---------------------------------------------------- */

typedef struct {
    int wide;
    int guarded;        /* a guard page was found below the committed stack */
    DWORD ret;
    DWORD err;
    int committed;      /* the page afterwards: committed, no longer a guard */
    int guard_below;    /* the page below it: the new guard page */
} guardcall_t;

/* The lowest page of the stack holding `here` that is a guard page: walk
 * the stack's reservation from its base up to `here`. NULL if none. */
static BYTE *stack_guard(const void *here)
{
    MEMORY_BASIC_INFORMATION m;
    BYTE *p;

    VirtualQuery(here, &m, sizeof m);
    p = (BYTE *)m.AllocationBase;
    while (p < (const BYTE *)here) {
        if (VirtualQuery(p, &m, sizeof m) == 0) {
            break;
        }
        if (m.State == MEM_COMMIT && (m.Protect & PAGE_GUARD)) {
            return (BYTE *)m.BaseAddress;
        }
        p = (BYTE *)m.BaseAddress + m.RegionSize;
    }
    return NULL;
}

static DWORD WINAPI guardcall_thread(LPVOID parameter)
{
    guardcall_t *g = (guardcall_t *)parameter;
    MEMORY_BASIC_INFORMATION m;
    BYTE *guard = stack_guard(&m);

    g->guarded = guard != NULL;
    if (guard == NULL) {
        return 0;
    }
    /* Nothing touches the page before the call: the console writes the
     * title into it. */
    SetLastError(F2KT_UNTOUCHED);
    if (g->wide) {
        g->ret = GetConsoleTitleW((WCHAR *)guard, 2048);
    } else {
        g->ret = GetConsoleTitleA((char *)guard, 4096);
    }
    g->err = GetLastError();
    VirtualQuery(guard, &m, sizeof m);
    g->committed = m.State == MEM_COMMIT && !(m.Protect & PAGE_GUARD);
    VirtualQuery(guard - 4096, &m, sizeof m);
    g->guard_below = m.State == MEM_COMMIT && (m.Protect & PAGE_GUARD) != 0;
    return 0;
}

static void guardcall(int wide)
{
    guardcall_t g;
    HANDLE t;
    DWORD id, w;

    memset(&g, 0, sizeof g);
    g.wide = wide;
    /* 64 KiB committed: the guard page lies well below anything the
     * call's own frames reach. */
    t = CreateThread(NULL, 65536, guardcall_thread, &g, 0, &id);
    w = WaitForSingleObject(t, WAIT_MS);
    CloseHandle(t);
    line("%s into the stack's guard page: the thread's end %s, a guard page found %s",
         wide ? "GetConsoleTitleW" : "GetConsoleTitleA", wr(w), yesno(g.guarded));
    if (g.guarded) {
        line("  ret>0 %s err=%s; the page committed %s, a guard page below it %s",
             yesno(g.ret > 0), leif_of(g.err, g.ret == 0), yesno(g.committed), yesno(g.guard_below));
    }
}

static void sec_guardcall(void)
{
    guardcall(0);
    guardcall(1);
}

/* --- handles ------------------------------------------------------- */

/* GlobalLock, or (local) LocalLock, of `h` under __try: NULL, a pointer
   or a fault, and the error. */
static void try_lock(int local, const char *label, HANDLE h)
{
    void *p = NULL;
    int faulted = 0;
    const char *e;

    arm();
    __try {
        p = local ? LocalLock((HLOCAL)h) : GlobalLock((HGLOBAL)h);
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        faulted = 1;
    }
    e = leif(p == NULL);
    line("%s(%s): %s err=%s", local ? "LocalLock" : "GlobalLock", label,
         faulted ? "faulted" : p == NULL ? "NULL" : "a pointer", e);
}

/* GlobalUnlock, or (local) LocalUnlock, of `h` under __try. */
static void try_unlock(int local, const char *label, HANDLE h)
{
    BOOL r = FALSE;
    int faulted = 0;
    const char *e;

    arm();
    __try {
        r = local ? LocalUnlock((HLOCAL)h) : GlobalUnlock((HGLOBAL)h);
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        faulted = 1;
    }
    e = leif(r == NULL);
    if (faulted) {
        line("%s(%s): faulted err=%s", local ? "LocalUnlock" : "GlobalUnlock", label, e);
    } else {
        line("%s(%s): ret=%d err=%s", local ? "LocalUnlock" : "GlobalUnlock", label, r, e);
    }
}

/* GlobalReAlloc of `g` under __try: NULL, the same handle or another,
   and the error; the result (NULL when it failed or faulted). */
static HGLOBAL try_realloc(const char *label, HGLOBAL g, DWORD size, UINT flags)
{
    HGLOBAL r = NULL;
    int faulted = 0;
    const char *e;

    arm();
    __try {
        r = GlobalReAlloc(g, size, flags);
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        faulted = 1;
    }
    e = leif(r == NULL);
    line("GlobalReAlloc(%s): %s err=%s", label,
         faulted ? "faulted" : r == NULL ? "NULL" : r == g ? "the same handle" : "another handle", e);
    return faulted ? NULL : r;
}

/* GlobalFlags of `g`, as show_global_flags prints it, when kernel32
   exports it. */
static void handle_flags(const char *label, HGLOBAL g)
{
    if (global_flags != NULL) {
        show_global_flags(label, g);
    }
}

/* An allocation with flags outside GMEM_VALID_FLAGS or LMEM_VALID_FLAGS:
   NULL or a block, and the error; a block is freed. */
static void bad_flags(int local, UINT flags)
{
    HANDLE h;
    const char *e;

    arm();
    h = local ? (HANDLE)LocalAlloc(flags, 64) : (HANDLE)GlobalAlloc(flags, 64);
    e = leif(h == NULL);
    line("%s(0x%04X, 64): %s err=%s", local ? "LocalAlloc" : "GlobalAlloc", flags, h == NULL ? "NULL" : "a block", e);
    if (h != NULL) {
        if (local) {
            LocalFree((HLOCAL)h);
        } else {
            GlobalFree((HGLOBAL)h);
        }
    }
}

static void sec_handles(void)
{
    HGLOBAL g, h, spacer;
    HLOCAL l;
    BYTE *p, *q;
    DWORD sz;
    const char *e;

    global_flags = (global_flags_fn)GetProcAddress(GetModuleHandleA("kernel32.dll"), "GlobalFlags");

    /* A freed moveable handle: the handle table's entry no longer marks a
       block, so each call is told so rather than handed a pointer. */
    g = GlobalAlloc(GMEM_MOVEABLE, 64);
    GlobalFree(g);
    try_lock(0, "a freed moveable block", g);
    try_unlock(0, "a freed moveable block", g);
    arm();
    sz = GlobalSize(g);
    e = leif(sz == 0);
    line("GlobalSize(a freed moveable block): %lu err=%s", sz, e);
    try_realloc("a freed moveable block, 128, GMEM_MOVEABLE", g, 128, GMEM_MOVEABLE);
    try_realloc("a freed moveable block, GMEM_MODIFY|GMEM_DISCARDABLE", g, 0, GMEM_MODIFY | GMEM_DISCARDABLE);
    arm();
    h = GlobalFree(g);
    e = leif(h == NULL);
    line("GlobalFree(a freed moveable block): %s err=%s", h == NULL ? "NULL" : h == g ? "the handle" : "another", e);
    l = LocalAlloc(LMEM_MOVEABLE, 64);
    LocalFree(l);
    try_lock(1, "a freed moveable block", l);
    try_unlock(1, "a freed moveable block", l);

    /* GMEM_MODIFY: a fixed block made moveable, a moveable one made
       discardable and back. */
    g = GlobalAlloc(GMEM_FIXED, 64);
    fill((BYTE *)g, 64, 5);
    h = try_realloc("fixed, GMEM_MODIFY|GMEM_MOVEABLE", g, 0, GMEM_MODIFY | GMEM_MOVEABLE);
    if (h == NULL) {
        h = g;
    }
    p = (BYTE *)GlobalLock(h);
    line("GlobalLock of the result: the old pointer %s, contents %s", yesno((void *)p == (void *)g),
         p != NULL && check(p, 64, 5) ? "intact" : "lost");
    handle_flags("fixed made moveable, locked", h);
    GlobalUnlock(h);
    GlobalFree(h);
    g = GlobalAlloc(GMEM_MOVEABLE, 64);
    try_realloc("moveable, GMEM_MODIFY|GMEM_DISCARDABLE", g, 0, GMEM_MODIFY | GMEM_DISCARDABLE);
    handle_flags("moveable made discardable", g);
    try_realloc("discardable, GMEM_MODIFY", g, 0, GMEM_MODIFY);
    handle_flags("then GMEM_MODIFY alone", g);
    GlobalFree(g);

    /* Growing a locked moveable block: without GMEM_MOVEABLE it may only
       grow in place (a block after it stands in the way), with it it may
       move. Verdicts, never addresses. */
    g = GlobalAlloc(GMEM_MOVEABLE, 64);
    p = (BYTE *)GlobalLock(g);
    fill(p, 64, 6);
    spacer = GlobalAlloc(GMEM_FIXED, 64);
    h = GlobalReAlloc(g, 256 * KB, 0);
    q = (BYTE *)GlobalLock(g);
    line("GlobalReAlloc(locked moveable, 256 KiB, 0): the block stayed where it was %s, contents %s",
         yesno(h == NULL || q == p), q != NULL && check(q, 64, 6) ? "intact" : "lost");
    GlobalUnlock(g);
    handle_flags("the locked block after it", g);
    h = GlobalReAlloc(g, 256 * KB, GMEM_MOVEABLE);
    q = (BYTE *)GlobalLock(h != NULL ? h : g);
    line("GlobalReAlloc(locked moveable, 256 KiB, GMEM_MOVEABLE): %s, contents %s",
         h == NULL ? "NULL" : h == g ? "the same handle" : "another handle",
         q != NULL && check(q, 64, 6) ? "intact" : "lost");
    GlobalUnlock(h != NULL ? h : g);
    handle_flags("the locked block after it", h != NULL ? h : g);
    GlobalUnlock(h != NULL ? h : g);
    GlobalFree(h != NULL ? h : g);
    g = GlobalAlloc(GMEM_FIXED, 64);
    fill((BYTE *)g, 64, 7);
    h = GlobalReAlloc(g, 256 * KB, 0);
    line("GlobalReAlloc(fixed, 256 KiB, 0): stayed in place or failed %s, contents %s",
         yesno(h == NULL || h == g), check((BYTE *)(h != NULL ? h : g), 64, 7) ? "intact" : "lost");
    GlobalFree(h != NULL ? h : g);
    GlobalFree(spacer);

    /* Flags outside the valid masks. */
    bad_flags(0, GMEM_MOVEABLE | 0x8000);
    bad_flags(0, GMEM_FIXED | 0x0001);
    bad_flags(0, GMEM_MOVEABLE | GMEM_MODIFY);
    bad_flags(1, LMEM_MOVEABLE | 0x2000);
    bad_flags(1, LMEM_FIXED | 0x8000);
    g = GlobalAlloc(GMEM_MOVEABLE, 64);
    h = try_realloc("moveable, 128, GMEM_MOVEABLE|0x0001", g, 128, GMEM_MOVEABLE | 0x0001);
    GlobalFree(h != NULL ? h : g);
}

/* --- heapcap ------------------------------------------------------- */

/* HeapAlloc of `size` from `heap` under __try: a block, NULL or an
   exception's code, and the error. A block is freed. */
static void heap_try(const char *label, HANDLE heap, DWORD size)
{
    void *p = NULL;
    DWORD code = 0;
    const char *e;

    arm();
    __try {
        p = HeapAlloc(heap, 0, size);
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        code = GetExceptionCode();
    }
    e = leif(p == NULL);
    if (code != 0) {
        line("HeapAlloc(%s, 0x%lX): raised 0x%08lX err=%s", label, size, code, e);
        return;
    }
    line("HeapAlloc(%s, 0x%lX): %s err=%s", label, size, p == NULL ? "NULL" : "a block", e);
    if (p != NULL) {
        HeapFree(heap, 0, p);
    }
}

/* HeapReAlloc of a NULL block under __try. */
static void realloc_null(const char *label, HANDLE heap)
{
    void *p = NULL;
    DWORD code = 0;
    const char *e;

    arm();
    __try {
        p = HeapReAlloc(heap, 0, NULL, 10);
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        code = GetExceptionCode();
    }
    e = leif(p == NULL);
    if (code != 0) {
        line("HeapReAlloc(%s, NULL, 10): raised 0x%08lX err=%s", label, code, e);
    } else {
        line("HeapReAlloc(%s, NULL, 10): %s err=%s", label, p == NULL ? "NULL" : "a block", e);
    }
}

static void sec_heapcap(void)
{
    HANDLE fixed, grow, small, hx;
    void *p;
    int count;
    const char *e;

    /* A heap with a maximum size takes no block past 0x7FFF8 bytes
       (MSDN), however much room it has. */
    fixed = HeapCreate(0, 0, 16 * MB);
    line("HeapCreate(0, 0, 16 MiB): created %s", yesno(fixed != NULL));
    heap_try("16 MiB capped", fixed, 0x7F000);
    heap_try("16 MiB capped", fixed, 0x7FFF8);
    heap_try("16 MiB capped", fixed, 0x7FFF9);
    heap_try("16 MiB capped", fixed, 0x80000);
    heap_try("16 MiB capped", fixed, 0x100000);
    grow = HeapCreate(0, 0, 0);
    heap_try("growable", grow, 0x100000);

    /* A small capped heap filled: the refusal's error. */
    small = HeapCreate(0, 64 * KB, 128 * KB);
    count = 0;
    do {
        arm();
        p = HeapAlloc(small, 0, 16 * KB);
        e = leif(p == NULL);
    } while (p != NULL && ++count < 64);
    line("HeapAlloc(128 KiB capped, 16 KiB) until refused: refused %s, then err=%s", yesno(p == NULL), e);

    /* HEAP_GENERATE_EXCEPTIONS: past the cap, and a NULL block to
       reallocate (on it and on the process heap). */
    hx = HeapCreate(HEAP_GENERATE_EXCEPTIONS, 0, 16 * MB);
    heap_try("16 MiB capped, HEAP_GENERATE_EXCEPTIONS", hx, 0x100000);
    realloc_null("16 MiB capped, HEAP_GENERATE_EXCEPTIONS", hx);
    realloc_null("the process heap", GetProcessHeap());

    HeapDestroy(fixed);
    HeapDestroy(grow);
    HeapDestroy(small);
    HeapDestroy(hx);
}

/* --- largemem ------------------------------------------------------ */

/* GlobalMemoryStatusEx's structure, which the MSVC 6 headers lack. */
typedef struct {
    DWORD dwLength;
    DWORD dwMemoryLoad;
    DWORDLONG ullTotalPhys;
    DWORDLONG ullAvailPhys;
    DWORDLONG ullTotalPageFile;
    DWORDLONG ullAvailPageFile;
    DWORDLONG ullTotalVirtual;
    DWORDLONG ullAvailVirtual;
    DWORDLONG ullAvailExtendedVirtual;
} memstatusex_t;

typedef BOOL (WINAPI *memstatusex_fn)(memstatusex_t *);

/* ntdll's SystemBasicInformation (class 0). */
typedef struct {
    ULONG Reserved;
    ULONG TimerResolution;
    ULONG PageSize;
    ULONG NumberOfPhysicalPages;
    ULONG LowestPhysicalPageNumber;
    ULONG HighestPhysicalPageNumber;
    ULONG AllocationGranularity;
    ULONG MinimumUserModeAddress;
    ULONG MaximumUserModeAddress;
    ULONG ActiveProcessorsAffinityMask;
    CHAR NumberOfProcessors;
} basic_info_t;

typedef LONG (WINAPI *query_system_fn)(ULONG, PVOID, ULONG, PULONG);

#define GIB2 ((DWORDLONG)0x80000000u)
#define GIB4 ((DWORDLONG)1 << 32)

#ifndef IMAGE_FILE_LARGE_ADDRESS_AWARE
#define IMAGE_FILE_LARGE_ADDRESS_AWARE 0x0020
#endif

/* A 32-bit field against 2 GiB and 4 GiB. */
static const char *dw_class(DWORD v)
{
    if (v < 0x7FFFFFFFu) {
        return "below 0x7FFFFFFF";
    }
    if (v == 0x7FFFFFFFu) {
        return "0x7FFFFFFF";
    }
    if (v == 0x80000000u) {
        return "0x80000000";
    }
    if (v == 0xFFFFFFFFu) {
        return "0xFFFFFFFF";
    }
    return "between 2 and 4 GiB";
}

/* A 64-bit field against 2 GiB and 4 GiB. */
static const char *ull_class(DWORDLONG v)
{
    if (v < GIB2) {
        return "below 2 GiB";
    }
    if (v < GIB4) {
        return "2 to 4 GiB";
    }
    return "4 GiB or more";
}

static void sec_largemem(void)
{
    MEMORYSTATUS ms;
    memstatusex_t mx;
    basic_info_t bi;
    memstatusex_fn status_ex;
    query_system_fn query_system;
    IMAGE_DOS_HEADER *dos;
    IMAGE_NT_HEADERS *nt;
    DWORDLONG pages;
    LONG st;
    BOOL r;

    dos = (IMAGE_DOS_HEADER *)GetModuleHandleA(NULL);
    nt = (IMAGE_NT_HEADERS *)((BYTE *)dos + dos->e_lfanew);
    line("this program linked /LARGEADDRESSAWARE: %s",
         yesno((nt->FileHeader.Characteristics & IMAGE_FILE_LARGE_ADDRESS_AWARE) != 0));

    status_ex = (memstatusex_fn)GetProcAddress(GetModuleHandleA("kernel32.dll"), "GlobalMemoryStatusEx");
    if (status_ex == NULL) {
        line("GlobalMemoryStatusEx: not found");
        return;
    }
    ZeroMemory(&mx, sizeof mx);
    mx.dwLength = sizeof mx;
    arm();
    r = status_ex(&mx);
    line("GlobalMemoryStatusEx: ret=%d err=%s length %lu", r, leif(r == 0), mx.dwLength);
    ZeroMemory(&ms, sizeof ms);
    GlobalMemoryStatus(&ms);
    line("GlobalMemoryStatus: length %lu", ms.dwLength);

    /* Each field, the 32-bit value's class against the 64-bit one's; the
       totals compared exactly (the available amounts move between the
       two calls). */
    line("total physical: dwTotalPhys %s, ullTotalPhys %s, equal %s", dw_class(ms.dwTotalPhys),
         ull_class(mx.ullTotalPhys), yesno(ms.dwTotalPhys == mx.ullTotalPhys));
    line("available physical: dwAvailPhys %s, ullAvailPhys %s", dw_class(ms.dwAvailPhys),
         ull_class(mx.ullAvailPhys));
    line("total page file: dwTotalPageFile %s, ullTotalPageFile %s, equal %s", dw_class(ms.dwTotalPageFile),
         ull_class(mx.ullTotalPageFile), yesno(ms.dwTotalPageFile == mx.ullTotalPageFile));
    line("available page file: dwAvailPageFile %s, ullAvailPageFile %s", dw_class(ms.dwAvailPageFile),
         ull_class(mx.ullAvailPageFile));
    line("dwAvailPhys plus dwAvailPageFile below 2 GiB: %s",
         yesno((DWORDLONG)ms.dwAvailPhys + ms.dwAvailPageFile < GIB2));
    line("total virtual: dwTotalVirtual 0x%08lX, ullTotalVirtual the same %s", ms.dwTotalVirtual,
         yesno(ms.dwTotalVirtual == mx.ullTotalVirtual));
    line("available virtual: dwAvailVirtual %s, ullAvailVirtual %s, ullAvailExtendedVirtual 0 %s",
         dw_class(ms.dwAvailVirtual), ull_class(mx.ullAvailVirtual), yesno(mx.ullAvailExtendedVirtual == 0));
    line("memory load at most 100: %s and %s", yesno(ms.dwMemoryLoad <= 100), yesno(mx.dwMemoryLoad <= 100));

    /* What the kernel counts: the physical pages times the page size. */
    query_system = (query_system_fn)GetProcAddress(GetModuleHandleA("ntdll.dll"), "NtQuerySystemInformation");
    if (query_system == NULL) {
        line("ntdll's NtQuerySystemInformation: not found");
        return;
    }
    ZeroMemory(&bi, sizeof bi);
    st = query_system(0, &bi, sizeof bi, NULL);
    pages = (DWORDLONG)bi.NumberOfPhysicalPages * bi.PageSize;
    line("NtQuerySystemInformation(basic): 0x%08lX, physical pages times the page size %s, ullTotalPhys's %s",
         (DWORD)st, ull_class(pages), yesno(pages == mx.ullTotalPhys));
}

/* --- heaperr ------------------------------------------------------- */

static void sec_heaperr(void)
{
    HANDLE capped, grow;
    HGLOBAL g;
    HLOCAL l;
    void *p, *q;
    BOOL r;
    const char *e;

    /* The threshold to the byte: 0x7EFF8 plus the 8-byte header is
       0x7F000. */
    capped = HeapCreate(0, 0, 16 * MB);
    grow = HeapCreate(0, 0, 0);
    heap_try("16 MiB capped", capped, 0x7EFF8);
    heap_try("16 MiB capped", capped, 0x7EFF9);
    heap_try("growable", grow, 0x7EFF9);

    /* A block grown past it, then a freed block reallocated and freed. */
    p = HeapAlloc(capped, 0, 64);
    arm();
    q = HeapReAlloc(capped, 0, p, 0x80000);
    e = leif(q == NULL);
    line("HeapReAlloc(16 MiB capped, a block, 0x80000): %s err=%s", q == NULL ? "NULL" : "a block", e);
    HeapFree(capped, 0, q != NULL ? q : p);
    p = q != NULL ? q : p;
    arm();
    q = HeapReAlloc(capped, 0, p, 128);
    e = leif(q == NULL);
    line("HeapReAlloc(16 MiB capped, a freed block, 128): %s err=%s", q == NULL ? "NULL" : "a block", e);
    arm();
    r = HeapFree(capped, 0, p);
    e = leif(r == 0);
    line("HeapFree(16 MiB capped, a freed block): ret=%d err=%s", r, e);

    /* A fixed block has no lock to release. */
    g = GlobalAlloc(GMEM_FIXED, 16);
    arm();
    r = GlobalUnlock(g);
    e = leif(r == NULL);
    line("GlobalUnlock(a fixed block): ret=%d err=%s", r, e);
    GlobalFree(g);
    l = LocalAlloc(LMEM_FIXED, 16);
    arm();
    r = LocalUnlock(l);
    e = leif(r == NULL);
    line("LocalUnlock(a fixed block): ret=%d err=%s", r, e);
    LocalFree(l);

    HeapDestroy(capped);
    HeapDestroy(grow);
}

static const section_t sections[] = {
    { "sysinfo", sec_sysinfo, 0 },
    { "malloc", sec_malloc, 0 },
    { "heap", sec_heap, 0 },
    { "local", sec_local, 0 },
    { "virtual", sec_virtual, 0 },
    { "protect", sec_protect, 0 },
    { "image", sec_image, 0 },
    { "mapping", sec_mapping, 0 },
    { "stack", sec_stack, 0 },
    { "query", sec_query, 0 },
    { "guardcall", sec_guardcall, 0 },
    { "globalflags", sec_globalflags, 0 },
    { "handles", sec_handles, 0 },
    { "heapcap", sec_heapcap, 0 },
    { "heaperr", sec_heaperr, 0 },
    /* Listed as interactive for capture.bat's sake alone: its block is a
       3 GiB machine's, taken by hand into overrides.txt (see the top). */
    { "largemem", sec_largemem, F2KT_INTERACTIVE },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("memory", sections, argc, argv);
}
