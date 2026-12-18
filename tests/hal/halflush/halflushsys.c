/*
 * halflushsys.c - halflush's driver, halflush.sys: hal.dll's common-buffer
 * DMA round trip - HalGetAdapter, HalAllocateCommonBuffer, the buffer
 * written and read back by the processor, HalFlushCommonBuffer of the
 * buffer, HalFreeCommonBuffer - with ntoskrnl's MmGetSystemRoutineAddress
 * resolving HalFlushCommonBuffer by name beside the call. halflush.c, the
 * companion program, describes the section (common/f2kd.h, the protocol).
 *
 * No transfer is started and no device is touched: the adapter is a
 * description of a 32-bit scatter/gather PCI bus master (as tests/hal/
 * dmabuf's get_adapter), and the buffer is only written and read by the
 * processor. Addresses print as verdicts (page-aligned, below 4 GiB),
 * never as values.
 *
 * HalFlushCommonBuffer has no Microsoft documentation (absent from the
 * DDK's headers, from MSDN/Learn - its page 404s), so its prototype is
 * written here as a plain fact on the owner's settled ruling: the era
 * hal.lib (Oct 26 1999) decorates the export _HalFlushCommonBuffer@20 -
 * 20 argument bytes, 4+4+8+4 - the four-argument BOOLEAN NTAPI shape
 * (PADAPTER_OBJECT AdapterObject, ULONG Length, PHYSICAL_ADDRESS
 * LogicalAddress, PVOID VirtualAddress), cross-validated against nine
 * documented signatures in the same lib. The
 * section resolves the name through MmGetSystemRoutineAddress (a pure
 * lookup) and then calls it on the driver's own one-page buffer, printing
 * the return and a contents-unchanged verdict; what the real machine
 * returns is pinned, not assumed.
 *
 * MmGetSystemRoutineAddress is declared here as the contract header
 * declares it (identical if the DDK's own headers declare it too), like
 * halclock's own declarations; it answers from the kernel or the HAL.
 *
 * Build: tests\build.bat halflush (its :kernelmode label: cl /Gz ...
 * halflushsys.c, link /DRIVER ... hal.lib ntoskrnl.lib /OUT:halflush.sys)
 */

#define F2KD_NAME "halflush"
#include "../common/f2kd.h"

NTKERNELAPI PVOID MmGetSystemRoutineAddress(PUNICODE_STRING SystemRoutineName);

/* HalFlushCommonBuffer, written here as a plain fact - no header declares
 * it - on the owner's settled ruling: the era hal.lib decorates the export
 * _HalFlushCommonBuffer@20 (20 argument bytes, 4+4+8+4), the four-argument
 * shape, cross-validated against nine documented signatures in the same
 * lib. NTHALAPI: imported from hal.dll, stdcall under /Gz. */
NTHALAPI BOOLEAN HalFlushCommonBuffer(PADAPTER_OBJECT AdapterObject, ULONG Length,
                                       PHYSICAL_ADDRESS LogicalAddress, PVOID VirtualAddress);

/* The same shape as a pointer type, for the MmGetSystemRoutineAddress
 * lookup beside the call. */
typedef BOOLEAN (NTAPI *flush_common_buffer_t)(PADAPTER_OBJECT AdapterObject, ULONG Length,
                                               PHYSICAL_ADDRESS LogicalAddress,
                                               PVOID VirtualAddress);

/* A 32-bit scatter/gather PCI bus master, its longest transfer `length`
 * (as dmabuf's get_adapter). */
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

static void sec_flush(void)
{
    PADAPTER_OBJECT adapter;
    ULONG map_registers;
    PHYSICAL_ADDRESS logical;
    PUCHAR va;
    ULONG i;
    int readback;
    BOOLEAN flushed;
    UNICODE_STRING name;
    flush_common_buffer_t flush;

    adapter = get_adapter(0x10000, &map_registers);
    line("HalGetAdapter(32-bit scatter/gather PCI bus master): %s",
         adapter != NULL ? "non-NULL" : "NULL");
    if (adapter == NULL) {
        return;
    }

    logical.QuadPart = 0;
    va = (PUCHAR)HalAllocateCommonBuffer(adapter, PAGE_SIZE, &logical, TRUE);
    line("HalAllocateCommonBuffer(one page, CacheEnabled=TRUE): %s",
         va != NULL ? "a buffer" : "NULL");
    if (va == NULL) {
        return;
    }
    line("  the virtual address page-aligned, the logical address below 4 GiB: %s",
         yesno(BYTE_OFFSET(va) == 0 && logical.HighPart == 0));

    for (i = 0; i < PAGE_SIZE; i++) {
        va[i] = (UCHAR)(i * 7 + 1);
    }
    readback = 1;
    for (i = 0; i < PAGE_SIZE; i++) {
        readback = readback && va[i] == (UCHAR)(i * 7 + 1);
    }
    line("  written and read back: %s", yesno(readback));

    /* Resolve HalFlushCommonBuffer by name (a pure lookup), then call it
     * on the settled signature: the driver's own buffer, no transfer
     * started, no device touched. */
    name.Buffer = (WCHAR *)L"HalFlushCommonBuffer";
    name.Length = (USHORT)(sizeof(L"HalFlushCommonBuffer") - sizeof(WCHAR));
    name.MaximumLength = (USHORT)sizeof(L"HalFlushCommonBuffer");
    flush = (flush_common_buffer_t)MmGetSystemRoutineAddress(&name);
    line("MmGetSystemRoutineAddress(HalFlushCommonBuffer): resolved: %s", yesno(flush != NULL));

    flushed = HalFlushCommonBuffer(adapter, PAGE_SIZE, logical, va);
    line("HalFlushCommonBuffer(the one-page buffer): true: %s", yesno(flushed == TRUE));
    readback = 1;
    for (i = 0; i < PAGE_SIZE; i++) {
        readback = readback && va[i] == (UCHAR)(i * 7 + 1);
    }
    line("  the contents unchanged after the flush: %s", yesno(readback));

    HalFreeCommonBuffer(adapter, PAGE_SIZE, logical, va, TRUE);
    line("HalFreeCommonBuffer: returned");
}

static const f2kd_section_t sections[] = {
    { "flush", sec_flush },
    { NULL, NULL }
};

F2KD_FIXTURE(sections, NULL, NULL, NULL, NULL)
