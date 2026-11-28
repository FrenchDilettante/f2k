//! The variadic exports: each hands its fixed arguments and the address of its variable ones
//! (where its cdecl caller pushed them) to its body.

use super::*;

/// printf(format, ...).
#[unsafe(naked)]
#[unsafe(export_name = "f2k_export_printf")]
pub unsafe extern "C" fn printf() {
    core::arch::naked_asm!(
        "lea eax, [esp+8]",
        "push eax",
        "push dword ptr [esp+8]",
        "call {body}",
        "add esp, 8",
        "ret",
        body = sym printf_va,
    )
}

/// fprintf(stream, format, ...).
#[unsafe(naked)]
#[unsafe(export_name = "f2k_export_fprintf")]
pub unsafe extern "C" fn fprintf() {
    core::arch::naked_asm!(
        "lea eax, [esp+12]",
        "push eax",
        "push dword ptr [esp+12]",
        "push dword ptr [esp+12]",
        "call {body}",
        "add esp, 12",
        "ret",
        body = sym fprintf_va,
    )
}

/// wprintf(format, ...).
#[unsafe(naked)]
#[unsafe(export_name = "f2k_export_wprintf")]
pub unsafe extern "C" fn wprintf() {
    core::arch::naked_asm!(
        "lea eax, [esp+8]",
        "push eax",
        "push dword ptr [esp+8]",
        "call {body}",
        "add esp, 8",
        "ret",
        body = sym wprintf_va,
    )
}

/// fwprintf(stream, format, ...).
#[unsafe(naked)]
#[unsafe(export_name = "f2k_export_fwprintf")]
pub unsafe extern "C" fn fwprintf() {
    core::arch::naked_asm!(
        "lea eax, [esp+12]",
        "push eax",
        "push dword ptr [esp+12]",
        "push dword ptr [esp+12]",
        "call {body}",
        "add esp, 12",
        "ret",
        body = sym fwprintf_va,
    )
}

/// sprintf(buffer, format, ...).
#[unsafe(naked)]
#[unsafe(export_name = "f2k_export_sprintf")]
pub unsafe extern "C" fn sprintf() {
    core::arch::naked_asm!(
        "lea eax, [esp+12]",
        "push eax",
        "push dword ptr [esp+12]",
        "push dword ptr [esp+12]",
        "call {body}",
        "add esp, 12",
        "ret",
        body = sym sprintf_va,
    )
}

/// swprintf(buffer, format, ...).
#[unsafe(naked)]
#[unsafe(export_name = "f2k_export_swprintf")]
pub unsafe extern "C" fn swprintf() {
    core::arch::naked_asm!(
        "lea eax, [esp+12]",
        "push eax",
        "push dword ptr [esp+12]",
        "push dword ptr [esp+12]",
        "call {body}",
        "add esp, 12",
        "ret",
        body = sym swprintf_va,
    )
}

/// _snwprintf(buffer, count, format, ...).
#[unsafe(naked)]
#[unsafe(export_name = "f2k_export__snwprintf")]
pub unsafe extern "C" fn snwprintf() {
    core::arch::naked_asm!(
        "lea eax, [esp+16]",
        "push eax",
        "push dword ptr [esp+16]",
        "push dword ptr [esp+16]",
        "push dword ptr [esp+16]",
        "call {body}",
        "add esp, 16",
        "ret",
        body = sym snwprintf_va,
    )
}

/// _snprintf(buffer, count, format, ...).
#[unsafe(naked)]
#[unsafe(export_name = "f2k_export__snprintf")]
pub unsafe extern "C" fn snprintf() {
    core::arch::naked_asm!(
        "lea eax, [esp+16]",
        "push eax",
        "push dword ptr [esp+16]",
        "push dword ptr [esp+16]",
        "push dword ptr [esp+16]",
        "call {body}",
        "add esp, 16",
        "ret",
        body = sym snprintf_va,
    )
}

/// swscanf(input, format, ...).
#[unsafe(naked)]
#[unsafe(export_name = "f2k_export_swscanf")]
pub unsafe extern "C" fn swscanf() {
    core::arch::naked_asm!(
        "lea eax, [esp+12]",
        "push eax",
        "push dword ptr [esp+12]",
        "push dword ptr [esp+12]",
        "call {body}",
        "add esp, 12",
        "ret",
        body = sym swscanf_va,
    )
}

/// sscanf(input, format, ...).
#[unsafe(naked)]
#[unsafe(export_name = "f2k_export_sscanf")]
pub unsafe extern "C" fn sscanf() {
    core::arch::naked_asm!(
        "lea eax, [esp+12]",
        "push eax",
        "push dword ptr [esp+12]",
        "push dword ptr [esp+12]",
        "call {body}",
        "add esp, 12",
        "ret",
        body = sym sscanf_va,
    )
}

/// fscanf(stream, format, ...).
#[unsafe(naked)]
#[unsafe(export_name = "f2k_export_fscanf")]
pub unsafe extern "C" fn fscanf() {
    core::arch::naked_asm!(
        "lea eax, [esp+12]",
        "push eax",
        "push dword ptr [esp+12]",
        "push dword ptr [esp+12]",
        "call {body}",
        "add esp, 12",
        "ret",
        body = sym fscanf_va,
    )
}

/// scanf(format, ...).
#[unsafe(naked)]
#[unsafe(export_name = "f2k_export_scanf")]
pub unsafe extern "C" fn scanf() {
    core::arch::naked_asm!(
        "lea eax, [esp+8]",
        "push eax",
        "push dword ptr [esp+8]",
        "call {body}",
        "add esp, 8",
        "ret",
        body = sym scanf_va,
    )
}

/// fwscanf(stream, format, ...).
#[unsafe(naked)]
#[unsafe(export_name = "f2k_export_fwscanf")]
pub unsafe extern "C" fn fwscanf() {
    core::arch::naked_asm!(
        "lea eax, [esp+12]",
        "push eax",
        "push dword ptr [esp+12]",
        "push dword ptr [esp+12]",
        "call {body}",
        "add esp, 12",
        "ret",
        body = sym fwscanf_va,
    )
}

/// wscanf(format, ...).
#[unsafe(naked)]
#[unsafe(export_name = "f2k_export_wscanf")]
pub unsafe extern "C" fn wscanf() {
    core::arch::naked_asm!(
        "lea eax, [esp+8]",
        "push eax",
        "push dword ptr [esp+8]",
        "call {body}",
        "add esp, 8",
        "ret",
        body = sym wscanf_va,
    )
}
