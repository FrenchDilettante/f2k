//! The system environment: `Environment`'s values, which smss sets in its own environment once
//! the registry is initialized (smss.md §2.2, step 9), so that every process it starts inherits
//! them, and the processors' variables it writes into `Environment` first, at each boot.
//!
//! - The processors' variables come from the kernel's processor information
//!   (NtQuerySystemInformation): PROCESSOR_ARCHITECTURE (`x86`), PROCESSOR_LEVEL (the family, in
//!   decimal), PROCESSOR_REVISION (model and stepping, four hex digits), PROCESSOR_IDENTIFIER (`x86
//!   Family 6 Model 8 Stepping 3`) and NUMBER_OF_PROCESSORS (in decimal), each a REG_SZ. Windows
//!   XP's smss computes them at each boot so (SmpCreateDynamicEnvironmentVariables); which of them
//!   Windows 2000's setup writes instead is book question B5. The identifier lacks the vendor's `,
//!   GenuineIntel` Windows reads from the hardware key, which F2K does not have.
//! - Each `Environment` value then becomes a variable of its name, in the key's order: a REG_SZ's
//!   text as it is, a REG_EXPAND_SZ's expanded through smss's environment as it stands
//!   (RtlExpandEnvironmentStrings_U: `%SystemRoot%`, which the kernel gave smss, and any variable
//!   set before it), as RtlQueryRegistryValues hands them to Windows 2000's smss; another type is
//!   passed over.

use core::fmt::Write;

use native::WideBuf;

use crate::config::{text, REG_EXPAND_SZ, REG_SZ};

/// What a processor variable's text takes at most.
pub const VARIABLE: usize = 64;

/// The processors as the kernel describes them (SYSTEM_PROCESSOR_INFORMATION's part smss reads,
/// and SYSTEM_BASIC_INFORMATION's count).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Processors {
    pub architecture: u16,
    pub level: u16,
    pub revision: u16,
    pub count: u8,
}

/// The architecture's name, as PROCESSOR_ARCHITECTURE spells it.
fn architecture(code: u16) -> &'static str {
    match code {
        0 => "x86",
        1 => "MIPS",
        2 => "ALPHA",
        3 => "PPC",
        6 => "IA64",
        _ => "Unknown",
    }
}

/// The processors' variables, by name (see the module notes).
pub fn processor_variables(processors: Processors) -> [(&'static str, WideBuf<VARIABLE>); 5] {
    let format = |arguments: core::fmt::Arguments| {
        let mut text = WideBuf::new();
        let _ = text.write_fmt(arguments);
        text
    };
    let name = architecture(processors.architecture);
    let (model, stepping) = (processors.revision >> 8, processors.revision & 0xFF);
    [
        ("PROCESSOR_ARCHITECTURE", format(format_args!("{name}"))),
        (
            "PROCESSOR_IDENTIFIER",
            format(format_args!(
                "{name} Family {} Model {model} Stepping {stepping}",
                processors.level
            )),
        ),
        (
            "PROCESSOR_LEVEL",
            format(format_args!("{}", processors.level)),
        ),
        (
            "PROCESSOR_REVISION",
            format(format_args!("{:04x}", processors.revision)),
        ),
        (
            "NUMBER_OF_PROCESSORS",
            format(format_args!("{}", processors.count)),
        ),
    ]
}

/// What expands a REG_EXPAND_SZ's references: smss's environment on the target.
pub trait Expand {
    /// `source` expanded into `out`: the expansion's units, or the status refusing it.
    fn expand<'o>(&self, source: &[u16], out: &'o mut [u16]) -> Result<&'o [u16], u32>;
}

/// The variable's value an `Environment` value of `kind` and `data` gives (see the module notes),
/// expanded into `out` when it must be: none for a type that is no variable's.
pub fn value<'o>(
    environment: &impl Expand,
    kind: u32,
    data: &'o [u16],
    out: &'o mut [u16],
) -> Option<Result<&'o [u16], u32>> {
    match kind {
        REG_SZ => Some(Ok(text(data))),
        REG_EXPAND_SZ => Some(environment.expand(text(data), out)),
        _ => None,
    }
}

#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub use calls::*;

/// The variables written and set on the target.
#[cfg(all(target_arch = "x86", target_os = "windows"))]
mod calls {
    use native::registry::Key;
    use native::system::{processor_count, processor_information};
    use native::{debug, units_of, Startup, Status, Wide};

    use super::{processor_variables, value, Expand, Processors};
    use crate::config::{wide, ANSWER, REG_SZ};

    impl Expand for Startup {
        fn expand<'o>(&self, source: &[u16], out: &'o mut [u16]) -> Result<&'o [u16], u32> {
            Startup::expand(self, source, out)
        }
    }

    /// The processors' variables written into `environment` (the Environment subkey), each a
    /// REG_SZ of its text and its NUL.
    pub fn write_processor_variables(environment: &Key) -> Result<(), Status> {
        let information = processor_information()?;
        let processors = Processors {
            architecture: information.architecture,
            level: information.level,
            revision: information.revision,
            count: processor_count()?,
        };
        for (name, text) in processor_variables(processors) {
            let mut data = [0u8; 2 * (super::VARIABLE + 1)];
            for (pair, unit) in data.as_chunks_mut::<2>().0.iter_mut().zip(text.units()) {
                pair.copy_from_slice(&unit.to_le_bytes());
            }
            let length = 2 * (text.units().len() + 1);
            environment.set(wide::<32>(name).units(), REG_SZ, &data[..length])?;
        }
        Ok(())
    }

    /// `environment`'s values (the Environment subkey) set in smss's own environment, in turn.
    pub fn set_system_environment(environment: &Key, startup: &mut Startup) -> Result<(), Status> {
        let mut index = 0;
        loop {
            let mut answer = [0u8; ANSWER];
            let Some(named) = environment.enumerate(index, &mut answer)? else {
                return Ok(());
            };
            index += 1;
            let (mut name, mut data, mut expanded) = ([0u16; 64], [0u16; 1024], [0u16; 1024]);
            let (Ok(name), Ok(data)) = (
                units_of(named.name, &mut name),
                units_of(named.value.data, &mut data),
            ) else {
                debug!(
                    "smss: environment value {}: too long, passed over\n",
                    index - 1
                );
                continue;
            };
            match value(&*startup, named.value.kind, data, &mut expanded) {
                None => debug!(
                    "smss: environment {}: not a string, passed over\n",
                    Wide(name)
                ),
                Some(Err(status)) => {
                    debug!(
                        "smss: environment {}: not expanded ({:#010x})\n",
                        Wide(name),
                        status
                    )
                }
                Some(Ok(text)) => {
                    startup.set_variable(name, text)?;
                    debug!("smss: environment {}={}\n", Wide(name), Wide(text));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn shown(units: &[u16]) -> String {
        String::from_utf16_lossy(units)
    }

    /// An environment of SystemRoot alone, as the kernel starts smss with; `%NAME%` of another name
    /// stays as written (RtlExpandEnvironmentStrings_U's rule).
    struct Kernel;

    impl Expand for Kernel {
        fn expand<'o>(&self, source: &[u16], out: &'o mut [u16]) -> Result<&'o [u16], u32> {
            let expanded = shown(source).replace("%SystemRoot%", "C:\\WINNT");
            let expanded = units(&expanded);
            let out = out.get_mut(..expanded.len()).ok_or(0xC000_0023u32)?;
            out.copy_from_slice(&expanded);
            Ok(out)
        }
    }

    /// A REG_EXPAND_SZ is expanded, a REG_SZ taken as it is (a `%` in it too), NULs dropped;
    /// another type is none; a failed expansion its status.
    #[test]
    fn the_environment_values_become_variables() {
        let mut out = [0u16; 64];
        let path = units("%SystemRoot%\\system32;%SystemRoot%\0");
        assert_eq!(
            value(&Kernel, REG_EXPAND_SZ, &path, &mut out).map(|v| v.map(shown)),
            Some(Ok("C:\\WINNT\\system32;C:\\WINNT".into()))
        );
        let os = units("Windows_NT%SystemRoot%\0");
        assert_eq!(
            value(&Kernel, REG_SZ, &os, &mut out).map(|v| v.map(shown)),
            Some(Ok("Windows_NT%SystemRoot%".into()))
        );
        assert_eq!(
            value(&Kernel, crate::config::REG_DWORD, &[1, 0], &mut out),
            None
        );
        let mut short = [0u16; 4];
        assert_eq!(
            value(&Kernel, REG_EXPAND_SZ, &path, &mut short),
            Some(Err(0xC000_0023))
        );
    }

    /// The processors' variables: the architecture's name, the family in decimal, model and
    /// stepping in the revision's two bytes, the count.
    #[test]
    fn the_processor_variables_describe_the_processors() {
        let variables = processor_variables(Processors {
            architecture: 0,
            level: 6,
            revision: 0x0803,
            count: 1,
        });
        let shown: Vec<(&str, String)> = variables
            .iter()
            .map(|(name, text)| (*name, shown(text.units())))
            .collect();
        assert_eq!(
            shown,
            [
                ("PROCESSOR_ARCHITECTURE", "x86".to_string()),
                (
                    "PROCESSOR_IDENTIFIER",
                    "x86 Family 6 Model 8 Stepping 3".into()
                ),
                ("PROCESSOR_LEVEL", "6".into()),
                ("PROCESSOR_REVISION", "0803".into()),
                ("NUMBER_OF_PROCESSORS", "1".into()),
            ]
        );
        let other = processor_variables(Processors {
            architecture: 9,
            level: 15,
            revision: 0x0211,
            count: 2,
        });
        assert_eq!(shown_of(&other[0].1), "Unknown");
        assert_eq!(shown_of(&other[4].1), "2");
    }

    fn shown_of(text: &WideBuf<VARIABLE>) -> String {
        shown(text.units())
    }
}
