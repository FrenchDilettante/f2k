/*
 * dmabufsys.c - dmabuf's driver, dmabuf.sys: hal.dll's DMA routines for
 * a bus-master device, HalGetAdapter, HalAllocateCommonBuffer and
 * HalFreeCommonBuffer (its five parameters: the adapter, the length, the
 * logical address, the virtual address, CacheEnabled), with ntoskrnl's
 * MmGetPhysicalAddress to see each buffer's pages, and the DDK's
 * HalGetDmaAlignmentRequirement. dmabuf.c, the companion program,
 * describes the sections (common/f2kd.h, the protocol).
 *
 * No transfer is ever started and no device is touched: the adapter is a
 * description of a 32-bit PCI bus master (scatter/gather, so the HAL
 * allocates no map registers for it), and the buffers are only written
 * and read by the processor. Addresses print as relations (aligned, the
 * physical address of the virtual one, contiguous, below 4 GiB); the
 * contents of fresh memory never print.
 *
 * Build: tests\build.bat dmabuf (its :kernelmode label: cl /Gz ...
 * dmabufsys.c, link /DRIVER ... hal.lib ntoskrnl.lib /OUT:dmabuf.sys)
 */

#define F2KD_NAME "dmabuf"
#include "../common/f2kd.h"

/* A 32-bit scatter/gather PCI bus master, its longest transfer `length`. */
static PADAPTER_OBJECT get_adapter(ULONG length, ULONG *map_registers)
{
    DEVICE_DESCRIPTION description;

    RtlZeroMemory(&description, sizeof description);
    description.Version = DEVICE_DESCRIPTION_VERSION;
    description.Master = TRUE;
    description.ScatterGather = TRUE;
    description.Dma32BitAddresses = TRUE;
    description.InterfaceType = PCIBus;
    description.BusNumber = 0;
    description.MaximumLength = length;
    *map_registers = 0xF2F2F2F2;
    return HalGetAdapter(&description, map_registers);
}

static void sec_adapter(void)
{
    static const ULONG lengths[] = { 0x1000, 0x10000, 0x100000 };
    PADAPTER_OBJECT adapter;
    ULONG map_registers;
    ULONG i;

    for (i = 0; i < sizeof lengths / sizeof lengths[0]; i++) {
        adapter = get_adapter(lengths[i], &map_registers);
        line("HalGetAdapter(32-bit scatter/gather PCI bus master, MaximumLength 0x%lX): %s, map registers=%lu",
             lengths[i], adapter != NULL ? "non-NULL" : "NULL", map_registers);
    }
}

/* One common buffer: allocated, looked at page by page, written and read
 * back, freed. */
static void one_buffer(PADAPTER_OBJECT adapter, ULONG length, BOOLEAN cached)
{
    PHYSICAL_ADDRESS logical;
    PHYSICAL_ADDRESS physical;
    PUCHAR va;
    ULONG pages;
    ULONG page;
    ULONG i;
    int contiguous = 1;
    int below = 1;
    int readback = 1;

    logical.QuadPart = 0;
    va = (PUCHAR)HalAllocateCommonBuffer(adapter, length, &logical, cached);
    line("HalAllocateCommonBuffer(%lu bytes, CacheEnabled=%s): %s", length, cached ? "TRUE" : "FALSE",
         va != NULL ? "a buffer" : "NULL");
    if (va == NULL) {
        return;
    }
    physical = MmGetPhysicalAddress(va);
    pages = ADDRESS_AND_SIZE_TO_SPAN_PAGES(va, length);
    for (page = 1; page < pages; page++) {
        PHYSICAL_ADDRESS next = MmGetPhysicalAddress((PUCHAR)PAGE_ALIGN(va) + page * PAGE_SIZE);
        contiguous = contiguous && next.QuadPart == (physical.QuadPart & ~(LONGLONG)(PAGE_SIZE - 1)) + page * PAGE_SIZE;
        below = below && next.HighPart == 0;
    }
    below = below && logical.HighPart == 0 && physical.HighPart == 0;
    for (i = 0; i < length; i++) {
        va[i] = (UCHAR)(i * 7 + 1);
    }
    for (i = 0; i < length; i++) {
        readback = readback && va[i] == (UCHAR)(i * 7 + 1);
    }
    line("  the virtual address page-aligned: %s, the logical address page-aligned: %s",
         yesno(BYTE_OFFSET(va) == 0), yesno((logical.LowPart & (PAGE_SIZE - 1)) == 0));
    line("  the logical address is MmGetPhysicalAddress(the virtual one): %s",
         yesno(logical.QuadPart == physical.QuadPart));
    line("  pages=%lu, physically contiguous: %s, below 4 GiB: %s, written and read back: %s", pages,
         yesno(contiguous), yesno(below), yesno(readback));
    HalFreeCommonBuffer(adapter, length, logical, va, cached);
    line("  HalFreeCommonBuffer: returned");
}

static void sec_common(void)
{
    static const ULONG lengths[] = { 1, PAGE_SIZE, 3 * PAGE_SIZE, 0x10000 };
    PADAPTER_OBJECT adapter;
    ULONG map_registers;
    ULONG i;

    adapter = get_adapter(0x10000, &map_registers);
    line("HalGetAdapter: %s", adapter != NULL ? "non-NULL" : "NULL");
    if (adapter == NULL) {
        return;
    }
    for (i = 0; i < sizeof lengths / sizeof lengths[0]; i++) {
        one_buffer(adapter, lengths[i], TRUE);
        one_buffer(adapter, lengths[i], FALSE);
    }
}

/* Two small buffers at once: whether they share a page. */
static void sec_small(void)
{
    PADAPTER_OBJECT adapter;
    ULONG map_registers;
    PHYSICAL_ADDRESS la, lb;
    PUCHAR a, b;

    adapter = get_adapter(0x10000, &map_registers);
    if (adapter == NULL) {
        line("HalGetAdapter: NULL");
        return;
    }
    la.QuadPart = 0;
    lb.QuadPart = 0;
    a = (PUCHAR)HalAllocateCommonBuffer(adapter, 16, &la, TRUE);
    b = (PUCHAR)HalAllocateCommonBuffer(adapter, 16, &lb, TRUE);
    line("two 16-byte common buffers: %s, %s", a != NULL ? "a buffer" : "NULL", b != NULL ? "a buffer" : "NULL");
    if (a != NULL && b != NULL) {
        line("  they share a page: %s, each page-aligned: %s", yesno(PAGE_ALIGN(a) == PAGE_ALIGN(b)),
             yesno(BYTE_OFFSET(a) == 0 && BYTE_OFFSET(b) == 0));
    }
    if (b != NULL) {
        HalFreeCommonBuffer(adapter, 16, lb, b, TRUE);
    }
    if (a != NULL) {
        HalFreeCommonBuffer(adapter, 16, la, a, TRUE);
    }
}

static void sec_align(void)
{
    /* On x86 the DDK defines it as the constant 1; elsewhere it is
     * hal.dll's routine. */
    ULONG alignment = HalGetDmaAlignmentRequirement();

    line("HalGetDmaAlignmentRequirement()=%lu", alignment);
    line("the driver's device: AlignmentRequirement=0x%08lX, HalGetDmaAlignmentRequirement() - 1: %s",
         f2kd_device->AlignmentRequirement, yesno(f2kd_device->AlignmentRequirement == alignment - 1));
}

static const f2kd_section_t sections[] = {
    { "adapter", sec_adapter },
    { "common", sec_common },
    { "small", sec_small },
    { "align", sec_align },
    { NULL, NULL }
};

F2KD_FIXTURE(sections, NULL, NULL, NULL, NULL)
