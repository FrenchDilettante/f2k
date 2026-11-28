//! The kernel's two system-service tables (ntoskrnl's and win32k's) and the wrappers that decode
//! each service's argument block for its handler.

use std::fmt::Write;

use super::{banner, quote};
use crate::{w2k, ArgKind, Export, Implementation, Spec};

/// The kernel's NT service table over ntdll's spec: `NT_SERVICE_LIMIT` (Windows 2000's
/// KiServiceLimit) and `NT_SERVICES`, one `(number, service, argument bytes, handler)` entry per
/// ntoskrnl service the spec declares, in number order, each handler a generated wrapper (see
/// [`service_table`]). `ServiceFn` resolves in the including module's scope.
pub fn nt_services(spec: &Spec, source: &str) -> String {
    let services: Vec<&Export> = spec.exports.iter().filter(|e| e.is_nt_service()).collect();
    let mut out = banner(source);
    writeln!(
        out,
        "/// Windows 2000's KiServiceLimit: the first number past its last system service.\n\
         pub const NT_SERVICE_LIMIT: u32 = {};\n",
        w2k::service_limit()
    )
    .unwrap();
    out.push_str(
        "/// The system services F2K serves: (number, service, argument bytes, handler), in number order,\n\
         /// the numbers Windows 2000's. A number below the limit absent from here is a service F2K does\n\
         /// not have.\n",
    );
    service_table(&mut out, "NT_SERVICES", services);
    out
}

/// The kernel's second service table, win32k's, over the specs of the DLLs that enter it (user32's
/// and gdi32's internal `NtUser*` and `NtGdi*` calls): `WIN32K_SERVICE_LIMIT` (Windows 2000's
/// W32pServiceLimit: how many services the table holds) and `WIN32K_SERVICES`, entries as
/// [`nt_services`]' with the services' whole numbers (from 0x1000), wrappers alike.
pub fn win32k_services(specs: &[(&str, &Spec)], source: &str) -> String {
    let services: Vec<&Export> = specs
        .iter()
        .flat_map(|(_, spec)| spec.exports.iter())
        .filter(|e| e.is_win32k_service())
        .collect();
    let mut out = banner(source);
    writeln!(
        out,
        "/// Windows 2000's W32pServiceLimit: how many services win32k's table holds (an index at or\n\
         /// past it, the number's low 12 bits, names none).\n\
         pub const WIN32K_SERVICE_LIMIT: u32 = {};\n",
        w2k::win32k_service_limit()
    )
    .unwrap();
    out.push_str(
        "/// win32k's services F2K serves: (number, service, argument bytes, handler), in number order,\n\
         /// the numbers Windows 2000's (from 0x1000). A number in the table absent from here is a\n\
         /// service F2K does not have.\n",
    );
    service_table(&mut out, "WIN32K_SERVICES", services);
    out
}

/// A service table named `name`: one `(number, service, argument bytes, handler)` entry per
/// service, in number order, then each handler, a generated wrapper: decode the argument block by
/// the spec's kinds, call the typed handler with the call's context first (the trap frame and the
/// service's passive-level token, which the system-call entry makes), and put its NTSTATUS in EAX
/// ([`NtCall::finish`] in `nt::call`).
fn service_table(out: &mut String, name: &str, mut services: Vec<&Export>) {
    services.sort_by_key(|export| export.syscall_number());
    writeln!(
        out,
        "pub const {name}: [(u32, &str, u32, ServiceFn); {}] = [",
        services.len()
    )
    .unwrap();
    for export in &services {
        writeln!(
            out,
            "    ({:#05x}, {}, {}, {}),",
            export.syscall_number().expect("a service has its number"),
            quote(&export.name),
            export.arg_bytes(),
            export.nt_wrapper()
        )
        .unwrap();
    }
    out.push_str("];\n");
    for export in &services {
        let Implementation::Syscall(path) = &export.implementation else {
            unreachable!("a service table holds system services")
        };
        out.push('\n');
        writeln!(
            out,
            "/// {}'s wrapper: the system service `{path}`.",
            export.name
        )
        .unwrap();
        writeln!(out, "#[allow(non_snake_case, unused_imports)]").unwrap();
        writeln!(
            out,
            "fn {}(frame: &mut crate::user::TrapFrame, args: &[u32], \
             passive: &mut crate::level::At<crate::level::Passive>) {{",
            export.nt_wrapper()
        )
        .unwrap();
        writeln!(out, "    use crate::nt::call::*;").unwrap();
        if export.args.is_empty() {
            writeln!(out, "    let _ = args;").unwrap();
        }
        writeln!(out, "    let mut call = NtCall::new(frame, passive);").unwrap();
        let mut call_args = vec!["&mut call".to_string()];
        call_args.extend(decode_args(export));
        writeln!(out, "    let result = {path}({});", call_args.join(", ")).unwrap();
        writeln!(out, "    call.finish(result);").unwrap();
        out.push_str("}\n");
    }
}

/// The expressions a wrapper decodes `export`'s argument block (`args`, dwords) into, by the spec's
/// kinds, in argument order. A system service takes no string kinds (the spec refuses them: NT's
/// strings are UNICODE_STRINGs behind pointers).
fn decode_args(export: &Export) -> Vec<String> {
    let mut decoded = Vec::new();
    let mut word = 0usize;
    for arg in &export.args {
        let at = |offset: usize| format!("args[{}]", word + offset);
        decoded.push(match arg.kind {
            ArgKind::U32 => at(0),
            ArgKind::I32 => format!("{} as i32", at(0)),
            ArgKind::Bool => format!("{} != 0", at(0)),
            ArgKind::Boolean => format!("{} as u8 != 0", at(0)),
            ArgKind::Handle => format!("Handle({})", at(0)),
            ArgKind::Ptr => format!("UserAddr({})", at(0)),
            ArgKind::PtrTo(pointee) => format!("UserPtr::<{}>::at({})", pointee.rust(), at(0)),
            ArgKind::U64 => format!("u64::from({}) | (u64::from({}) << 32)", at(0), at(1)),
            ArgKind::Str { .. } | ArgKind::Varargs => {
                unreachable!(
                    "{}: a system service takes no strings or variable arguments",
                    export.name
                )
            }
        });
        word += (arg.kind.bytes() / 4) as usize;
    }
    decoded
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::tests::SYSCALLS;
    use crate::emit::{dll_def, dll_exports, dll_stubs, nt_stub_bytes};
    use crate::parse_spec;
    use crate::tests::SPEC;

    #[test]
    fn system_services_take_windows_2000s_numbers_and_their_zw_names() {
        let ntdll = parse_spec(SYSCALLS).unwrap();
        let out = nt_services(&ntdll, "t");
        assert!(
            out.contains("pub const NT_SERVICE_LIMIT: u32 = 248;"),
            "{out}"
        );
        assert!(out.contains("    (0x018, \"NtClose\", 4, nt_NtClose),\n    (0x064, \"NtOpenFile\", 24, nt_NtOpenFile),"), "{out}");
        assert!(out.contains("    let result = crate::nt::object::close(&mut call, Handle(args[0]));\n    call.finish(result);"), "{out}");
        assert!(
            out.contains("UserPtr::<u32>::at(args[0]), args[1], UserAddr(args[2])"),
            "{out}"
        );
        let kernel32 = parse_spec(SPEC).unwrap();
        let specs = [("kernel32", &kernel32), ("ntdll", &ntdll)];
        let stubs = dll_stubs(&specs, "ntdll");
        assert!(
            stubs.contains("_f2k_nt_NtClose:\n    mov eax, 0x18\n    lea edx, [esp+4]\n    int SYSCALL_VECTOR\n    ret 4\n"),
            "{stubs}"
        );
        assert!(!dll_stubs(&specs, "kernel32").contains("_f2k_nt_"));
        let def = dll_def(&specs, "ntdll", &[]).unwrap();
        assert_eq!(
            def,
            "LIBRARY ntdll.dll\nEXPORTS\n  NtClose=f2k_nt_NtClose @1\n  ZwClose=f2k_nt_NtClose @2\n  \
             NtOpenFile=f2k_nt_NtOpenFile @3\n  ZwOpenFile=f2k_nt_NtOpenFile @4\n"
        );
        assert_eq!(
            nt_stub_bytes(0x18, 4),
            [0xB8, 0x18, 0, 0, 0, 0x8D, 0x54, 0x24, 0x04, 0xCD, 0x2E, 0xC2, 4, 0]
        );
    }

    /// A BOOLEAN argument is its dword's low byte, as NT reads a UCHAR pushed as a dword; a BOOL is
    /// the whole dword.
    #[test]
    fn booleans_decode_their_low_byte() {
        let ntdll = parse_spec(
            "[[group]]\nkey = \"nt\"\ntitle = \"nt\"\n\n[[export]]\n\
             name = \"NtDelayExecution\"\ngroup = \"nt\"\n\
             args = [\"boolean Alertable\", \"ptr<u64> DelayInterval\"]\n\
             impl = { syscall = \"crate::nt::sync::delay_execution\" }\n",
        )
        .unwrap();
        assert_eq!(ntdll.exports[0].args[0].kind, ArgKind::Boolean);
        let out = nt_services(&ntdll, "t");
        assert!(
            out.contains(
                "crate::nt::sync::delay_execution(&mut call, args[0] as u8 != 0, \
                 UserPtr::<u64>::at(args[1]))"
            ),
            "{out}"
        );
    }

    /// win32k's services: the kernel's second table, by their whole numbers; user32's stubs on
    /// those numbers; nothing in the `.def` (they are user32's own calls).
    #[test]
    fn win32k_services_are_the_second_table_and_unexported() {
        let user32 = parse_spec(
            "[[group]]\nkey = \"winsta\"\ntitle = \"winsta\"\n\n[[export]]\n\
             name = \"NtUserGetThreadDesktop\"\ngroup = \"winsta\"\n\
             args = [\"u32 ThreadId\", \"ptr<u32> Desktop\"]\n\
             impl = { syscall = \"crate::win32k::winsta::get_thread_desktop\" }\ninternal = true\n",
        )
        .unwrap();
        let ntdll = parse_spec(SYSCALLS).unwrap();
        let specs = [("ntdll", &ntdll), ("user32", &user32)];
        let table = win32k_services(&specs, "t");
        assert!(
            table.contains("pub const WIN32K_SERVICE_LIMIT: u32 = 640;"),
            "{table}"
        );
        assert!(
            table.contains(
                "pub const WIN32K_SERVICES: [(u32, &str, u32, ServiceFn); 1] = [\n    \
                 (0x11a2, \"NtUserGetThreadDesktop\", 8, nt_NtUserGetThreadDesktop),\n];"
            ),
            "{table}"
        );
        assert!(
            table.contains(
                "crate::win32k::winsta::get_thread_desktop(&mut call, args[0], \
                 UserPtr::<u32>::at(args[1]))"
            ),
            "{table}"
        );
        assert!(!nt_services(&ntdll, "t").contains("NtUser"));
        assert!(
            !nt_services(&user32, "t").contains("NtUser"),
            "ntoskrnl's alone"
        );
        assert!(dll_stubs(&specs, "user32").contains(
            "_f2k_nt_NtUserGetThreadDesktop:\n    mov eax, 0x11a2\n    lea edx, [esp+4]\n    \
             int SYSCALL_VECTOR\n    ret 8\n"
        ));
        assert_eq!(
            dll_def(&specs, "user32", &[]).unwrap(),
            "LIBRARY user32.dll\nEXPORTS\n"
        );
        assert!(!dll_exports(&user32, "t").contains("NtUser"));
    }
}
