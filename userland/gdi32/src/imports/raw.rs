//! The imports as the DLL links them: kernel32's, ntdll's and user32's by name, win32k's services
//! through gdi32's own stubs.

use rtl::dib::BitmapDesc;
use rtl::gdi::{Abc, FontEnumRecord, FontSignature, LogFontW, Point, Rect, Size, TextMetricW};

#[link(
    name = "kernel32",
    kind = "raw-dylib",
    import_name_type = "undecorated"
)]
unsafe extern "system" {
    /// SetLastError: the calling thread's last error.
    pub fn SetLastError(code: u32);
    /// SearchPathW: a file's full path, looked for in a directory or along the search path.
    pub fn SearchPathW(
        path: *const u16,
        file: *const u16,
        extension: *const u16,
        length: u32,
        buffer: *mut u16,
        file_part: *mut *mut u16,
    ) -> u32;
    /// GetSystemWindowsDirectoryW: the system root, where the Fonts directory is.
    pub fn GetSystemWindowsDirectoryW(buffer: *mut u16, size: u32) -> u32;
}

#[link(name = "ntdll", kind = "raw-dylib", import_name_type = "undecorated")]
unsafe extern "system" {
    /// RtlDosPathNameToNtPathName_U: a DOS path's NT form, its buffer from the process heap.
    pub fn RtlDosPathNameToNtPathName_U(
        dos: *const u16,
        nt: *mut super::UnicodeString,
        file_part: *mut *mut u16,
        relative: *mut u8,
    ) -> u8;
    /// NtOpenFile and NtClose: a font file opened for reading, and its handle closed.
    pub fn NtOpenFile(
        handle: *mut u32,
        access: u32,
        attributes: *const super::ObjectAttributes,
        io_status: *mut rtl::nt::IoStatusBlock<u32>,
        share: u32,
        options: u32,
    ) -> u32;
    pub fn NtClose(handle: u32) -> u32;
}

#[link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated")]
unsafe extern "system" {
    /// GetSystemMetrics: a system metric (the screen's size among them).
    pub fn GetSystemMetrics(index: i32) -> i32;
}

#[link(name = "ntdll", kind = "raw-dylib", import_name_type = "undecorated")]
unsafe extern "C" {
    /// DbgPrint: the text the format makes, to the debugger (F2K: COM1, `F2K: debug:` lines).
    pub fn DbgPrint(format: *const u8, ...) -> u32;
}

#[link(name = "ntdll", kind = "raw-dylib", import_name_type = "undecorated")]
unsafe extern "system" {
    /// RtlAllocateHeap and RtlFreeHeap: a block of the heap, and its release.
    pub fn RtlAllocateHeap(heap: usize, flags: u32, size: usize) -> *mut u8;
    pub fn RtlFreeHeap(heap: usize, flags: u32, block: *mut u8) -> u32;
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
}

// win32k's services: gdi32's own stubs (generated from its spec's internal syscall records),
// each raising the gate on its Windows 2000 number. Their symbols are the stubs' labels,
// undecorated: the leading \u{1} keeps the compiler from adding stdcall's `@<bytes>`.
core::arch::global_asm!(
    include_str!(concat!(env!("OUT_DIR"), "/consts.s")),
    include_str!(concat!(env!("OUT_DIR"), "/stubs.s")),
);

unsafe extern "system" {
    #[link_name = "\u{1}_f2k_nt_NtGdiOpenDCW"]
    pub fn NtGdiOpenDCW(device: *const u16, dc: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiDeleteObjectApp"]
    pub fn NtGdiDeleteObjectApp(object: usize) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiGetStockObject"]
    pub fn NtGdiGetStockObject(index: u32, object: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiSelectBrush"]
    pub fn NtGdiSelectBrush(dc: usize, object: usize, previous: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiSelectPen"]
    pub fn NtGdiSelectPen(dc: usize, object: usize, previous: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiSelectFont"]
    pub fn NtGdiSelectFont(dc: usize, object: usize, previous: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiGetDCObject"]
    pub fn NtGdiGetDCObject(dc: usize, kind: u32, object: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiGetDCDword"]
    pub fn NtGdiGetDCDword(dc: usize, index: u32, value: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiGetAndSetDCDword"]
    pub fn NtGdiGetAndSetDCDword(dc: usize, index: u32, value: u32, previous: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiExtTextOutW"]
    pub fn NtGdiExtTextOutW(
        dc: usize,
        x: i32,
        y: i32,
        options: u32,
        rect: *const Rect,
        string: *const u16,
        count: u32,
        dx: *const i32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiGetTextMetricsW"]
    pub fn NtGdiGetTextMetricsW(dc: usize, metric: *mut TextMetricW) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiGetTextExtent"]
    pub fn NtGdiGetTextExtent(
        dc: usize,
        string: *const u16,
        count: u32,
        size: *mut Size,
        flags: u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiGetTextExtentExW"]
    pub fn NtGdiGetTextExtentExW(
        dc: usize,
        string: *const u16,
        count: u32,
        max: u32,
        fit: *mut u32,
        dx: *mut i32,
        size: *mut Size,
        flags: u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiGetGlyphIndicesW"]
    pub fn NtGdiGetGlyphIndicesW(
        dc: usize,
        string: *const u16,
        count: u32,
        glyphs: *mut u16,
        flags: u32,
        converted: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiGetTextCharsetInfo"]
    pub fn NtGdiGetTextCharsetInfo(
        dc: usize,
        signature: *mut FontSignature,
        flags: u32,
        char_set: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiSetPixel"]
    pub fn NtGdiSetPixel(dc: usize, x: i32, y: i32, color: u32, set: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiGetPixel"]
    pub fn NtGdiGetPixel(dc: usize, x: i32, y: i32, color: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiCreateSolidBrush"]
    pub fn NtGdiCreateSolidBrush(color: u32, brush: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiCreateRectRgn"]
    pub fn NtGdiCreateRectRgn(
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        region: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiPolyPolyDraw"]
    pub fn NtGdiPolyPolyDraw(
        dc: u32,
        points: *const u8,
        counts: *const u32,
        count: u32,
        function: u32,
        result: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiSetRectRgn"]
    pub fn NtGdiSetRectRgn(region: usize, left: i32, top: i32, right: i32, bottom: i32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiCombineRgn"]
    pub fn NtGdiCombineRgn(
        dest: usize,
        first: usize,
        second: usize,
        mode: u32,
        complexity: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiOffsetRgn"]
    pub fn NtGdiOffsetRgn(region: usize, x: i32, y: i32, complexity: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiGetRgnBox"]
    pub fn NtGdiGetRgnBox(region: usize, rect: *mut Rect, complexity: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiEqualRgn"]
    pub fn NtGdiEqualRgn(first: usize, second: usize, equal: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiPtInRegion"]
    pub fn NtGdiPtInRegion(region: usize, x: i32, y: i32, inside: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiGetRegionData"]
    pub fn NtGdiGetRegionData(region: usize, count: u32, buffer: *mut u8, size: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiFillRgn"]
    pub fn NtGdiFillRgn(dc: usize, region: usize, brush: usize, result: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiFlush"]
    pub fn NtGdiFlush() -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiExtSelectClipRgn"]
    pub fn NtGdiExtSelectClipRgn(dc: usize, region: usize, mode: u32, complexity: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiIntersectClipRect"]
    pub fn NtGdiIntersectClipRect(
        dc: usize,
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        complexity: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiExcludeClipRect"]
    pub fn NtGdiExcludeClipRect(
        dc: usize,
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        complexity: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiOffsetClipRgn"]
    pub fn NtGdiOffsetClipRgn(dc: usize, x: i32, y: i32, complexity: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiGetAppClipBox"]
    pub fn NtGdiGetAppClipBox(dc: usize, rect: *mut Rect, complexity: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiGetRandomRgn"]
    pub fn NtGdiGetRandomRgn(dc: usize, region: usize, which: u32, result: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiPtVisible"]
    pub fn NtGdiPtVisible(dc: usize, x: i32, y: i32, visible: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiRectVisible"]
    pub fn NtGdiRectVisible(dc: usize, rect: *const Rect, visible: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiPatBlt"]
    pub fn NtGdiPatBlt(dc: usize, x: i32, y: i32, width: i32, height: i32, rop: u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiCreatePen"]
    pub fn NtGdiCreatePen(style: i32, width: i32, color: u32, pen: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiExtCreatePen"]
    pub fn NtGdiExtCreatePen(
        style: u32,
        width: u32,
        brush_style: u32,
        color: u32,
        hatch: u32,
        count: u32,
        entries: *const u32,
        pen: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiMoveTo"]
    pub fn NtGdiMoveTo(dc: usize, x: i32, y: i32, previous: *mut Point) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiGetDCPoint"]
    pub fn NtGdiGetDCPoint(dc: usize, which: u32, point: *mut Point) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiLineTo"]
    pub fn NtGdiLineTo(dc: usize, x: i32, y: i32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiSaveDC"]
    pub fn NtGdiSaveDC(dc: usize, level: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiRestoreDC"]
    pub fn NtGdiRestoreDC(dc: usize, level: i32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiComputeXformCoefficients"]
    pub fn NtGdiComputeXformCoefficients(dc: usize) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiScaleViewportExtEx"]
    pub fn NtGdiScaleViewportExtEx(
        dc: usize,
        x_num: i32,
        x_den: i32,
        y_num: i32,
        y_den: i32,
        previous: *mut Size,
        result: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiScaleWindowExtEx"]
    pub fn NtGdiScaleWindowExtEx(
        dc: usize,
        x_num: i32,
        x_den: i32,
        y_num: i32,
        y_den: i32,
        previous: *mut Size,
        result: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiTransformPoints"]
    pub fn NtGdiTransformPoints(
        dc: usize,
        points_in: *const Point,
        points_out: *mut Point,
        count: u32,
        mode: u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiRectangle"]
    pub fn NtGdiRectangle(dc: usize, left: i32, top: i32, right: i32, bottom: i32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiEllipse"]
    pub fn NtGdiEllipse(dc: usize, left: i32, top: i32, right: i32, bottom: i32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiRoundRect"]
    pub fn NtGdiRoundRect(
        dc: usize,
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        width: i32,
        height: i32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiCreateCompatibleDC"]
    pub fn NtGdiCreateCompatibleDC(dc: usize, memory_dc: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiCreateBitmap"]
    pub fn NtGdiCreateBitmap(desc: *const BitmapDesc, bitmap: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiSelectBitmap"]
    pub fn NtGdiSelectBitmap(dc: usize, bitmap: usize, previous: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiBitBlt"]
    pub fn NtGdiBitBlt(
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
    #[link_name = "\u{1}_f2k_nt_NtGdiStretchBlt"]
    pub fn NtGdiStretchBlt(
        dc: usize,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        source: usize,
        source_x: i32,
        source_y: i32,
        source_width: i32,
        source_height: i32,
        rop: u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiCreatePatternBrushInternal"]
    pub fn NtGdiCreatePatternBrushInternal(bitmap: usize, brush: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiAddFontResourceW"]
    pub fn NtGdiAddFontResourceW(file: usize, flags: u32, faces: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiRemoveFontResourceW"]
    pub fn NtGdiRemoveFontResourceW(file: usize, flags: u32, removed: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiHfontCreate"]
    pub fn NtGdiHfontCreate(log_font: *const LogFontW, font: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiExtGetObjectW"]
    pub fn NtGdiExtGetObjectW(object: usize, count: u32, buffer: *mut u8, size: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiGetTextFaceW"]
    pub fn NtGdiGetTextFaceW(dc: usize, count: u32, buffer: *mut u16, length: *mut u32) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiGetOutlineTextMetricsInternalW"]
    pub fn NtGdiGetOutlineTextMetricsInternalW(
        dc: usize,
        size: u32,
        buffer: *mut u8,
        needed: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiGetCharWidthW"]
    pub fn NtGdiGetCharWidthW(
        dc: usize,
        first: u32,
        count: u32,
        characters: *const u16,
        widths: *mut i32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiGetCharABCWidthsW"]
    pub fn NtGdiGetCharABCWidthsW(
        dc: usize,
        first: u32,
        count: u32,
        characters: *const u16,
        abc: *mut Abc,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiGetFontData"]
    pub fn NtGdiGetFontData(
        dc: usize,
        table: u32,
        offset: u32,
        buffer: *mut u8,
        count: u32,
        answer: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiGetGlyphOutline"]
    pub fn NtGdiGetGlyphOutline(
        dc: usize,
        character: u32,
        format: u32,
        metrics: *mut u8,
        size: u32,
        buffer: *mut u8,
        answer: *mut u32,
    ) -> u32;
    #[link_name = "\u{1}_f2k_nt_NtGdiEnumFontChunk"]
    pub fn NtGdiEnumFontChunk(
        dc: usize,
        face: *const u16,
        char_set: u32,
        flags: u32,
        index: u32,
        record: *mut FontEnumRecord,
    ) -> u32;
}

/// The process heap (the PEB's ProcessHeap).
pub fn process_heap() -> usize {
    rtl::sys::process_heap_handle()
}
