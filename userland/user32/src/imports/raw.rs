//! The imports themselves: gdi32's, kernel32's and ntdll's by name, win32k's services through
//! user32's own stubs, and the program's window procedures and callbacks called by address.

use rtl::accel::Accel;
use rtl::display::DevModeW;
use rtl::gdi::{LogFontW, Rect, Size, TextMetricW};
use rtl::icon::CursorData;
use rtl::scroll::ScrollInfo;
use rtl::user::{
    CursorInfo,
    GuiThreadInfo,
    MouseMovePoint,
    Msg,
    Point,
    Receipt,
    SendTimeout,
    TrackMouseEvent,
};
use rtl::window::{WindowPlacement, WindowPos};

use crate::class::WndClassExW;

#[link(name = "gdi32", kind = "raw-dylib", import_name_type = "undecorated")]
unsafe extern "system" {
    /// CreateSolidBrush: a brush of a color; NULL when none could be made.
    pub fn CreateSolidBrush(color: u32) -> usize;
    /// DeleteObject: a brush (or a DC) deleted.
    pub fn DeleteObject(object: usize) -> u32;
    /// SelectObject: an object selected into a DC, the one of its kind it replaces answered.
    pub fn SelectObject(dc: usize, object: usize) -> usize;
    /// PatBlt: a rectangle painted with the DC's brush by a raster operation.
    pub fn PatBlt(dc: usize, x: i32, y: i32, width: i32, height: i32, rop: u32) -> u32;
    /// GetTextColor, SetTextColor and SetBkColor: the DC's colors (the previous one answered
    /// by a set).
    pub fn GetTextColor(dc: usize) -> u32;
    pub fn SetTextColor(dc: usize, color: u32) -> u32;
    pub fn SetBkColor(dc: usize, color: u32) -> u32;
    /// ExtTextOutW: text drawn in the DC's font and colors.
    pub fn ExtTextOutW(
        dc: usize,
        x: i32,
        y: i32,
        options: u32,
        rect: *const Rect,
        string: *const u16,
        count: u32,
        dx: *const i32,
    ) -> u32;
    /// GetTextExtentPointW: a string's SIZE in the DC's font.
    pub fn GetTextExtentPointW(dc: usize, string: *const u16, count: i32, size: *mut Size) -> u32;
    /// GetTextMetricsW: the DC's font's metrics.
    pub fn GetTextMetricsW(dc: usize, metric: *mut TextMetricW) -> u32;
    /// CreateFontIndirectW: a font of a LOGFONTW's description; NULL when none could be made.
    pub fn CreateFontIndirectW(font: *const LogFontW) -> usize;
    /// GetStockObject: a stock object's handle; NULL for an index there is none of.
    pub fn GetStockObject(index: i32) -> usize;
    /// SetBkMode: the DC's background mode set, the previous one answered.
    pub fn SetBkMode(dc: usize, mode: i32) -> i32;
    /// GetBkMode: the DC's background mode.
    pub fn GetBkMode(dc: usize) -> i32;
    /// BitBlt: a rectangle of one DC's pixels combined into another's by a raster operation.
    pub fn BitBlt(
        dc: usize,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        source: usize,
        source_x: i32,
        source_y: i32,
        rop: u32,
    ) -> u32;
    /// GetObjectW: an object's description into the caller's buffer, its size answered.
    pub fn GetObjectW(object: usize, size: i32, buffer: *mut u8) -> i32;
    /// GetCurrentObject: the object of a kind selected into a DC.
    pub fn GetCurrentObject(dc: usize, kind: u32) -> usize;
    /// GetViewportOrgEx and SetViewportOrgEx: the DC's viewport origin (the previous one written
    /// by a set, when asked for).
    pub fn GetViewportOrgEx(dc: usize, origin: *mut Point) -> u32;
    pub fn SetViewportOrgEx(dc: usize, x: i32, y: i32, previous: *mut Point) -> u32;
    /// CreateBitmap: a device-dependent bitmap of a size and depth, its rows given or zero.
    pub fn CreateBitmap(
        width: i32,
        height: i32,
        planes: u32,
        bits_per_pixel: u32,
        bits: *const u8,
    ) -> usize;
    /// CreateCompatibleBitmap: a bitmap of the DC's format.
    pub fn CreateCompatibleBitmap(dc: usize, width: i32, height: i32) -> usize;
    /// CreateCompatibleDC: a memory DC.
    pub fn CreateCompatibleDC(dc: usize) -> usize;
    /// DeleteDC: a DC deleted.
    pub fn DeleteDC(dc: usize) -> u32;
    /// CreateDIBitmap: a device-dependent bitmap of the DC's format, from a DIB.
    pub fn CreateDIBitmap(
        dc: usize,
        header: *const u8,
        init: u32,
        bits: *const u8,
        info: *const u8,
        usage: u32,
    ) -> usize;
    /// CreateDIBSection: a DIB section of a BITMAPINFO's description, its bits' address.
    pub fn CreateDIBSection(
        dc: usize,
        info: *const u8,
        usage: u32,
        bits: *mut usize,
        section: usize,
        offset: u32,
    ) -> usize;
    /// SetStretchBltMode: the DC's stretch mode set, the previous one answered.
    pub fn SetStretchBltMode(dc: usize, mode: i32) -> i32;
    /// StretchDIBits: a rectangle of a DIB stretched onto the DC by a raster operation.
    pub fn StretchDIBits(
        dc: usize,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        source_x: i32,
        source_y: i32,
        source_width: i32,
        source_height: i32,
        bits: *const u8,
        info: *const u8,
        usage: u32,
        rop: u32,
    ) -> i32;
    /// GetDIBits: a bitmap's rows as a DIB of the caller's BITMAPINFO.
    pub fn GetDIBits(
        dc: usize,
        bitmap: usize,
        start: u32,
        lines: u32,
        bits: *mut u8,
        info: *mut u8,
        usage: u32,
    ) -> i32;
}

#[link(
    name = "kernel32",
    kind = "raw-dylib",
    import_name_type = "undecorated"
)]
unsafe extern "system" {
    /// SetLastError and GetLastError: the calling thread's last error.
    pub fn SetLastError(code: u32);
    /// CreateFileW, GetFileSize, ReadFile and CloseHandle: a file opened, its size, its bytes read,
    /// its handle closed.
    pub fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        security: usize,
        disposition: u32,
        flags: u32,
        template: usize,
    ) -> usize;
    pub fn GetFileSize(file: usize, high: *mut u32) -> u32;
    pub fn ReadFile(
        file: usize,
        buffer: *mut u8,
        length: u32,
        read: *mut u32,
        overlapped: usize,
    ) -> u32;
    pub fn CloseHandle(handle: usize) -> u32;
    pub fn GetLastError() -> u32;
    /// GlobalAddAtomW and GlobalAddAtomA: the global atom of a name (a string's reference
    /// counted), or of "#<number>" or MAKEINTATOM; 0, the last error set, when it is refused.
    pub fn GlobalAddAtomW(name: usize) -> u16;
    pub fn GlobalAddAtomA(name: usize) -> u16;
    /// GlobalFindAtomW and GlobalFindAtomA: the global atom a name has, its reference count
    /// untouched; 0, the last error set, when there is none.
    pub fn GlobalFindAtomW(name: usize) -> u16;
    pub fn GlobalFindAtomA(name: usize) -> u16;
    /// GlobalDeleteAtom: a reference to a string atom dropped; 0 on success.
    pub fn GlobalDeleteAtom(atom: u16) -> u16;
    /// FindResourceExW: the HRSRC of a module's resource of a type, a name and a language
    /// (NULL: the program's module); NULL, the last error set, when there is none.
    pub fn FindResourceExW(
        module: usize,
        kind: *const u16,
        name: *const u16,
        language: u32,
    ) -> usize;
    /// FindResourceExA: FindResourceExW's, its type and name ANSI strings or numbers.
    pub fn FindResourceExA(module: usize, kind: *const u8, name: *const u8, language: u32)
        -> usize;
    /// LoadResource: the handle of an HRSRC's data; NULL, the last error set, when it fails.
    pub fn LoadResource(module: usize, resource: usize) -> usize;
    /// SizeofResource: an HRSRC's data's size in bytes; 0, the last error set, when it fails.
    pub fn SizeofResource(module: usize, resource: usize) -> u32;
    /// LockResource: the address of the data LoadResource's handle names.
    pub fn LockResource(data: usize) -> usize;
    /// GlobalAlloc, GlobalLock, GlobalUnlock, GlobalSize and GlobalFree: a global memory
    /// block (NULL, the last error set, when there is no room), its data's address while it
    /// is locked (NULL for a handle naming no block), its unlock, its size (0 for no block),
    /// and its release (NULL on success).
    pub fn GlobalAlloc(flags: u32, bytes: usize) -> usize;
    pub fn GlobalLock(memory: usize) -> *mut u8;
    pub fn GlobalUnlock(memory: usize) -> u32;
    pub fn GlobalSize(memory: usize) -> usize;
    pub fn GlobalFree(memory: usize) -> usize;
    /// LocalAlloc, LocalReAlloc, LocalLock, LocalUnlock, LocalSize and LocalFree: a local
    /// memory block (NULL, the last error set, when there is no room), the same grown or cut
    /// (NULL when it cannot be), its data's address while it is locked, its unlock (the last
    /// error NO_ERROR when the last lock goes), its size, and its release (NULL on success).
    pub fn LocalAlloc(flags: u32, bytes: usize) -> usize;
    pub fn LocalReAlloc(memory: usize, bytes: usize, flags: u32) -> usize;
    pub fn LocalLock(memory: usize) -> *mut u8;
    pub fn LocalUnlock(memory: usize) -> u32;
    pub fn LocalSize(memory: usize) -> usize;
    pub fn LocalFree(memory: usize) -> usize;
    /// GetThreadLocale: the calling thread's locale.
    pub fn GetThreadLocale() -> u32;
    /// CompareStringW: two counted strings' order in a locale (1 less, 2 equal, 3 greater;
    /// 0, the last error set, for a refusal).
    pub fn CompareStringW(
        locale: u32,
        flags: u32,
        a: *const u16,
        a_count: i32,
        b: *const u16,
        b_count: i32,
    ) -> i32;
    /// FindFirstFileW, FindNextFileW and FindClose: a directory's entries matching a pattern,
    /// one WIN32_FIND_DATAW at a time (INVALID_HANDLE_VALUE or FALSE, the last error set,
    /// when there is none or no more).
    pub fn FindFirstFileW(pattern: *const u16, data: *mut crate::imports::FindData) -> usize;
    pub fn FindNextFileW(find: usize, data: *mut crate::imports::FindData) -> u32;
    pub fn FindClose(find: usize) -> u32;
    /// GetCurrentDirectoryW and SetCurrentDirectoryW: the process's current directory read
    /// (its length; the size it needs when the buffer is short) and changed (FALSE, the last
    /// error set, when it cannot be).
    pub fn GetCurrentDirectoryW(length: u32, buffer: *mut u16) -> u32;
    pub fn SetCurrentDirectoryW(path: *const u16) -> u32;
    /// GetFileAttributesW: a file's attributes; 0xFFFFFFFF, the last error set, for none.
    pub fn GetFileAttributesW(path: *const u16) -> u32;
    /// GetLogicalDrives: the drives there are, a bit each from A:.
    pub fn GetLogicalDrives() -> u32;
}

#[link(name = "ntdll", kind = "raw-dylib", import_name_type = "undecorated")]
unsafe extern "C" {
    /// DbgPrint: the text the format makes, to the debugger (F2K: COM1, as `F2K: debug:`
    /// lines).
    pub fn DbgPrint(format: *const u8, ...) -> u32;
}

#[link(name = "ntdll", kind = "raw-dylib", import_name_type = "undecorated")]
unsafe extern "system" {
    /// RtlNtStatusToDosError: the Win32 error a failed service's status maps to.
    pub fn RtlNtStatusToDosError(status: u32) -> u32;
    /// NtCallbackReturn: the kernel's user-mode callback answered (its output block and
    /// status); returns only when none is outstanding.
    pub fn NtCallbackReturn(output: *const u8, length: u32, status: u32) -> u32;
    /// RtlUnwind: the SEH chain unwound to `frame`, each handler above it called.
    pub fn RtlUnwind(frame: u32, target_ip: u32, record: u32, value: u32);
    /// NtQuerySystemInformation: a class of the system's information (here only the callback
    /// smoke's own class).
    pub fn NtQuerySystemInformation(
        class: u32,
        buffer: *const u8,
        length: u32,
        return_length: *mut u32,
    ) -> u32;
    /// RtlAllocateHeap and RtlFreeHeap: a block of the heap, and its release.
    pub fn RtlAllocateHeap(heap: usize, flags: u32, size: usize) -> *mut u8;
    pub fn RtlFreeHeap(heap: usize, flags: u32, block: *mut u8) -> u32;
    /// RtlInitializeCriticalSection, RtlEnterCriticalSection and RtlLeaveCriticalSection: a
    /// critical section made free, entered and left.
    pub fn RtlInitializeCriticalSection(section: *mut u8) -> u32;
    pub fn RtlEnterCriticalSection(section: *mut u8) -> u32;
    pub fn RtlLeaveCriticalSection(section: *mut u8) -> u32;
    /// RtlUnicodeToMultiByteN: UTF-16 to the ANSI code page, what fits.
    pub fn RtlUnicodeToMultiByteN(
        multi_byte: *mut u8,
        max_bytes: u32,
        bytes_written: *mut u32,
        unicode: *const u16,
        unicode_bytes: u32,
    ) -> u32;
    /// RtlMultiByteToUnicodeN: the ANSI code page to UTF-16, what fits.
    pub fn RtlMultiByteToUnicodeN(
        unicode: *mut u16,
        max_bytes: u32,
        bytes_written: *mut u32,
        multi_byte: *const u8,
        multi_byte_bytes: u32,
    ) -> u32;
    /// CsrClientCallServer: a message to csrss's servers (F2K: the kernel's stand-in), its
    /// API's data answered in place; the server's status.
    pub fn CsrClientCallServer(
        message: *mut rtl::console::CsrApiMsg,
        capture_buffer: *mut u8,
        api: u32,
        length: u32,
    ) -> u32;
}

// win32k's services: user32's own stubs (generated from its spec's internal syscall records),
// each raising the gate on its Windows 2000 number. Their symbols are the stubs' labels,
// undecorated: the leading \u{1} keeps the compiler from adding stdcall's `@<bytes>`.
core::arch::global_asm!(
    include_str!(concat!(env!("OUT_DIR"), "/consts.s")),
    include_str!(concat!(env!("OUT_DIR"), "/stubs.s")),
);

unsafe extern "system" {
    /// NtUserGetProcessWindowStation: the process's window station handle, into
    /// `window_station`.
    #[link_name = "\u{1}_f2k_nt_NtUserGetProcessWindowStation"]
    pub fn NtUserGetProcessWindowStation(window_station: *mut u32) -> u32;
    /// NtUserGetGuiResources: the count of the objects of `flags`' kind the process
    /// `process` holds, into `count`.
    #[link_name = "\u{1}_f2k_nt_NtUserGetGuiResources"]
    pub fn NtUserGetGuiResources(process: usize, flags: u32, count: *mut u32) -> u32;
    /// NtUserGetThreadDesktop: the desktop handle of thread `thread_id`, into `desktop`.
    #[link_name = "\u{1}_f2k_nt_NtUserGetThreadDesktop"]
    pub fn NtUserGetThreadDesktop(thread_id: u32, desktop: *mut u32) -> u32;
    /// NtUserGetObjectInformation: GetUserObjectInformationW's answer: into `information`
    /// when `length` holds it, its length into `needed` in every case.
    #[link_name = "\u{1}_f2k_nt_NtUserGetObjectInformation"]
    pub fn NtUserGetObjectInformation(
        object: usize,
        index: u32,
        information: *mut u8,
        length: u32,
        needed: *mut u32,
    ) -> u32;
    /// NtUserChangeDisplaySettings: ChangeDisplaySettingsExW's change, answered with its
    /// DISP_CHANGE code.
    #[link_name = "\u{1}_f2k_nt_NtUserChangeDisplaySettings"]
    pub fn NtUserChangeDisplaySettings(
        device: *const u16,
        dev_mode: *const DevModeW,
        window: usize,
        flags: u32,
        param: usize,
    ) -> i32;

    // The window classes (kernel/src/win32k/class.rs).
    #[link_name = "\u{1}_f2k_nt_NtUserRegisterClassExWOW"]
    pub fn NtUserRegisterClassExWOW(
        class: *const WndClassExW,
        name: usize,
        flags: u32,
        narrow: u32,
        atom: *mut u32,
        wow: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserUnregisterClass"]
    pub fn NtUserUnregisterClass(name: usize, instance: usize) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserGetClassInfo"]
    pub fn NtUserGetClassInfo(
        instance: usize,
        name: usize,
        class: *mut WndClassExW,
        answer: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserSetClassLong"]
    pub fn NtUserSetClassLong(window: usize, index: i32, value: u32, previous: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserGetClassName"]
    pub fn NtUserGetClassName(window: usize, name: *mut u8, max: u32, copied: *mut u32) -> u32;

    // The windows (kernel/src/win32k/window/services.rs).
    #[link_name = "\u{1}_f2k_nt_NtUserCreateWindowEx"]
    pub fn NtUserCreateWindowEx(
        ex_style: u32,
        class: usize,
        name: usize,
        style: u32,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        parent: usize,
        menu: usize,
        instance: usize,
        param: usize,
        version: u32,
        window: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserDestroyWindow"]
    pub fn NtUserDestroyWindow(window: usize) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserSetWindowFNID"]
    pub fn NtUserSetWindowFNID(window: usize, fnid: u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserFindWindowEx"]
    pub fn NtUserFindWindowEx(
        parent: usize,
        after: usize,
        class: usize,
        name: usize,
        found: *mut u32,
    ) -> u32;
    /// NtUserSetParent: the window `window` reparented to `new_parent` (0 the desktop,
    /// HWND_MESSAGE the message window), its old parent's handle into `old_parent`.
    #[link_name = "\u{1}_f2k_nt_NtUserSetParent"]
    pub fn NtUserSetParent(window: usize, new_parent: usize, old_parent: *mut u32) -> u32;
    /// NtUserGetAncestor: one of `window`'s ancestors (a GA_* flag) into `ancestor` (0 for none).
    #[link_name = "\u{1}_f2k_nt_NtUserGetAncestor"]
    pub fn NtUserGetAncestor(window: usize, flags: u32, ancestor: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserSetProp"]
    pub fn NtUserSetProp(window: usize, atom: u32, data: u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserRemoveProp"]
    pub fn NtUserRemoveProp(window: usize, atom: u32, data: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserBuildPropList"]
    pub fn NtUserBuildPropList(
        window: usize,
        list: *mut rtl::window::PropSet,
        max: u32,
        count: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserSetTimer"]
    pub fn NtUserSetTimer(window: usize, id: u32, elapse: u32, func: usize, made: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserKillTimer"]
    pub fn NtUserKillTimer(window: usize, id: u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserQueryWindow"]
    pub fn NtUserQueryWindow(window: usize, index: u32, answer: *mut u8, length: u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserSetWindowPos"]
    pub fn NtUserSetWindowPos(
        window: usize,
        insert_after: usize,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        flags: u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserMoveWindow"]
    pub fn NtUserMoveWindow(window: usize, x: i32, y: i32, cx: i32, cy: i32, repaint: u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserShowWindow"]
    pub fn NtUserShowWindow(window: usize, command: i32, previous: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserShowWindowAsync"]
    pub fn NtUserShowWindowAsync(window: usize, command: i32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserGetWindowPlacement"]
    pub fn NtUserGetWindowPlacement(window: usize, placement: *mut WindowPlacement) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserSetWindowPlacement"]
    pub fn NtUserSetWindowPlacement(window: usize, placement: *const WindowPlacement) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserEndDeferWindowPosEx"]
    pub fn NtUserEndDeferWindowPosEx(positions: *const WindowPos, count: u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserSetWindowLong"]
    pub fn NtUserSetWindowLong(
        window: usize,
        index: i32,
        value: u32,
        ansi: u32,
        previous: *mut u32,
        previous_ansi: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserSetWindowWord"]
    pub fn NtUserSetWindowWord(window: usize, index: i32, value: u32, previous: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserDefSetText"]
    pub fn NtUserDefSetText(window: usize, text: usize) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserChildWindowFromPointEx"]
    pub fn NtUserChildWindowFromPointEx(
        parent: usize,
        x: i32,
        y: i32,
        flags: u32,
        child: *mut u32,
    ) -> u32;

    // The clipboard (kernel/src/win32k/clipboard.rs).
    #[link_name = "\u{1}_f2k_nt_NtUserOpenClipboard"]
    pub fn NtUserOpenClipboard(window: usize) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserCloseClipboard"]
    pub fn NtUserCloseClipboard() -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserEmptyClipboard"]
    pub fn NtUserEmptyClipboard() -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserConvertMemHandle"]
    pub fn NtUserConvertMemHandle(data: usize, length: u32, handle: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserSetClipboardData"]
    pub fn NtUserSetClipboardData(format: u32, data: u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserGetClipboardData"]
    pub fn NtUserGetClipboardData(format: u32, data: *mut u32, length: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserCreateLocalMemHandle"]
    pub fn NtUserCreateLocalMemHandle(
        data: u32,
        buffer: *mut u8,
        length: u32,
        needed: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserIsClipboardFormatAvailable"]
    pub fn NtUserIsClipboardFormatAvailable(format: u32, available: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserCountClipboardFormats"]
    pub fn NtUserCountClipboardFormats(count: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserGetClipboardOwner"]
    pub fn NtUserGetClipboardOwner(window: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserGetOpenClipboardWindow"]
    pub fn NtUserGetOpenClipboardWindow(window: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserRegisterWindowMessage"]
    pub fn NtUserRegisterWindowMessage(name: usize, atom: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserGetClipboardFormatName"]
    pub fn NtUserGetClipboardFormatName(
        format: u32,
        name: *mut u8,
        max: u32,
        copied: *mut u32,
    ) -> u32;

    // The menus, the accelerators, the cursors and icons (kernel/src/win32k/menu.rs,
    // accel.rs, icon.rs).
    #[link_name = "\u{1}_f2k_nt_NtUserCallNoParam"]
    pub fn NtUserCallNoParam(routine: u32, result: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserThunkedMenuItemInfo"]
    pub fn NtUserThunkedMenuItemInfo(
        menu: usize,
        item: u32,
        flags: u32,
        operation: u32,
        info: *mut u8,
        text: *const u16,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserDestroyMenu"]
    pub fn NtUserDestroyMenu(menu: usize) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserCheckMenuItem"]
    pub fn NtUserCheckMenuItem(menu: usize, item: u32, check: u32, previous: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserEnableMenuItem"]
    pub fn NtUserEnableMenuItem(menu: usize, item: u32, enable: u32, previous: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserSetMenu"]
    pub fn NtUserSetMenu(window: usize, menu: usize, repaint: u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserRemoveMenu"]
    pub fn NtUserRemoveMenu(menu: usize, position: u32, flags: u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserDeleteMenu"]
    pub fn NtUserDeleteMenu(menu: usize, position: u32, flags: u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserSetMenuDefaultItem"]
    pub fn NtUserSetMenuDefaultItem(menu: usize, item: u32, by_position: u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserGetSystemMenu"]
    pub fn NtUserGetSystemMenu(window: usize, revert: u32, made: usize, menu: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserCreateAcceleratorTable"]
    pub fn NtUserCreateAcceleratorTable(
        entries: *const Accel,
        count: u32,
        module: usize,
        resource: usize,
        table: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserCopyAcceleratorTable"]
    pub fn NtUserCopyAcceleratorTable(
        table: usize,
        entries: *mut Accel,
        count: u32,
        copied: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserDestroyAcceleratorTable"]
    pub fn NtUserDestroyAcceleratorTable(table: usize, destroyed: *mut u32) -> u32;
    // The keyboard input (kernel/src/win32k/input.rs).
    #[link_name = "\u{1}_f2k_nt_NtUserSendInput"]
    pub fn NtUserSendInput(count: u32, inputs: usize, size: i32, sent: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserGetKeyState"]
    pub fn NtUserGetKeyState(vk: i32, state: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserGetAsyncKeyState"]
    pub fn NtUserGetAsyncKeyState(vk: i32, state: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserGetKeyboardState"]
    pub fn NtUserGetKeyboardState(keys: usize) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserSetKeyboardState"]
    pub fn NtUserSetKeyboardState(keys: usize) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserTranslateMessage"]
    pub fn NtUserTranslateMessage(msg: *const Msg, flags: u32, translated: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserTranslateAccelerator"]
    pub fn NtUserTranslateAccelerator(
        window: usize,
        table: usize,
        msg: *const Msg,
        translated: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserFindExistingCursorIcon"]
    pub fn NtUserFindExistingCursorIcon(
        module: usize,
        resource: usize,
        size: u32,
        kind: u32,
        cursor: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserSetCursorIconData"]
    pub fn NtUserSetCursorIconData(
        cursor: usize,
        data: *const CursorData,
        image: *const u8,
        length: u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserGetIconInfo"]
    pub fn NtUserGetIconInfo(
        cursor: usize,
        data: *mut CursorData,
        image: *mut u8,
        length: u32,
        needed: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserSetSystemCursor"]
    pub fn NtUserSetSystemCursor(cursor: usize, id: u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserDestroyCursor"]
    pub fn NtUserDestroyCursor(cursor: usize) -> u32;

    // The queues and the painting (kernel/src/win32k/queue/services.rs, paint/services.rs).
    #[link_name = "\u{1}_f2k_nt_NtUserPostMessage"]
    pub fn NtUserPostMessage(window: usize, message: u32, wparam: u32, lparam: i32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserPostThreadMessage"]
    pub fn NtUserPostThreadMessage(thread: u32, message: u32, wparam: u32, lparam: i32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserGetMessage"]
    pub fn NtUserGetMessage(receipt: *mut Receipt, window: usize, min: u32, max: u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserPeekMessage"]
    pub fn NtUserPeekMessage(
        receipt: *mut Receipt,
        window: usize,
        min: u32,
        max: u32,
        flags: u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserMessageCall"]
    pub fn NtUserMessageCall(
        window: usize,
        message: u32,
        wparam: u32,
        lparam: i32,
        proc: *mut u32,
        result: *mut i32,
        timeout: *const SendTimeout,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserSendNotifyMessage"]
    pub fn NtUserSendNotifyMessage(
        window: usize,
        message: u32,
        wparam: u32,
        lparam: i32,
        proc: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserSendMessageCallback"]
    pub fn NtUserSendMessageCallback(
        window: usize,
        message: u32,
        wparam: u32,
        lparam: i32,
        callback: u32,
        data: u32,
        proc: *mut u32,
        result: *mut i32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserWaitMessage"]
    pub fn NtUserWaitMessage() -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserWaitForInputIdle"]
    pub fn NtUserWaitForInputIdle(process: usize, milliseconds: u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserDispatchMessage"]
    pub fn NtUserDispatchMessage(msg: *const Msg, proc: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserCallOneParam"]
    pub fn NtUserCallOneParam(param: u32, routine: u32, result: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserCallHwndLock"]
    pub fn NtUserCallHwndLock(window: usize, routine: u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserInvalidateRect"]
    pub fn NtUserInvalidateRect(window: usize, rect: usize, erase: u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserValidateRect"]
    pub fn NtUserValidateRect(window: usize, rect: usize) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserInvalidateRgn"]
    pub fn NtUserInvalidateRgn(window: usize, region: usize, erase: u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserRedrawWindow"]
    pub fn NtUserRedrawWindow(window: usize, rect: usize, region: usize, flags: u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserGetUpdateRgn"]
    pub fn NtUserGetUpdateRgn(window: usize, region: usize, erase: u32, result: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserGetUpdateRect"]
    pub fn NtUserGetUpdateRect(window: usize, rect: usize, erase: u32, result: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserBeginPaint"]
    pub fn NtUserBeginPaint(window: usize, paint: usize) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserEndPaint"]
    pub fn NtUserEndPaint(window: usize, paint: usize) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserPaintDesktop"]
    pub fn NtUserPaintDesktop(dc: usize, painted: *mut u32) -> u32;

    // The focus and activation (kernel/src/win32k/focus.rs).
    #[link_name = "\u{1}_f2k_nt_NtUserSetFocus"]
    pub fn NtUserSetFocus(window: usize, previous: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserSetActiveWindow"]
    pub fn NtUserSetActiveWindow(window: usize, previous: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserSetCapture"]
    pub fn NtUserSetCapture(window: usize, previous: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserSetCursor"]
    pub fn NtUserSetCursor(cursor: usize, previous: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserClipCursor"]
    pub fn NtUserClipCursor(rect: *const Rect) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserGetClipCursor"]
    pub fn NtUserGetClipCursor(rect: *mut Rect) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserGetCursorInfo"]
    pub fn NtUserGetCursorInfo(info: *mut CursorInfo) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserTrackMouseEvent"]
    pub fn NtUserTrackMouseEvent(tme: *mut TrackMouseEvent) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserGetMouseMovePointsEx"]
    pub fn NtUserGetMouseMovePointsEx(
        size: u32,
        point: *const MouseMovePoint,
        points: *mut MouseMovePoint,
        count: u32,
        resolution: u32,
        written: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserGetForegroundWindow"]
    pub fn NtUserGetForegroundWindow(window: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserGetThreadState"]
    pub fn NtUserGetThreadState(routine: u32, result: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserCallHwndParamLock"]
    pub fn NtUserCallHwndParamLock(
        window: usize,
        param: u32,
        routine: u32,
        result: *mut u32,
    ) -> u32;

    // The caret (kernel/src/win32k/caret.rs).
    #[link_name = "\u{1}_f2k_nt_NtUserCreateCaret"]
    pub fn NtUserCreateCaret(
        window: usize,
        gray: u32,
        width: i32,
        height: i32,
        made: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserShowCaret"]
    pub fn NtUserShowCaret(window: usize, done: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserHideCaret"]
    pub fn NtUserHideCaret(window: usize, done: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserGetCaretPos"]
    pub fn NtUserGetCaretPos(point: *mut Point) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserGetGUIThreadInfo"]
    pub fn NtUserGetGUIThreadInfo(thread: u32, info: *mut GuiThreadInfo) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserCallTwoParam"]
    pub fn NtUserCallTwoParam(param1: u32, param2: u32, routine: u32, result: *mut u32) -> u32;

    // The scroll bars (kernel/src/win32k/scroll.rs).
    #[link_name = "\u{1}_f2k_nt_NtUserSetScrollInfo"]
    pub fn NtUserSetScrollInfo(
        window: usize,
        bar: i32,
        info: *const ScrollInfo,
        redraw: u32,
        result: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserShowScrollBar"]
    pub fn NtUserShowScrollBar(window: usize, bar: i32, show: u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserEnableScrollBar"]
    pub fn NtUserEnableScrollBar(window: usize, bar: u32, arrows: u32, result: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserScrollWindowEx"]
    pub fn NtUserScrollWindowEx(
        window: usize,
        dx: i32,
        dy: i32,
        scroll: usize,
        clip: usize,
        region: usize,
        flags: u32,
        update: *mut Rect,
        result: *mut u32,
    ) -> u32;

    // The DCs (kernel/src/win32k/dc.rs).
    #[link_name = "\u{1}_f2k_nt_NtUserGetDC"]
    pub fn NtUserGetDC(window: usize, dc: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserGetDCEx"]
    pub fn NtUserGetDCEx(window: usize, region: usize, flags: u32, dc: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserGetWindowDC"]
    pub fn NtUserGetWindowDC(window: usize, dc: *mut u32) -> u32;

    // The display (kernel/src/win32k/display.rs).
    #[link_name = "\u{1}_f2k_nt_NtUserEnumDisplaySettings"]
    pub fn NtUserEnumDisplaySettings(device: usize, mode: u32, dev_mode: usize, flags: u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserEnumDisplayDevices"]
    pub fn NtUserEnumDisplayDevices(device: usize, number: u32, out: usize, flags: u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserEnumDisplayMonitors"]
    pub fn NtUserEnumDisplayMonitors(
        dc: usize,
        clip: usize,
        monitors: *mut u32,
        rects: *mut Rect,
        count: u32,
        found: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserSetSysColors"]
    pub fn NtUserSetSysColors(count: u32, indexes: usize, colors: usize, flags: u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtUserSystemParametersInfo"]
    pub fn NtUserSystemParametersInfo(
        action: u32,
        ui_param: u32,
        param: usize,
        win_ini: u32,
    ) -> u32;
}

/// The process heap (the PEB's ProcessHeap).
pub fn process_heap() -> usize {
    rtl::sys::process_heap_handle()
}

/// Call the window procedure (or a TimerProc: the same shape) at `proc` with a message.
///
/// # Safety
///
/// `proc` is the address of a function of the WNDPROC shape: one the program registered or
/// handed over (a class's lpfnWndProc, a timer's TimerProc), as the kernel answers it.
pub unsafe fn call_procedure(
    proc: u32,
    window: u32,
    message: u32,
    wparam: u32,
    lparam: i32,
) -> i32 {
    type WndProc = unsafe extern "system" fn(u32, u32, u32, i32) -> i32;
    // SAFETY: the caller's contract: a nonzero address of a WNDPROC-shaped function.
    let proc = unsafe { core::mem::transmute::<usize, WndProc>(proc as usize) };
    // SAFETY: as above; the program's own code, called as Windows calls it.
    unsafe { proc(window, message, wparam, lparam) }
}

/// Call EnumWindows' or EnumChildWindows' callback at `proc` with a window.
///
/// # Safety
///
/// `proc` is the address of a WNDENUMPROC the program handed over.
pub unsafe fn call_window_enum_procedure(proc: u32, window: u32, lparam: u32) -> u32 {
    type WndEnumProc = unsafe extern "system" fn(u32, u32) -> u32;
    // SAFETY: the caller's contract: a nonzero address of a WNDENUMPROC.
    let proc = unsafe { core::mem::transmute::<usize, WndEnumProc>(proc as usize) };
    // SAFETY: as above; the program's own code, called as Windows calls it.
    unsafe { proc(window, lparam) }
}

/// Call EnumDisplayMonitors' callback at `proc` with a monitor.
///
/// # Safety
///
/// `proc` is the address of a MonitorEnumProc the program handed over; `rect` lives for the
/// call.
pub unsafe fn call_monitor_procedure(
    proc: u32,
    monitor: u32,
    dc: usize,
    rect: *const Rect,
    data: usize,
) -> u32 {
    type MonitorEnumProc = unsafe extern "system" fn(u32, usize, *const Rect, usize) -> u32;
    // SAFETY: the caller's contract: a nonzero address of a MonitorEnumProc.
    let proc = unsafe { core::mem::transmute::<usize, MonitorEnumProc>(proc as usize) };
    // SAFETY: as above; the program's own code, called as Windows calls it.
    unsafe { proc(monitor, dc, rect, data) }
}

/// Call DrawState's DrawStateProc at `proc` with its DC, data and size.
///
/// # Safety
///
/// `proc` is the address of a DrawStateProc the program handed over.
pub unsafe fn call_draw_state_procedure(
    proc: u32,
    dc: usize,
    l_data: usize,
    w_data: usize,
    cx: i32,
    cy: i32,
) -> u32 {
    type DrawStateProc = unsafe extern "system" fn(usize, usize, usize, i32, i32) -> u32;
    // SAFETY: the caller's contract: a nonzero address of a DrawStateProc.
    let proc = unsafe { core::mem::transmute::<usize, DrawStateProc>(proc as usize) };
    // SAFETY: as above; the program's own code, called as Windows calls it.
    unsafe { proc(dc, l_data, w_data, cx, cy) }
}

/// Call GrayString's OutputProc at `proc` with its DC, data and count.
///
/// # Safety
///
/// `proc` is the address of an OutputProc (GRAYSTRINGPROC) the program handed over.
pub unsafe fn call_gray_string_procedure(proc: u32, dc: usize, data: usize, count: i32) -> u32 {
    type OutputProc = unsafe extern "system" fn(usize, usize, i32) -> u32;
    // SAFETY: the caller's contract: a nonzero address of an OutputProc.
    let proc = unsafe { core::mem::transmute::<usize, OutputProc>(proc as usize) };
    // SAFETY: as above; the program's own code, called as Windows calls it.
    unsafe { proc(dc, data, count) }
}
