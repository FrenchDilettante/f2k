//! The identity rules: what kind of image the loader takes as a program, a DLL or a kernel module,
//! by its subsystem, its DLL flag and its entry point, and where its preferred base may put it.

use rtl::image::{
    ImageNtHeaders32,
    FILE_DLL,
    SUBSYSTEM_NATIVE,
    SUBSYSTEM_WINDOWS_CUI,
    SUBSYSTEM_WINDOWS_GUI,
};

use super::{Reject, IMAGE_BASE_ALIGNMENT, MAX_IMAGE_SIZE, USER_SPACE_END};

/// The identity contracts of the image whose NT headers are `nt`: a program must be a Windows
/// GUI or console image, or a native one (smss.exe, csrss.exe, autochk.exe: ntdll's alone, which
/// Windows 2000's kernel starts and maps as any other), with an entry point; a DLL may be any
/// subsystem and may have no entry point (nothing to call at attach). Which programs a caller
/// starts is the caller's rule, as on Windows 2000: kernel32's CreateProcess refuses a native
/// image, the kernel's own start takes one. Other subsystems (OS/2, POSIX) have no server on F2K
/// and stay refused. A kernel module must be a native image or a DLL with
/// an entry point (DriverEntry). Either has sections, and a preferred base at which it fits in its
/// space: below user space's end for a user image, below 4 GiB for a module (which the loader
/// moves to the modules region).
pub(super) fn check_identity(nt: &ImageNtHeaders32, kernel_module: bool) -> Result<(), Reject> {
    let optional = &nt.optional_header;
    let dll = nt.file_header.characteristics & FILE_DLL != 0;
    if nt.file_header.number_of_sections == 0 {
        return Err(Reject::NoSections);
    }
    let base = optional.image_base;
    if base == 0 || !base.is_multiple_of(IMAGE_BASE_ALIGNMENT) {
        return Err(Reject::ImageBaseUnaligned);
    }
    if kernel_module {
        // A driver is a native image (the DDK's /DRIVER link sets no DLL flag); an export driver
        // or a kernel DLL is flagged a DLL.
        if !dll && optional.subsystem != SUBSYSTEM_NATIVE {
            return Err(Reject::NotADll);
        }
        if optional.address_of_entry_point == 0 {
            return Err(Reject::NoEntryPoint);
        }
    } else {
        if !dll
            && !matches!(
                optional.subsystem,
                SUBSYSTEM_WINDOWS_GUI | SUBSYSTEM_WINDOWS_CUI | SUBSYSTEM_NATIVE
            )
        {
            return Err(Reject::WrongSubsystem);
        }
        if !dll && optional.address_of_entry_point == 0 {
            return Err(Reject::NoEntryPoint);
        }
    }
    if optional.size_of_image > MAX_IMAGE_SIZE {
        return Err(Reject::ImageTooLarge);
    }
    let end = u64::from(base) + u64::from(optional.size_of_image);
    if kernel_module {
        // Any preferred base: the DDK links drivers at 0x10000, and the loader moves every module
        // to its run of the modules region (a module that must move needs its relocations).
        if end > 1 << 32 {
            return Err(Reject::ImageOutsideKernelSpace);
        }
    } else if end > u64::from(USER_SPACE_END) {
        return Err(Reject::ImageOutsideUserSpace);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::pe::testing::*;
    use crate::exec::pe::{Image, USER_SPACE_END};

    #[test]
    fn zero_entry_point_rejects() {
        let bad = patched(EXIT0, |b| w32(b, off_opt(b) + 16, 0));
        assert_eq!(Image::parse(&bad), Err(Reject::NoEntryPoint));
    }

    #[test]
    fn the_preferred_base_is_the_mapping_base() {
        // cmd.exe's preferred base: a program linked anywhere in user space parses there.
        let moved = patched(EXIT0, |b| w32(b, off_opt(b) + 28, 0x4AD0_0000));
        let image = parse_ok(&moved);
        assert_eq!(image.image_base(), 0x4AD0_0000);
        assert_eq!(image.entry_va(), 0x4AD0_1000);
    }

    #[test]
    fn unaligned_image_base_rejects() {
        for base in [0, 0x0040_1000, 0x0040_8000] {
            let bad = patched(EXIT0, |b| w32(b, off_opt(b) + 28, base));
            assert_eq!(
                Image::parse(&bad),
                Err(Reject::ImageBaseUnaligned),
                "{base:#x}"
            );
        }
    }

    #[test]
    fn image_past_user_space_rejects() {
        // exit0 spans 0x3000 bytes: at 0x7FFF0000 it still fits, one unit higher it reaches into
        // the kernel window, and near the top of the address space its end wraps.
        let fits = patched(EXIT0, |b| w32(b, off_opt(b) + 28, 0x7FFF_0000));
        assert_eq!(parse_ok(&fits).image_base(), 0x7FFF_0000);
        for base in [USER_SPACE_END, 0xFFFF_0000] {
            let bad = patched(EXIT0, |b| w32(b, off_opt(b) + 28, base));
            assert_eq!(
                Image::parse(&bad),
                Err(Reject::ImageOutsideUserSpace),
                "{base:#x}"
            );
        }
    }

    #[test]
    fn foreign_subsystems_reject() {
        // Unknown (0), OS/2 (5), POSIX (7) and CE (9) are not programs this loader runs; the
        // rejection maps to the bad-exe-format error the platform reports for them.
        for subsystem in [0, 5, 7, 9] {
            let bad = patched(EXIT0, |b| w16(b, off_opt(b) + 68, subsystem));
            assert_eq!(
                Image::parse(&bad),
                Err(Reject::WrongSubsystem),
                "subsystem {subsystem}"
            );
        }
    }

    /// A native program (subsystem 1, ntdll's alone: smss.exe's kind) is a program the loader
    /// maps, as Windows 2000's kernel maps smss.exe; it still needs its entry point.
    #[test]
    fn a_native_program_accepts() {
        let native = patched(EXIT0, |b| w16(b, off_opt(b) + 68, 1));
        let image = Image::parse_program(&native).expect("a native program parses");
        assert_eq!(image.subsystem(), 1);
        assert!(!image.is_dll());
        let no_entry = patched(&native, |b| w32(b, off_opt(b) + 16, 0));
        assert_eq!(Image::parse(&no_entry), Err(Reject::NoEntryPoint));
    }

    /// The identity rules for a kernel module are unchanged by a native program's acceptance: a
    /// native image is a driver, a console one neither a driver nor a DLL.
    #[test]
    fn a_kernel_module_is_native_or_a_dll() {
        let native = patched(EXIT0, |b| w16(b, off_opt(b) + 68, 1));
        assert!(Image::parse_kernel_module(&native).is_ok());
        assert_eq!(
            Image::parse_kernel_module(EXIT0),
            Err(Reject::NotADll),
            "a console program is no kernel module"
        );
        assert!(Image::parse_kernel_module(&as_dll(EXIT0)).is_ok());
    }

    #[test]
    fn a_gui_subsystem_program_accepts() {
        let gui = patched(EXIT0, |b| w16(b, off_opt(b) + 68, 2));
        let image = Image::parse_program(&gui).expect("a GUI program parses");
        assert_eq!(image.subsystem(), 2);
        assert!(!image.is_dll());
    }

    #[test]
    fn the_gui_rung_parses_as_a_program() {
        let image = Image::parse_program(HELLOGUI).expect("hellogui parses as a program");
        assert_eq!(image.subsystem(), 2, "hellogui.exe is a windows-GUI image");
        assert!(!image.is_dll());
    }

    #[test]
    fn the_fixtures_are_programs() {
        for src in [EXIT0, RET0] {
            let image = Image::parse_program(src).expect("fixture parses as a program");
            assert!(!image.is_dll());
            assert_eq!(image.characteristics() & FILE_DLL, 0);
        }
    }

    #[test]
    fn the_dll_flag_makes_a_dll() {
        let dll = as_dll(EXIT0);
        assert!(parse_ok(&dll).is_dll());
        assert_eq!(Image::parse_program(&dll), Err(Reject::NotAProgram));
    }

    #[test]
    fn a_dll_carries_either_subsystem() {
        // The subsystem field does not tell a DLL apart: GUI-subsystem DLLs exist (msvcrt.dll).
        for subsystem in [2, 3] {
            let dll = patched(&as_dll(EXIT0), |b| w16(b, off_opt(b) + 68, subsystem));
            assert!(parse_ok(&dll).is_dll(), "subsystem {subsystem}");
        }
    }

    #[test]
    fn a_dll_may_have_no_entry_point() {
        let dll = patched(&as_dll(EXIT0), |b| w32(b, off_opt(b) + 16, 0));
        assert_eq!(parse_ok(&dll).entry_rva(), 0);
        // A DLL's entry point, when it has one, is held to the executable-section rule.
        let outside = patched(&as_dll(EXIT0), |b| w32(b, off_opt(b) + 16, 0x2000));
        assert_eq!(Image::parse(&outside), Err(Reject::EntryNotExecutable));
    }
}
