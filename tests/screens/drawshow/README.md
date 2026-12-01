# drawshow

`drawshow.exe` shows a window whose client area is drawn with user32's drawing helpers, so their drawing can be looked at.
It is a test program: `test_drawshow.py`, beside it, takes a screenshot of it.

## Usage

```text
drawshow
```

## Arguments

None.
Anything on the command line is ignored.

## Output

The window has a caption with its system menu and a fixed frame, the title "Drawing Helpers", centred on the screen.
Its client area is 300 by 232 pixels, white, drawn in its `WM_PAINT` in the stock System font:

- `DrawStateW`'s texts: "Normal", "Disabled" (`DSS_DISABLED`, embossed), "Union" (`DSS_UNION`, dithered) and "Mono" (`DSS_MONO`, a red brush);
- a 16 by 16 monochrome X by `DST_BITMAP`, normal, disabled and dithered; "&Prefixed" and a disabled "D&isabled" by `DST_PREFIXTEXT`;
- `GrayStringW`'s "Grayed string", in the window text's color and in a red brush;
- `DrawCaption` of the window's own title: active with `DC_GRADIENT`, inactive, and `DC_INBUTTON`;
- `TabbedTextOutW`'s "Name", "Size" and "Date" at stops 80 and 160, and "a", "b" and "c" at the default stops;
- `DrawFrameControl`'s checked check box, checked radio button, up scroll arrow, push button and menu check mark, a diagonal `DrawEdge`, and a `DrawTextW` line cut with `DT_END_ELLIPSIS`.

It prints `drawshow: ready` once the window shows and its queue is idle.
Closing the window (Alt+F4) ends it with exit code 0; it ends with 1 if the window cannot be made.
