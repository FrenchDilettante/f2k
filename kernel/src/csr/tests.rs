use rtl::console::Api;

use super::*;

/// A call's writes into its caller's guard page are staged in one run: a piece that follows
/// the last is taken, one elsewhere or past the room is not, and nothing is taken while
/// another thread's bytes wait to be copied out.
#[test]
fn staged_writes_make_one_run() {
    let mut staged = Box::new(Staged::new());
    assert!(staged.stage(0x1000, b"abc"));
    assert!(staged.stage(0x1003, b"de"));
    assert!(!staged.stage(0x2000, b"x"), "not following");
    assert_eq!(
        (staged.address, &staged.bytes[..staged.length]),
        (0x1000, &b"abcde"[..])
    );
    assert!(!staged.stage(0x1005, &[0; STAGED_BYTES]), "past the room");
    staged.owner = Some(crate::sched::thread::ThreadId(0));
    assert!(!staged.stage(0x1005, b"f"), "another thread's bytes wait");
}

/// The host's user memory refuses every transfer (the gate is the target's): a message the
/// caller cannot name fails before the server is asked.
#[test]
fn the_message_must_be_readable_and_its_data_whole_dwords() {
    let mut handles = Handles::standard();
    let mut console = Console::new();
    let mut input_wait_handle = None;
    let mut call = |handles: &mut Handles, length| {
        client_call_server(
            &mut console,
            handles,
            &mut Dual {
                input_wait_handle: &mut input_wait_handle,
                guard: None,
                caller: None,
                program: crate::process::ProcessName::new(b"fixture"),
            },
            UserAddr(0x40_0000),
            UserAddr(0),
            Api::CloseHandle.into(),
            length,
        )
    };
    assert_eq!(call(&mut handles, 4), Err(STATUS_ACCESS_VIOLATION));
    assert_eq!(handles, Handles::standard(), "nothing served");
    assert_eq!(call(&mut handles, 6), Err(STATUS_INVALID_PARAMETER));
    assert_eq!(
        call(&mut handles, 4 * DATA_WORDS as u32 + 4),
        Err(STATUS_INVALID_PARAMETER)
    );
}

/// The process parameters' standard handles are the ones the console server opens a process
/// with.
#[test]
fn the_parameters_name_the_servers_standard_handles() {
    use crate::user::params::{STD_ERROR, STD_INPUT, STD_OUTPUT};
    assert_eq!(
        [STD_INPUT, STD_OUTPUT, STD_ERROR],
        rtl::console::STANDARD_HANDLES
    );
}

/// The transport-independent seam: a submitted key event record is appended to the input
/// buffer exactly as the input APIs serve it, and a Ctrl+C keydown the input mode holds
/// back takes no slot and raises the control event.
#[test]
fn a_submitted_key_event_lands_in_the_input_buffer() {
    use rtl::console::input::{Append, KeyEventRecord};

    let mut console = Console::new();
    let record = KeyEventRecord {
        key_down: 1,
        repeat_count: 1,
        virtual_key_code: 0x41, // 'A'
        virtual_scan_code: 0x1E,
        char: u16::from(b'a'),
        control_key_state: 0,
    };
    let (outcome, raised) = submit_key_event(&mut console, record);
    assert_eq!(outcome, Append::Stored);
    assert_eq!(raised, None);
    assert_eq!(console.input.count(), 1);
    assert_eq!(console.input.get(0).map(|r| r.key), Some(record));

    // The key's keyup is kept as its own record.
    let up = KeyEventRecord {
        key_down: 0,
        ..record
    };
    let (outcome, raised) = submit_key_event(&mut console, up);
    assert_eq!(outcome, Append::Stored);
    assert_eq!(raised, None);
    assert_eq!(console.input.count(), 2);

    // Ctrl+C's keydown: filtered out of the buffer, raises CTRL_C_EVENT.
    let ctrl_c = KeyEventRecord {
        key_down: 1,
        repeat_count: 1,
        virtual_key_code: 0x43, // 'C'
        virtual_scan_code: 0x2E,
        char: 0x03,
        control_key_state: 0x0008, // LEFT_CTRL_PRESSED
    };
    let (outcome, raised) = submit_key_event(&mut console, ctrl_c);
    assert_eq!(outcome, Append::Filtered);
    assert_eq!(raised, Some(rtl::console::CTRL_C_EVENT));
    assert_eq!(console.input.count(), 2, "the control key took no slot");
}

use crate::hw::vga::fakes::screen as text_screen;

/// The takeover shows what a fresh console's window holds without looking at it: the screen
/// cleared, then the window's cells and its cursor, over whatever the screen held; and a fresh
/// console holds no change for the first call's look to copy.
#[test]
fn the_boot_shows_a_fresh_console() {
    let mut console = Console::new();
    let screen = &mut console.screen;
    let mut drawn = text_screen(0x4E41);
    drawn.clear(DEFAULT_ATTRIBUTE);
    for (row, cells) in screen.window_rows().enumerate() {
        drawn.put_row(row, cells);
    }
    let (row, column) = screen.window_cursor().expect("the cursor is in the window");
    drawn.set_cursor(row, column);
    let mut shown = text_screen(0x4E41);
    take_screen(&mut shown);
    let (drawn, shown) = (drawn.parts(), shown.parts());
    assert!(drawn.0 .0 == shown.0 .0, "the same cells");
    assert_eq!(drawn.1 .0, shown.1 .0, "the same cursor");
    assert_eq!(screen.take_damage(), None);
}

/// After a call, the text screen gets the rows the screen buffer changed and its cursor;
/// nothing at all when nothing changed.
#[test]
fn the_text_screen_gets_the_changed_rows_and_the_cursor() {
    use rtl::console::screen::{Cell, HEIGHT, WIDTH};

    use crate::hw::vga::{COLUMNS, ROWS};
    let mut vga = text_screen(0);
    let mut screen = ScreenBuffer::new();
    screen.take_damage();
    present(&mut screen, &mut vga);
    let (memory, ports) = vga.parts();
    assert!(
        memory.0.iter().all(|&word| word == 0) && ports.0.is_empty(),
        "nothing changed"
    );
    screen.set_cursor(2, 0);
    screen.write_bytes(b"ok");
    present(&mut screen, &mut vga);
    let (memory, ports) = vga.parts();
    let row = |row: usize| &memory.0[row * COLUMNS..row * COLUMNS + WIDTH.min(COLUMNS)];
    assert_eq!(row(2)[..3], [0x076F, 0x076B, 0x0720]);
    assert!(
        row(0)
            .iter()
            .chain(row(HEIGHT.min(ROWS) - 1))
            .all(|&word| word == 0),
        "only row 2"
    );
    let location = 2 * COLUMNS as u16 + 2;
    assert_eq!(
        ports.0,
        [
            (0x3D4, 0x0E),
            (0x3D5, (location >> 8) as u8),
            (0x3D4, 0x0F),
            (0x3D5, location as u8)
        ]
    );
    assert_eq!(
        screen.cell(2, 0),
        Cell {
            character: b'o',
            attribute: 0x07
        }
    );
}
