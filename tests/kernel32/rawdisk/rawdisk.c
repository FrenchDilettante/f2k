/*
 * rawdisk - the raw-disk surface on the real machine: opening \\.\PhysicalDrive0/1, the disk and partition
 * IOCTLs' shapes, the MBR first-sector read's shape, the storage
 * property query (a USB-attached LUN would report BusType USB -
 * pinned QEMU-side, see below), and a SCSI INQUIRY through
 * IOCTL_SCSI_PASS_THROUGH. This is the real machine's half of the
 * hardware layer's storage contracts; the shapes only -
 * no geometry numbers, no LBA values, no vendor strings (masked in the
 * declaration).
 *
 * Captured on the IDE drives only: the capture VM's VirtualBox exposes
 * an xHCI controller alone (VERR_PDM_NO_USB_PORTS on OHCI/EHCI), which
 * Windows 2000 cannot drive, so no USB key can be attached to it. The
 * USB LUN's BusType=Usb and INQUIRY answers are public-spec facts and
 * are pinned on the QEMU usb-storage boot variant instead.
 *
 * The kernel32 exports under observation are resolved through
 * GetProcAddress, so the program loads where kernel32 lacks them.
 * The storage/SCSI structures and IOCTL codes are the public DDK ones,
 * declared here because the MSVC 6 SDK headers predate most of them;
 * the struct names are the fixture's own so no header clash is possible.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   open      GetProcAddress of the five kernel32 exports used; then
 *             CreateFileA/W of \\.\PhysicalDrive0, 1 and 9 (the last no
 *             machine has): whether a handle came back, ret's err
 *   geometry  on each drive that opened: IOCTL_DISK_GET_DRIVE_GEOMETRY
 *             (ret, err, media type, bytes-per-sector a power of two,
 *             geometry nonzero) and IOCTL_DISK_GET_DRIVE_GEOMETRY_EX
 *             (ret, err, disk size nonzero)
 *   partition IOCTL_DISK_GET_PARTITION_INFO (ret, err, boot flag, the
 *             partition type byte, number, extents nonzero) and
 *             IOCTL_DISK_GET_PARTITION_INFO_EX (partition style, same
 *             fields)
 *   mbr       ReadFile of the first 512 bytes: ret, the byte count, the
 *             0x55AA signature's presence, and each of the four table
 *             entries' boot flag, type byte and nonzero extents
 *   storage   IOCTL_STORAGE_QUERY_PROPERTY with StorageDeviceProperty:
 *             ret, err, the device descriptor's device type, removable
 *             flag and bus type, and a bogus property id's red path
 *   scsi      IOCTL_SCSI_PASS_THROUGH with an INQUIRY command on each
 *             drive: ret, err, the SCSI status, the peripheral device
 *             type byte (0x00 a direct-access disk) and the vendor and
 *             product strings
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat rawdisk):
 *   cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% rawdisk.c kernel32.lib
 */

#include "../common/f2kt.h"

/* --- the public DDK shapes, declared here --------------------------- */

#ifndef IOCTL_DISK_GET_DRIVE_GEOMETRY
#define CTL_CODE_(t, f, m, a) (((DWORD)(t) << 16) | ((DWORD)(a) << 14) | ((DWORD)(f) << 2) | (DWORD)(m))
#define IOCTL_DISK_GET_DRIVE_GEOMETRY       CTL_CODE_(0x07, 0x000, 0, 0)
#define IOCTL_DISK_GET_PARTITION_INFO       CTL_CODE_(0x07, 0x001, 0, 0)
#define IOCTL_DISK_GET_DRIVE_GEOMETRY_EX    CTL_CODE_(0x07, 0x01C, 0, 0)
#define IOCTL_DISK_GET_PARTITION_INFO_EX    CTL_CODE_(0x07, 0x012, 0, 0)
#define IOCTL_STORAGE_QUERY_PROPERTY        CTL_CODE_(0x2D, 0x500, 0, 0)
#define IOCTL_SCSI_PASS_THROUGH             CTL_CODE_(0x04, 0x401, 0, 0)
#endif

typedef struct {
    LARGE_INTEGER Cylinders;
    DWORD MediaType;
    DWORD TracksPerCylinder;
    DWORD SectorsPerTrack;
    DWORD BytesPerSector;
} f2kt_geometry;

typedef struct {
    LARGE_INTEGER StartingOffset;
    LARGE_INTEGER PartitionLength;
    DWORD HiddenSectors;
    DWORD PartitionNumber;
    BYTE PartitionType;
    BYTE BootIndicator;
    BYTE RecognizedPartition;
    BYTE RewritePartition;
} f2kt_partition;

typedef struct {
    f2kt_geometry Geometry;
    LARGE_INTEGER DiskSize;
    BYTE Data[1];
} f2kt_geometry_ex;

typedef struct {
    DWORD PartitionStyle;
    LARGE_INTEGER StartingOffset;
    LARGE_INTEGER PartitionLength;
    DWORD PartitionNumber;
    BYTE RewritePartition;
    BYTE MbrBootIndicator;
    BYTE MbrRecognizedPartition;
    BYTE Reserved[2];
} f2kt_partition_ex;

typedef struct {
    DWORD PropertyId;
    DWORD QueryType;
    BYTE AdditionalParameters[1];
} f2kt_storage_query;

typedef struct {
    DWORD Version;
    DWORD Size;
    BYTE DeviceType;
    BYTE DeviceTypeModifier;
    BYTE RemovableMedia;
    BYTE CommandQueueing;
    DWORD VendorIdOffset;
    DWORD ProductIdOffset;
    DWORD ProductRevisionOffset;
    DWORD SerialNumberOffset;
    DWORD BusType;
    DWORD RawPropertiesLength;
    BYTE RawDeviceProperties[1];
} f2kt_device_descriptor;

typedef struct {
    USHORT Length;
    UCHAR ScsiStatus;
    UCHAR PathId;
    UCHAR TargetId;
    UCHAR Lun;
    UCHAR CdbLength;
    UCHAR SenseInfoLength;
    UCHAR DataIn;
    ULONG DataTransferLength;
    ULONG TimeOutValue;
    PVOID DataBuffer;
    ULONG SenseInfoOffset;
    UCHAR Cdb[16];
} f2kt_scsi_pt;

typedef struct {
    f2kt_scsi_pt spt;
    UCHAR sense[32];
    UCHAR data[64];
} f2kt_scsi_buf;

/* --- the kernel32 exports, through GetProcAddress ------------------- */

typedef HANDLE (WINAPI *cf_a_fn)(LPCSTR, DWORD, DWORD, void *, DWORD, DWORD, HANDLE);
typedef HANDLE (WINAPI *cf_w_fn)(LPCWSTR, DWORD, DWORD, void *, DWORD, DWORD, HANDLE);
typedef BOOL (WINAPI *dioc_fn)(HANDLE, DWORD, LPVOID, DWORD, LPVOID, DWORD, LPDWORD, void *);
typedef BOOL (WINAPI *rf_fn)(HANDLE, LPVOID, DWORD, LPDWORD, void *);
typedef BOOL (WINAPI *ch_fn)(HANDLE);

static cf_a_fn create_file_a;
static cf_w_fn create_file_w;
static dioc_fn device_io_control;
static rf_fn read_file;
static ch_fn close_handle;

static int pow2(DWORD v)
{
    return v != 0 && (v & (v - 1)) == 0;
}

static int nonzero64(LARGE_INTEGER v)
{
    return v.LowPart != 0 || v.HighPart != 0;
}

static const char *bus_name(DWORD b)
{
    switch (b) {
    case 0x01: return "Scsi";
    case 0x02: return "Atapi";
    case 0x03: return "Ata";
    case 0x04: return "1394";
    case 0x06: return "Fibre";
    case 0x07: return "Usb";
    case 0x08: return "Raid";
    case 0x0B: return "Sata";
    default: return "other";
    }
}

/* Resolve the kernel32 exports. Every section runs as its own
 * process, so each section calls this first. */
static void resolve(void)
{
    HMODULE k32;

    k32 = GetModuleHandleA("kernel32.dll");
    create_file_a = (cf_a_fn)GetProcAddress(k32, "CreateFileA");
    create_file_w = (cf_w_fn)GetProcAddress(k32, "CreateFileW");
    device_io_control = (dioc_fn)GetProcAddress(k32, "DeviceIoControl");
    read_file = (rf_fn)GetProcAddress(k32, "ReadFile");
    close_handle = (ch_fn)GetProcAddress(k32, "CloseHandle");
}

/* Open one physical drive by number, A form; returns the handle or
 * NULL, and prints one line. */
static HANDLE open_drive(int n, int *ok)
{
    char name[64];
    HANDLE h;

    sprintf(name, "\\\\.\\PhysicalDrive%d", n);
    arm();
    h = create_file_a(name, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE,
                      NULL, OPEN_EXISTING, 0, NULL);
    *ok = h != NULL && h != INVALID_HANDLE_VALUE;
    line("CreateFileA(\\.\\PhysicalDrive%d): open=%s err=%s", n, yesno(*ok), leif(!*ok));
    return *ok ? h : NULL;
}

static void sec_open(void)
{
    HANDLE h;
    int ok;

    resolve();
    line("GetProcAddress(kernel32, CreateFileA): non-NULL %s", yesno(create_file_a != NULL));
    line("GetProcAddress(kernel32, CreateFileW): non-NULL %s", yesno(create_file_w != NULL));
    line("GetProcAddress(kernel32, DeviceIoControl): non-NULL %s", yesno(device_io_control != NULL));
    line("GetProcAddress(kernel32, ReadFile): non-NULL %s", yesno(read_file != NULL));
    line("GetProcAddress(kernel32, CloseHandle): non-NULL %s", yesno(close_handle != NULL));

    open_drive(0, &ok);
    open_drive(1, &ok);
    open_drive(9, &ok);
    arm();
    h = create_file_w(L"\\\\.\\PhysicalDrive0", GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE,
                      NULL, OPEN_EXISTING, 0, NULL);
    ok = h != NULL && h != INVALID_HANDLE_VALUE;
    line("CreateFileW(\\\\.\\PhysicalDrive0): open=%s err=%s", yesno(ok), leif(!ok));
    if (ok) {
        close_handle(h);
    }
}

static void sec_geometry(void)
{
    int d;
    int ok;
    HANDLE h;
    f2kt_geometry g;
    f2kt_geometry_ex ge;
    DWORD n;
    BOOL r;

    resolve();
    for (d = 0; d < 2; d++) {
        h = open_drive(d, &ok);
        if (!ok) {
            continue;
        }
        arm();
        r = device_io_control(h, IOCTL_DISK_GET_DRIVE_GEOMETRY, NULL, 0,
                              &g, sizeof g, &n, NULL);
        line("drive%d IOCTL_DISK_GET_DRIVE_GEOMETRY: ret=%d err=%s media=%lu bps-pow2=%s geom=%s",
             d, r, leif(!r), r ? (unsigned long)g.MediaType : 0,
             r ? yesno(pow2(g.BytesPerSector)) : "-",
             r ? yesno(g.TracksPerCylinder != 0 && g.Cylinders.LowPart != 0) : "-");
        arm();
        r = device_io_control(h, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, NULL, 0,
                              &ge, sizeof ge, &n, NULL);
        line("drive%d IOCTL_DISK_GET_DRIVE_GEOMETRY_EX: ret=%d err=%s size=%s",
             d, r, leif(!r), r ? yesno(nonzero64(ge.DiskSize)) : "-");
        close_handle(h);
    }
}

static void sec_partition(void)
{
    int d;
    int ok;
    HANDLE h;
    f2kt_partition p;
    f2kt_partition_ex pe;
    DWORD n;
    BOOL r;

    resolve();
    for (d = 0; d < 2; d++) {
        h = open_drive(d, &ok);
        if (!ok) {
            continue;
        }
        arm();
        r = device_io_control(h, IOCTL_DISK_GET_PARTITION_INFO, NULL, 0,
                              &p, sizeof p, &n, NULL);
        line("drive%d IOCTL_DISK_GET_PARTITION_INFO: ret=%d err=%s boot=%s type=0x%02lX num=%lu extents=%s",
             d, r, leif(!r), r ? yesno(p.BootIndicator == 0x80) : "-",
             r ? (unsigned long)p.PartitionType : 0,
             r ? (unsigned long)p.PartitionNumber : 0,
             r ? yesno(nonzero64(p.StartingOffset) && nonzero64(p.PartitionLength)) : "-");
        arm();
        r = device_io_control(h, IOCTL_DISK_GET_PARTITION_INFO_EX, NULL, 0,
                              &pe, sizeof pe, &n, NULL);
        line("drive%d IOCTL_DISK_GET_PARTITION_INFO_EX: ret=%d err=%s style=%lu boot=%s type=0x%02lX",
             d, r, leif(!r), r ? (unsigned long)pe.PartitionStyle : 0,
             r ? yesno(pe.MbrBootIndicator == 0x80) : "-",
             r ? (unsigned long)pe.MbrRecognizedPartition : 0);
        close_handle(h);
    }
}

static void sec_mbr(void)
{
    int d;
    int ok;
    HANDLE h;
    BYTE buf[512];
    DWORD n;
    BOOL r;
    int e;
    int off;

    resolve();
    for (d = 0; d < 2; d++) {
        h = open_drive(d, &ok);
        if (!ok) {
            continue;
        }
        arm();
        r = read_file(h, buf, sizeof buf, &n, NULL);
        line("drive%d MBR read: ret=%d err=%s bytes=%lu sig55AA=%s", d, r, leif(!r),
             r ? (unsigned long)n : 0, yesno(r && n >= 512 && buf[510] == 0x55 && buf[511] == 0xAA));
        for (e = 0; e < 4; e++) {
            off = 0x1BE + 16 * e;
            line("drive%d entry%d: boot=%s type=0x%02lX start=%s size=%s", d, e,
                 yesno(buf[off] == 0x80), (unsigned long)buf[off + 4],
                 yesno(buf[off + 8] != 0 || buf[off + 9] != 0 || buf[off + 10] != 0 || buf[off + 11] != 0),
                 yesno(buf[off + 12] != 0 || buf[off + 13] != 0 || buf[off + 14] != 0 || buf[off + 15] != 0));
        }
        close_handle(h);
    }
}

static void sec_storage(void)
{
    int d;
    int ok;
    HANDLE h;
    f2kt_storage_query q;
    f2kt_device_descriptor desc;
    DWORD n;
    BOOL r;

    resolve();
    for (d = 0; d < 2; d++) {
        h = open_drive(d, &ok);
        if (!ok) {
            continue;
        }
        q.PropertyId = 0;   /* StorageDeviceProperty */
        q.QueryType = 0;    /* PropertyStandardQuery */
        q.AdditionalParameters[0] = 0;
        arm();
        r = device_io_control(h, IOCTL_STORAGE_QUERY_PROPERTY, &q, sizeof q,
                              &desc, sizeof desc, &n, NULL);
        line("drive%d IOCTL_STORAGE_QUERY_PROPERTY: ret=%d err=%s devtype=0x%02lX removable=%s bus=0x%02lX(%s)",
             d, r, leif(!r), r ? (unsigned long)desc.DeviceType : 0,
             r ? yesno(desc.RemovableMedia != 0) : "-",
             r ? (unsigned long)desc.BusType : 0, r ? bus_name(desc.BusType) : "-");
        q.PropertyId = 0x7FFF;  /* no such property */
        arm();
        r = device_io_control(h, IOCTL_STORAGE_QUERY_PROPERTY, &q, sizeof q,
                              &desc, sizeof desc, &n, NULL);
        line("drive%d IOCTL_STORAGE_QUERY_PROPERTY(bogus id): ret=%d err=%s", d, r, leif(!r));
        close_handle(h);
    }
}

static void sec_scsi(void)
{
    int d;
    int ok;
    HANDLE h;
    f2kt_scsi_buf b;
    DWORD n;
    BOOL r;
    int i;
    int printable;

    resolve();
    for (d = 0; d < 2; d++) {
        h = open_drive(d, &ok);
        if (!ok) {
            continue;
        }
        memset(&b, 0, sizeof b);
        b.spt.Length = sizeof(f2kt_scsi_pt);
        b.spt.CdbLength = 6;
        b.spt.SenseInfoLength = sizeof b.sense;
        b.spt.DataIn = 1;   /* SCSI_IOCTL_DATA_IN */
        b.spt.DataTransferLength = 36;
        b.spt.TimeOutValue = 5;
        b.spt.DataBuffer = b.data;
        b.spt.SenseInfoOffset = (ULONG)((const char *)b.sense - (const char *)&b.spt);
        b.spt.Cdb[0] = 0x12;    /* INQUIRY */
        b.spt.Cdb[4] = 36;
        arm();
        r = device_io_control(h, IOCTL_SCSI_PASS_THROUGH, &b.spt, sizeof b,
                              &b.spt, sizeof b, &n, NULL);
        line("drive%d IOCTL_SCSI_PASS_THROUGH INQUIRY: ret=%d err=%s scsistatus=0x%02lX pdt=0x%02lX",
             d, r, leif(!r), r ? (unsigned long)b.spt.ScsiStatus : 0,
             r ? (unsigned long)b.data[0] : 0);
        printable = 1;
        for (i = 8; i < 16; i++) {
            if (b.data[i] < 0x20 || b.data[i] > 0x7E) {
                printable = 0;
            }
        }
        line("drive%d INQUIRY vendor: printable8=%s \"%c%c%c%c%c%c%c%c\"", d, yesno(printable),
             b.data[8], b.data[9], b.data[10], b.data[11],
             b.data[12], b.data[13], b.data[14], b.data[15]);
        printable = 1;
        for (i = 16; i < 32; i++) {
            if (b.data[i] < 0x20 || b.data[i] > 0x7E) {
                printable = 0;
            }
        }
        line("drive%d INQUIRY product: printable16=%s", d, yesno(printable));
        close_handle(h);
    }
}

static const section_t sections[] = {
    { "open", sec_open, F2KT_ALWAYS },
    { "geometry", sec_geometry, F2KT_ALWAYS },
    { "partition", sec_partition, F2KT_ALWAYS },
    { "mbr", sec_mbr, F2KT_ALWAYS },
    { "storage", sec_storage, F2KT_ALWAYS },
    { "scsi", sec_scsi, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("rawdisk", sections, argc, argv);
}
