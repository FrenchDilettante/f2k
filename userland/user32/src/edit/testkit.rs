//! What the edit's host tests share: an edit's state made without a window, its text read back,
//! the local blocks held.

use rtl::testing::wide;

use super::change::set_text;
use super::load;
use super::text::with_text;
use super::wndproc::create;

/// The text of the edit `window`, as its state holds it.
pub(super) fn text_of(window: usize) -> std::string::String {
    let s = load(window).unwrap();
    std::string::String::from_utf16(&with_text(&s, |text| text.to_vec()).unwrap()).unwrap()
}

/// An edit's state with no window behind it (its messages' window services fail, which the
/// text's handling does not need): made, then `text` set.
pub(super) fn edit_with(window: usize, text: &str) {
    assert!(create(window));
    assert!(set_text(window, &wide(text)));
}

/// The local blocks the calling thread holds: fixed, then movable.
pub(super) fn locals_held() -> (usize, usize) {
    crate::imports::host::LOCALS.with(|locals| {
        let locals = locals.borrow();
        (
            locals.fixed.len(),
            locals
                .movable
                .iter()
                .filter(|block| block.is_some())
                .count(),
        )
    })
}
