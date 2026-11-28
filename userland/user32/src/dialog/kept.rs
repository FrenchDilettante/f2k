//! The process's dialogs, kept beside their extra bytes: each one's handle, its procedure's
//! address and form, and the font the dialog manager made for it, in a growing table
//! ([`crate::records`]). The window manager frees another thread's window before its destruction's
//! (queued) messages reach its procedure, so DefDlgProc's WM_DESTROY and WM_NCDESTROY find the
//! procedure and the font here, as Windows 2000's user32 finds them in its dialog structure. A
//! record goes at WM_NCDESTROY.

use crate::records::Table;

/// Each dialog's record: its window, its procedure, its flags (the procedure's form, bit 0;
/// the font's ownership, bit 1), its font.
static DIALOGS: Table<4> = Table::new();

/// The dialog `window`'s record set (made when it has none); false when the heap has no room.
pub fn keep(window: usize, proc: u32, ansi: bool, font: u32) -> bool {
    let flags = ansi as usize | ((font != 0) as usize) << 1;
    DIALOGS.with(|dialogs| dialogs.set([window, proc as usize, flags, font as usize]))
}

/// The dialog `window`'s procedure and form, as kept.
pub fn procedure(window: usize) -> Option<(u32, bool)> {
    let [_, proc, flags, _] = DIALOGS.with(|dialogs| dialogs.get(window))?;
    Some((proc as u32, flags & 1 != 0))
}

/// The dialog `window`'s procedure changed in its record.
pub fn set_procedure(window: usize, proc: u32, ansi: bool) {
    DIALOGS.with(|dialogs| {
        if let Some([_, _, flags, font]) = dialogs.get(window) {
            let flags = flags & !1 | ansi as usize;
            let _ = dialogs.set([window, proc as usize, flags, font]);
        }
    });
}

/// The dialog `window`'s record dropped: the font the dialog manager made for it, when it did.
pub fn forget(window: usize) -> Option<u32> {
    let [_, _, flags, font] = DIALOGS.with(|dialogs| dialogs.take(window))?;
    (flags & 2 != 0 && font != 0).then_some(font as u32)
}

/// How many dialogs the process keeps records for.
#[cfg(test)]
pub fn count() -> usize {
    DIALOGS.with(|dialogs| dialogs.len())
}
