/*
 * halportwsys.c - halportw's driver, halportw.sys: hal.dll's wide port
 * writes, WRITE_PORT_USHORT, WRITE_PORT_ULONG and their BUFFER forms,
 * over the CMOS/RTC index port (0x70). halportw.c, the companion
 * program, describes the sections (common/f2kd.h, the protocol).
 *
 * A wide write at 0x70 is not single-port: the low byte lands on 0x70
 * (the RTC index) and the following bytes on 0x71 (the RTC data port),
 * 0x72/0x73 (the extended pair). So every value written here is
 * CONSTRUCTED to be state-preserving under any port-model behavior,
 * instead of read back and written back (the index port does not read
 * back the index on the capture machine or on QEMU, so a read-back
 * value could carry the NMI bit). The construction: every index-position
 * byte is 0x0D - a re-select of status register D, bit 7 clear so NMI
 * stays enabled - and every data-position byte is that register's own
 * current value, read first through the data port. Under a per-port
 * split the data bytes land on read-only register D (writes ignored) or
 * on the extended RAM byte with its own value (a no-op); under an
 * 0x72/0x73-alias model the same bytes re-select D and write D's own
 * value to it; under a low-byte-only or low-word-only model only the
 * index re-select (and at most the ignored register-D write) happens.
 * Even a reverse-order split is safe: prepare() leaves the main index
 * at D immediately before each write.
 *
 * Nothing else is ever written: no data port write carries a foreign
 * value, no setup register is touched, and the reads are the established
 * safe ones (register D selected before every data read; register C,
 * whose read clears the RTC's interrupt flags, is never selected).
 * What prints are relations only - register D and the extended data
 * port read the same after each write - never a port's value.
 *
 * Build: tests\build.bat halportw (its :kernelmode label: cl /Gz ...
 * halportwsys.c, link /DRIVER ... hal.lib ntoskrnl.lib /OUT:halportw.sys)
 */

#define F2KD_NAME "halportw"
#include "../common/f2kd.h"

#define CMOS_INDEX 0x70
#define CMOS_DATA 0x71
#define CMOS_EXT_INDEX 0x72
#define CMOS_EXT_DATA 0x73
#define RTC_STATUS_D 0x0D

/* The shape's reference values and the after-reads, as file scope so
 * prepare(), the writes and read_after() share them. */
static UCHAR d_main, d_ext, main_after, ext_after;

/* Both indexes to 0x0D: the extended select first (in the alias case it
 * also sets the main index), the main select last, so the main index
 * stands at status register D either way. */
static void select_both(void)
{
    WRITE_PORT_UCHAR((PUCHAR)CMOS_EXT_INDEX, RTC_STATUS_D);
    WRITE_PORT_UCHAR((PUCHAR)CMOS_INDEX, RTC_STATUS_D);
}

/* The reference reads: register D through the data port, and the
 * extended data port with the extended index at 0x0D. */
static void prepare(void)
{
    select_both();
    d_main = READ_PORT_UCHAR((PUCHAR)CMOS_DATA);
    d_ext = READ_PORT_UCHAR((PUCHAR)CMOS_EXT_DATA);
}

/* The same reads after a write, for the relations. */
static void read_after(void)
{
    select_both();
    main_after = READ_PORT_UCHAR((PUCHAR)CMOS_DATA);
    ext_after = READ_PORT_UCHAR((PUCHAR)CMOS_EXT_DATA);
}

/* The constructed values: index bytes 0x0D, data bytes the registers'
 * own current values. */
static USHORT wide_word(void)
{
    return (USHORT)(RTC_STATUS_D | (d_main << 8));
}

static ULONG wide_long(void)
{
    return (ULONG)RTC_STATUS_D | ((ULONG)d_main << 8)
         | ((ULONG)RTC_STATUS_D << 16) | ((ULONG)d_ext << 24);
}

static void sec_wide(void)
{
    prepare();

    WRITE_PORT_USHORT((PUSHORT)CMOS_INDEX, wide_word());
    read_after();
    line("WRITE_PORT_USHORT(the index port, constructed same-value): register D read the same after: %s",
         yesno(main_after == d_main));

    WRITE_PORT_ULONG((PULONG)CMOS_INDEX, wide_long());
    read_after();
    line("WRITE_PORT_ULONG(the index port, constructed same-value): register D read the same after: %s",
         yesno(main_after == d_main));
    line("  the extended data port reads the same after: %s",
         yesno(ext_after == d_ext));
}

static void sec_widebuf(void)
{
    USHORT buf16[3];
    ULONG buf32[2];
    ULONG i;

    prepare();

    for (i = 0; i < 3; i++) {
        buf16[i] = wide_word();
    }
    WRITE_PORT_BUFFER_USHORT((PUSHORT)CMOS_INDEX, buf16, 3);
    read_after();
    line("WRITE_PORT_BUFFER_USHORT(the index port, 3 constructed values): register D read the same after: %s",
         yesno(main_after == d_main));

    for (i = 0; i < 2; i++) {
        buf32[i] = wide_long();
    }
    WRITE_PORT_BUFFER_ULONG((PULONG)CMOS_INDEX, buf32, 2);
    read_after();
    line("WRITE_PORT_BUFFER_ULONG(the index port, 2 constructed values): register D read the same after: %s",
         yesno(main_after == d_main));
    line("  the extended data port reads the same after: %s",
         yesno(ext_after == d_ext));

    WRITE_PORT_BUFFER_USHORT((PUSHORT)CMOS_INDEX, buf16, 0);
    read_after();
    line("WRITE_PORT_BUFFER_USHORT(the index port, 0): register D read the same after: %s",
         yesno(main_after == d_main));

    WRITE_PORT_BUFFER_ULONG((PULONG)CMOS_INDEX, buf32, 0);
    read_after();
    line("WRITE_PORT_BUFFER_ULONG(the index port, 0): register D read the same after: %s",
         yesno(main_after == d_main));
}

static const f2kd_section_t sections[] = {
    { "wide", sec_wide },
    { "widebuf", sec_widebuf },
    { NULL, NULL }
};

F2KD_FIXTURE(sections, NULL, NULL, NULL, NULL)
