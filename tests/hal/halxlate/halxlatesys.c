/*
 * halxlatesys.c - halxlate's driver, halxlate.sys: hal.dll's
 * HalTranslateBusAddress, the bus address translated to a physical
 * address. halxlate.c, the companion program, describes the section
 * (common/f2kd.h, the protocol).
 *
 * The routine only computes an address: it maps nothing, touches no
 * hardware and starts no transfer, so the probes are safe on any
 * machine. Four translations - Isa and PCIBus, bus 0, memory space
 * 0xB8000 (the VGA text buffer's bus address) and port space 0x70 (the
 * CMOS/RTC index port) - each printing relations only: the return, the
 * translated address the same as the bus address, the address space
 * unchanged. The address space values are the contract header's own
 * (0 memory, 1 port); no absolute translated value prints.
 *
 * HalTranslateBusAddress sits inside the ntddk extract of the HAL
 * contract header, so the DDK declares it and no declaration is needed
 * here.
 *
 * Build: tests\build.bat halxlate (its :kernelmode label: cl /Gz ...
 * halxlatesys.c, link /DRIVER ... hal.lib ntoskrnl.lib /OUT:halxlate.sys)
 */

#define F2KD_NAME "halxlate"
#include "../common/f2kd.h"

/* One translation: the return, and the two relations - the translated
 * address the same as the bus address, the address space unchanged. */
static void one_xlate(const char *bus_name, INTERFACE_TYPE bus, const char *space_name,
                      ULONG space, ULONG address)
{
    PHYSICAL_ADDRESS bus_address;
    PHYSICAL_ADDRESS translated;
    ULONG address_space;
    BOOLEAN ok;

    bus_address.QuadPart = address;
    translated.QuadPart = 0;
    address_space = space;
    ok = HalTranslateBusAddress(bus, 0, bus_address, &address_space, &translated);
    line("HalTranslateBusAddress(%s, bus 0, %s 0x%lX): true: %s",
         bus_name, space_name, address, yesno(ok == TRUE));
    line("  the translated address the same as the bus address: %s, the address space unchanged: %s",
         yesno(ok == TRUE && translated.QuadPart == bus_address.QuadPart),
         yesno(address_space == space));
}

static void sec_xlate(void)
{
    /* Address space 0 is memory, 1 is port (the contract header's
     * values for HalTranslateBusAddress's AddressSpace). */
    one_xlate("Isa", Isa, "memory", 0, 0xB8000);
    one_xlate("Isa", Isa, "port", 1, 0x70);
    one_xlate("PCIBus", PCIBus, "memory", 0, 0xB8000);
    one_xlate("PCIBus", PCIBus, "port", 1, 0x70);
}

static const f2kd_section_t sections[] = {
    { "xlate", sec_xlate },
    { NULL, NULL }
};

F2KD_FIXTURE(sections, NULL, NULL, NULL, NULL)
