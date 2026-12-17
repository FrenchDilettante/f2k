//! The shipped DLLs a Win32 image is mapped with at its start, beside ntdll (which the kernel maps
//! into every process) and kernel32 (whose GetCommandLineW the program calls, src/main.rs): user32,
//! gdi32 and advapi32. One entry point of each is named here — none of them is called yet — so the
//! image's import table carries the DLLs and ntdll's loader maps them with the rest, as Windows
//! 2000's winlogon.exe's import table does.

#[link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated")]
unsafe extern "system" {
    fn GetDesktopWindow() -> u32;
}

#[link(name = "gdi32", kind = "raw-dylib", import_name_type = "undecorated")]
unsafe extern "system" {
    fn GetStockObject(object: i32) -> u32;
}

#[link(
    name = "advapi32",
    kind = "raw-dylib",
    import_name_type = "undecorated"
)]
unsafe extern "system" {
    fn RegCloseKey(key: u32) -> i32;
}

/// The shipped DLLs' entry points the import table names (none called): their addresses, taken so
/// the linker keeps the DLLs in the image's imports.
pub fn mapped() -> [usize; 3] {
    [
        GetDesktopWindow as *const () as usize,
        GetStockObject as *const () as usize,
        RegCloseKey as *const () as usize,
    ]
}
