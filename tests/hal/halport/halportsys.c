/*
 * halportsys.c - halport's driver, halport.sys: hal.dll's port access
 * routines, READ_PORT_UCHAR/USHORT/ULONG and their BUFFER forms, and
 * WRITE_PORT_UCHAR and WRITE_PORT_BUFFER_UCHAR, over the CMOS/RTC index
 * and data ports (0x70/0x71; a dword read at 0x70 also reads 0x72/0x73).
 * halport.c, the companion program, describes the sections (common/f2kd.h,
 * the protocol).
 *
 * Every probe stays inside what the RTC chip documents as side-effect
 * free. The index port only selects a register: writing it changes
 * nothing but which register the data port names, and every index
 * written here is below 0x80, so the NMI-enable bit is left as it is.
 * The data port is only ever read, and only with status register D
 * (0x0D) selected - a read-only register whose read has no side effect
 * (register C, whose read clears the RTC's interrupt flags, is never
 * selected); the index is selected again before each data read, so the
 * read names register D whatever else ran in between. A dword read at
 * 0x70 also reads 0x72/0x73: on the PIIX-style southbridge the extended
 * pair names plain CMOS RAM (no RTC function), where the pair is
 * unassigned a read answers 0xFF, and where it aliases 0x70/0x71 the
 * main index stands at register D - a read has no side effect in any
 * case. No data port is ever written, so the clock and the CMOS RAM
 * cannot change.
 *
 * What prints are relations between reads, never a port's value: the
 * same value on two reads, a buffer read against the single read of the
 * same width, status register D read the same after a write. No
 * read-back claim ("the index port returns the index written") and no
 * byte-composition claim ("a word's high byte is the data port read
 * alone") prints: those are the port model's behavior, not the HAL
 * contract's, and a probe boot on F2K/QEMU showed the capture machine's
 * and QEMU's models disagree on them.
 *
 * Build: tests\build.bat halport (its :kernelmode label: cl /Gz ...
 * halportsys.c, link /DRIVER ... hal.lib ntoskrnl.lib /OUT:halport.sys)
 */

#define F2KD_NAME "halport"
#include "../common/f2kd.h"

#define CMOS_INDEX 0x70
#define CMOS_DATA 0x71
#define RTC_STATUS_D 0x0D
#define ARMED 0xA5

/* Status register D through the data port: the index selected first, so
 * the read names a read-only register whatever else ran since. */
static UCHAR read_status_d(void)
{
    WRITE_PORT_UCHAR((PUCHAR)CMOS_INDEX, RTC_STATUS_D);
    return READ_PORT_UCHAR((PUCHAR)CMOS_DATA);
}

static void sec_read(void)
{
    UCHAR first, second;
    USHORT word_first, word_second;
    ULONG dword_first, dword_second;

    /* The index port, read on its own, twice. */
    WRITE_PORT_UCHAR((PUCHAR)CMOS_INDEX, RTC_STATUS_D);
    first = READ_PORT_UCHAR((PUCHAR)CMOS_INDEX);
    second = READ_PORT_UCHAR((PUCHAR)CMOS_INDEX);
    line("READ_PORT_UCHAR(the index port): the same on two reads: %s",
         yesno(first == second));

    /* The data port, register D selected, twice. */
    first = read_status_d();
    second = read_status_d();
    line("READ_PORT_UCHAR(the data port, register D selected): the same on two reads: %s",
         yesno(first == second));

    /* A word at the index port, twice. */
    WRITE_PORT_UCHAR((PUCHAR)CMOS_INDEX, RTC_STATUS_D);
    word_first = READ_PORT_USHORT((PUSHORT)CMOS_INDEX);
    word_second = READ_PORT_USHORT((PUSHORT)CMOS_INDEX);
    line("READ_PORT_USHORT(the index port): the same on two reads: %s",
         yesno(word_first == word_second));

    /* A dword at the index port, twice (the read spans 0x70-0x73). */
    WRITE_PORT_UCHAR((PUCHAR)CMOS_INDEX, RTC_STATUS_D);
    dword_first = READ_PORT_ULONG((PULONG)CMOS_INDEX);
    dword_second = READ_PORT_ULONG((PULONG)CMOS_INDEX);
    line("READ_PORT_ULONG(the index port): the same on two reads: %s",
         yesno(dword_first == dword_second));
}

static void sec_readbuf(void)
{
    UCHAR bytes[8];
    USHORT words[4];
    ULONG dwords[2];
    UCHAR index, data;
    USHORT word;
    ULONG dword;
    ULONG i;
    int all;

    WRITE_PORT_UCHAR((PUCHAR)CMOS_INDEX, RTC_STATUS_D);
    index = READ_PORT_UCHAR((PUCHAR)CMOS_INDEX);
    data = READ_PORT_UCHAR((PUCHAR)CMOS_DATA);

    /* A byte buffer from the data port: the port does not advance, so
     * every byte is the same register, the single read's. */
    RtlFillMemory(bytes, sizeof bytes, ARMED);
    READ_PORT_BUFFER_UCHAR((PUCHAR)CMOS_DATA, bytes, 4);
    all = 1;
    for (i = 0; i < 4; i++) {
        all = all && bytes[i] == data;
    }
    line("READ_PORT_BUFFER_UCHAR(the data port, 4): every byte the single read's: %s, past the count untouched: %s",
         yesno(all), yesno(bytes[4] == ARMED && bytes[7] == ARMED));

    /* The same from the index port. */
    RtlFillMemory(bytes, sizeof bytes, ARMED);
    READ_PORT_BUFFER_UCHAR((PUCHAR)CMOS_INDEX, bytes, 4);
    all = 1;
    for (i = 0; i < 4; i++) {
        all = all && bytes[i] == index;
    }
    line("READ_PORT_BUFFER_UCHAR(the index port, 4): every byte the single read's: %s",
         yesno(all));

    /* A word buffer at the index port: every word the single word read's. */
    WRITE_PORT_UCHAR((PUCHAR)CMOS_INDEX, RTC_STATUS_D);
    word = READ_PORT_USHORT((PUSHORT)CMOS_INDEX);
    READ_PORT_BUFFER_USHORT((PUSHORT)CMOS_INDEX, words, 3);
    all = 1;
    for (i = 0; i < 3; i++) {
        all = all && words[i] == word;
    }
    line("READ_PORT_BUFFER_USHORT(the index port, 3): every word the single read's: %s",
         yesno(all));

    /* A dword buffer at the index port. */
    WRITE_PORT_UCHAR((PUCHAR)CMOS_INDEX, RTC_STATUS_D);
    dword = READ_PORT_ULONG((PULONG)CMOS_INDEX);
    READ_PORT_BUFFER_ULONG((PULONG)CMOS_INDEX, dwords, 2);
    line("READ_PORT_BUFFER_ULONG(the index port, 2): every dword the single read's: %s",
         yesno(dwords[0] == dword && dwords[1] == dword));

    /* A count of 0: nothing read, the buffer untouched. */
    RtlFillMemory(bytes, sizeof bytes, ARMED);
    READ_PORT_BUFFER_UCHAR((PUCHAR)CMOS_DATA, bytes, 0);
    line("READ_PORT_BUFFER_UCHAR(the data port, 0): the buffer untouched: %s",
         yesno(bytes[0] == ARMED && bytes[1] == ARMED));
}

static void sec_write(void)
{
    UCHAR before, after;
    UCHAR selects[4];

    /* Status register D read: the reference for "undisturbed". */
    before = read_status_d();

    /* Index selects only - seconds (0x00), the year (0x09), back to
     * status D. No data port write follows any of them, so nothing but
     * the selected register changes. */
    WRITE_PORT_UCHAR((PUCHAR)CMOS_INDEX, 0x00);
    WRITE_PORT_UCHAR((PUCHAR)CMOS_INDEX, 0x09);
    WRITE_PORT_UCHAR((PUCHAR)CMOS_INDEX, RTC_STATUS_D);
    after = read_status_d();
    line("WRITE_PORT_UCHAR (index selects 0x00, 0x09, 0x0D): register D read the same after: %s",
         yesno(after == before));

    /* The buffer form: a run of selects, ending at status D. */
    selects[0] = 0x00;
    selects[1] = 0x09;
    selects[2] = RTC_STATUS_D;
    selects[3] = RTC_STATUS_D;
    WRITE_PORT_BUFFER_UCHAR((PUCHAR)CMOS_INDEX, selects, 4);
    after = read_status_d();
    line("WRITE_PORT_BUFFER_UCHAR (4 index selects): register D read the same after: %s",
         yesno(after == before));

    /* A count of 0: nothing written, register D undisturbed. */
    WRITE_PORT_BUFFER_UCHAR((PUCHAR)CMOS_INDEX, selects, 0);
    after = read_status_d();
    line("WRITE_PORT_BUFFER_UCHAR (0): register D read the same after: %s",
         yesno(after == before));
}

static const f2kd_section_t sections[] = {
    { "read", sec_read },
    { "readbuf", sec_readbuf },
    { "write", sec_write },
    { NULL, NULL }
};

F2KD_FIXTURE(sections, NULL, NULL, NULL, NULL)
