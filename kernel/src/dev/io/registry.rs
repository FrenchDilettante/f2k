//! A service key's name as Windows 2000's object manager gives it (the RegistryPath a driver is
//! handed), and the way back to F2K's registry.

use rtl::text::eq_ignore_case as same_name;

use super::names::SEPARATOR;

/// The name Windows 2000's object manager gives a service key: each component as `stored` spells
/// it, the hive roots upper-case (`\REGISTRY\MACHINE\SYSTEM`), the current control set as the
/// set it links to (`ControlSet001`; F2K has only CurrentControlSet, no link). None when `out` has
/// no room: no component is cut short. The tests' whole-name form of [`push_object_component`].
#[cfg_attr(not(test), allow(dead_code))]
pub fn registry_object_name(stored: &[&[u16]], out: &mut [u16]) -> Option<usize> {
    let mut length = 0;
    for (index, component) in stored.iter().enumerate() {
        push_object_component(index, component, out, &mut length)?;
    }
    Some(length)
}

/// The component at `index` of a service key's object name (see [`registry_object_name`]),
/// after a separator, onto `out` at `*length`, which moves past it. None when `out` has no room.
pub fn push_object_component(
    index: usize,
    component: &[u16],
    out: &mut [u16],
    length: &mut usize,
) -> Option<()> {
    let mut push = |units: &[u16]| -> Option<core::ops::Range<usize>> {
        let at = *length;
        out.get_mut(at..at + units.len())?.copy_from_slice(units);
        *length += units.len();
        Some(at..*length)
    };
    push(&[SEPARATOR])?;
    if index == 3 && same_name(component, &CURRENT_CONTROL_SET.map(u16::from)) {
        push(&CONTROL_SET_001.map(u16::from))?;
        return Some(());
    }
    let pushed = push(component)?;
    if index < 3 {
        for unit in &mut out[pushed] {
            *unit = rtl::text::upcase(*unit);
        }
    }
    Some(())
}

/// The current control set's key name.
const CURRENT_CONTROL_SET: [u8; 17] = *b"CurrentControlSet";

/// The control set Windows 2000's CurrentControlSet links to, as a RegistryPath names it.
const CONTROL_SET_001: [u8; 13] = *b"ControlSet001";

/// A registry path below `\Registry` as F2K's registry holds it: the control set's linked name,
/// `MACHINE\SYSTEM\ControlSet001`, read as the one F2K has, CurrentControlSet (the inverse of
/// [`registry_object_name`]). Into `out`: its length.
pub fn registry_path_below_root(units: &[u16], out: &mut [u16]) -> Option<usize> {
    let mut length = 0;
    for (index, component) in units.split(|&unit| unit == SEPARATOR).enumerate() {
        if index > 0 {
            *out.get_mut(length)? = SEPARATOR;
            length += 1;
        }
        let control_set = CURRENT_CONTROL_SET.map(u16::from);
        let shown: &[u16] = if index == 2 && same_name(component, &CONTROL_SET_001.map(u16::from)) {
            &control_set
        } else {
            component
        };
        out.get_mut(length..length + shown.len())?
            .copy_from_slice(shown);
        length += shown.len();
    }
    Some(length)
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;

    use super::*;

    /// The RegistryPath DriverEntry is handed: the hive roots upper-case, the current control set
    /// as ControlSet001 (the capture's Length 116), and its way back to F2K's key.
    #[test]
    fn the_registry_path_is_the_object_manager_s() {
        let parts = [
            wide("REGISTRY"),
            wide("MACHINE"),
            wide("SYSTEM"),
            wide("CurrentControlSet"),
            wide("Services"),
            wide("F2Kdrvload"),
        ];
        let parts: std::vec::Vec<&[u16]> = parts.iter().map(|part| part.as_slice()).collect();
        let mut out = [0u16; 128];
        let length = registry_object_name(&parts, &mut out).unwrap();
        let path = std::string::String::from_utf16(&out[..length]).unwrap();
        assert_eq!(
            path,
            "\\REGISTRY\\MACHINE\\SYSTEM\\ControlSet001\\Services\\F2Kdrvload"
        );
        assert_eq!(length * 2, 116);
        let mut back = [0u16; 128];
        let below = &out[10..length];
        let n = registry_path_below_root(below, &mut back).unwrap();
        assert_eq!(
            std::string::String::from_utf16(&back[..n]).unwrap(),
            "MACHINE\\SYSTEM\\CurrentControlSet\\Services\\F2Kdrvload"
        );
        let n = registry_path_below_root(&wide("Machine\\System\\CurrentControlSet\\X"), &mut back)
            .unwrap();
        assert_eq!(
            std::string::String::from_utf16(&back[..n]).unwrap(),
            "Machine\\System\\CurrentControlSet\\X"
        );
    }

    /// The RegistryPath's components are never cut short: a long service name is kept whole
    /// (the registry's spelling read component by component), and a name past the room is
    /// refused rather than truncated.
    #[test]
    fn the_registry_path_keeps_long_components_whole() {
        let long = "S".repeat(100);
        let parts = [
            wide("REGISTRY"),
            wide("Machine"),
            wide("System"),
            wide("CurrentControlSet"),
            wide("Services"),
            wide(&long),
        ];
        let parts: std::vec::Vec<&[u16]> = parts.iter().map(|part| part.as_slice()).collect();
        let mut out = [0u16; 260];
        let length = registry_object_name(&parts, &mut out).unwrap();
        assert_eq!(
            std::string::String::from_utf16(&out[..length]).unwrap(),
            format!("\\REGISTRY\\MACHINE\\SYSTEM\\ControlSet001\\Services\\{long}")
        );
        let mut small = [0u16; 100];
        assert_eq!(registry_object_name(&parts, &mut small), None);
        // A hive root longer than the old 32-unit buffer is upper-cased whole.
        let root = "x".repeat(40);
        let mut length = 0;
        push_object_component(1, &wide(&root), &mut out, &mut length).unwrap();
        assert_eq!(
            std::string::String::from_utf16(&out[..length]).unwrap(),
            format!("\\{}", "X".repeat(40))
        );
    }
}
