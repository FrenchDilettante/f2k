//! The modeless dialogs' exports: CreateDialogParam and CreateDialogIndirectParam.

use super::*;
use crate::imports::{self, ResourceName};
use crate::procedure::Procedure;

/// RT_DIALOG: a dialog template resource.
const RT_DIALOG: u16 = 5;

/// The dialog template resource `name` of the module `instance`: its data; none with kernel32's
/// last error when the module has none.
///
/// # Safety
///
/// A string `name` is the caller's NUL-terminated string.
pub(super) unsafe fn template_resource(
    instance: usize,
    name: ResourceName,
) -> Option<&'static [u8]> {
    // SAFETY: the caller's contract.
    let found = unsafe { imports::find_named_resource(instance, RT_DIALOG, name) }?;
    imports::resource_data(instance, found)
}

/// A dialog made from the resource `name`: its handle, or 0 with the last error.
///
/// # Safety
///
/// A string `name` is the caller's NUL-terminated string.
unsafe fn create_from_resource(name: ResourceName, request: Request) -> usize {
    // SAFETY: the caller's contract.
    let Some(data) = (unsafe { template_resource(request.instance, name) }) else {
        return 0;
    };
    let read = |at: usize| data.get(at).copied();
    let mut reader = Reader::new(&read, data.as_ptr() as usize);
    create(&mut reader, request, true).unwrap_or(0)
}

/// CreateDialogParamW: the modeless dialog the module's template resource `name` describes,
/// `proc` its dialog procedure, `param` WM_INITDIALOG's lParam; its handle, or NULL with the last
/// error (ERROR_RESOURCE_NAME_NOT_FOUND for a template the module does not have).
///
/// # Safety
///
/// `name` is a resource number or a NUL-terminated UTF-16 string, as for the platform's.
#[unsafe(export_name = "f2k_export_CreateDialogParamW")]
pub unsafe extern "system" fn create_dialog_param_w(
    instance: usize,
    name: *const u16,
    owner: usize,
    proc: usize,
    param: i32,
) -> usize {
    let request = Request {
        instance,
        owner,
        proc: Procedure {
            address: proc as u32,
            ansi: false,
        },
        param,
        ansi: false,
        call: Call::of(
            &crate::spec::CreateDialogParamW,
            instance,
            name as usize,
            owner,
            proc,
            param,
        ),
    };
    // SAFETY: the caller's contract.
    unsafe { create_from_resource(ResourceName::Wide(name as usize), request) }
}

/// CreateDialogParamA: CreateDialogParamW's, the name an ANSI string or a number, the dialog and
/// its procedure the narrow caller's.
///
/// # Safety
///
/// As CreateDialogParamW's, the string ANSI.
#[unsafe(export_name = "f2k_export_CreateDialogParamA")]
pub unsafe extern "system" fn create_dialog_param_a(
    instance: usize,
    name: *const u8,
    owner: usize,
    proc: usize,
    param: i32,
) -> usize {
    let request = Request {
        instance,
        owner,
        proc: Procedure {
            address: proc as u32,
            ansi: true,
        },
        param,
        ansi: true,
        call: Call::of(
            &crate::spec::CreateDialogParamA,
            instance,
            name as usize,
            owner,
            proc,
            param,
        ),
    };
    // SAFETY: the caller's contract.
    unsafe { create_from_resource(ResourceName::Narrow(name as usize), request) }
}

/// A dialog request for the template `template` in the caller's memory, made through `entry`:
/// the dialog and its procedure the narrow caller's for `ansi`.
pub(super) fn indirect_request(
    entry: &'static rtl::stub::Entry,
    instance: usize,
    template: usize,
    owner: usize,
    proc: usize,
    param: i32,
    ansi: bool,
) -> Request {
    Request {
        instance,
        owner,
        proc: Procedure {
            address: proc as u32,
            ansi,
        },
        param,
        ansi,
        call: Call::of(entry, instance, template, owner, proc, param),
    }
}

/// The dialog the template in the caller's memory describes, made for `request` (shown when the
/// template asks for WS_VISIBLE and `show` lets it): its handle, or none with the last error.
///
/// # Safety
///
/// `template` is a DLGTEMPLATE or DLGTEMPLATEEX the call may read whole, DWORD-aligned.
pub(super) unsafe fn create_indirect(
    template: *const u8,
    request: Request,
    show: bool,
) -> Option<usize> {
    // SAFETY: the caller's template, which the reader reads only as far as its own structure goes.
    let read = |at: usize| Some(unsafe { template.wrapping_add(at).read() });
    let mut reader = Reader::new(&read, template as usize);
    create(&mut reader, request, show)
}

/// The AorW pair's flag: the dialog and its procedure are the narrow caller's (the A forms pass
/// it; any other bit, 1 included, leaves them the wide caller's, as the dialog2 capture shows).
pub(super) const DLG_ISANSI: u32 = 0x0002;

/// CreateDialogIndirectParamW: the modeless dialog the template in the caller's memory describes.
///
/// # Safety
///
/// `template` is a DLGTEMPLATE or DLGTEMPLATEEX the call may read whole, DWORD-aligned, as for the
/// platform's.
#[unsafe(export_name = "f2k_export_CreateDialogIndirectParamW")]
pub unsafe extern "system" fn create_dialog_indirect_param_w(
    instance: usize,
    template: *const u8,
    owner: usize,
    proc: usize,
    param: i32,
) -> usize {
    let request = indirect_request(
        &crate::spec::CreateDialogIndirectParamW,
        instance,
        template as usize,
        owner,
        proc,
        param,
        false,
    );
    // SAFETY: the caller's contract.
    unsafe { create_indirect(template, request, true) }.unwrap_or(0)
}

/// CreateDialogIndirectParamA: CreateDialogIndirectParamW's (a template's strings are wide in
/// either form), the dialog and its procedure the narrow caller's.
///
/// # Safety
///
/// As CreateDialogIndirectParamW's.
#[unsafe(export_name = "f2k_export_CreateDialogIndirectParamA")]
pub unsafe extern "system" fn create_dialog_indirect_param_a(
    instance: usize,
    template: *const u8,
    owner: usize,
    proc: usize,
    param: i32,
) -> usize {
    let request = indirect_request(
        &crate::spec::CreateDialogIndirectParamA,
        instance,
        template as usize,
        owner,
        proc,
        param,
        true,
    );
    // SAFETY: the caller's contract.
    unsafe { create_indirect(template, request, true) }.unwrap_or(0)
}

/// CreateDialogIndirectParamAorW: the two forms' common entry, undocumented, which COMDLG32 calls:
/// the narrow form's for DLG_ISANSI in `flags`, the wide form's otherwise.
///
/// # Safety
///
/// As CreateDialogIndirectParamW's.
#[unsafe(export_name = "f2k_export_CreateDialogIndirectParamAorW")]
pub unsafe extern "system" fn create_dialog_indirect_param_aorw(
    instance: usize,
    template: *const u8,
    owner: usize,
    proc: usize,
    param: i32,
    flags: u32,
) -> usize {
    let request = indirect_request(
        &crate::spec::CreateDialogIndirectParamAorW,
        instance,
        template as usize,
        owner,
        proc,
        param,
        flags & DLG_ISANSI != 0,
    );
    // SAFETY: the caller's contract.
    unsafe { create_indirect(template, request, true) }.unwrap_or(0)
}

#[cfg(test)]
mod tests {

    use rtl::user::*;

    use super::*;
    use crate::dialog::testkit::*;
    use crate::window;

    /// The AorW pair makes the narrow caller's dialog for DLG_ISANSI only (the dialog2 capture's
    /// flags 0, 1 and 2).
    #[test]
    fn the_aorw_flag_picks_the_form() {
        crate::class::SYSTEM_CLASSES_WANTED.with(|wanted| wanted.set(true));
        let template = button_template(WS_POPUP, &[]);
        for (flags, ansi) in [(0, false), (1, false), (2, true)] {
            // SAFETY: the template above, whole.
            let dialog = unsafe {
                create_dialog_indirect_param_aorw(
                    0x40_0000,
                    template.as_ptr().cast(),
                    0,
                    0,
                    0,
                    flags,
                )
            };
            assert_ne!(dialog, 0);
            assert_eq!(kept::procedure(dialog), Some((0, ansi)), "flags {flags}");
            window::destroy_window(dialog);
        }
    }
}
