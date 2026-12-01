# cursorshow

`cursorshow.exe` covers the screen with a pattern and shows the stock cursors on it one at a time, then one of its own, so win32k's software pointer can be looked at.
It is a test program: `test_cursorshow.py`, beside it, takes screenshots of it and types into it.

## Usage

```text
cursorshow
```

## Arguments

None.
Anything on the command line is ignored.

## Output

The window is a popup over the whole 640x480 screen, painted with colored stripes 5 pixels wide crossed by white lines every 3 pixels.
Its class has no cursor, so the default procedure's `WM_SETCURSOR` leaves the program's own.

Each key press takes the next step:

1. `ShowCursor(TRUE)`, the cursor put at (300, 200), and the arrow set there (`LoadCursorW`, `SetCursor`);
2. each other stock cursor set there in turn: the I-beam, the hourglass, the cross, the up arrow, the four-way and the four sizing arrows, the "no" sign, the hand, the arrow with an hourglass, the arrow with a question mark, the obsolete icon cursor;
3. the arrow again, and an orange rectangle drawn under it through a window DC;
4. the cursor moved to (420, 300);
5. a cursor of its own set there (`CreateCursor`, 32x32, its hotspot at its centre): a white-edged black square with a small square at its centre inverting the screen;
6. `ShowCursor(FALSE)`;
7. the window closed.

It prints `cursorshow: ready` once the pattern shows and its queue is idle, `ShowCursor(TRUE) = <count>` at the first step, `cursorshow: <IDC name> true` for each cursor set (`false` when `LoadCursorW` answers NULL), then `cursorshow: filled`, `cursorshow: moved`, `cursorshow: own true` (`false` when `CreateCursor` answers NULL) and `cursorshow: hidden <count>`.
Closing the window ends it with exit code 0; it ends with 1 if the window cannot be made.
