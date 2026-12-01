# drawshow

`drawshow.exe` shows a window whose client area is drawn with user32's drawing helpers, so their drawing can be looked at.
It is a test program: `test_drawshow.py`, beside it, takes a screenshot of it.

## Usage

```text
drawshow [icons]
```

## Arguments

- `icons`: show the icons' sheet instead of the drawing helpers'.

Anything else on the command line is ignored.

## Output

The window has a caption with its system menu and a fixed frame, the title "Drawing Helpers", centred on the screen.
Its client area is 300 by 232 pixels, white, drawn in its `WM_PAINT` in the stock System font:

- `DrawStateW`'s texts: "Normal", "Disabled" (`DSS_DISABLED`, embossed), "Union" (`DSS_UNION`, dithered) and "Mono" (`DSS_MONO`, a red brush);
- a 16 by 16 monochrome X by `DST_BITMAP`, normal, disabled and dithered; "&Prefixed" and a disabled "D&isabled" by `DST_PREFIXTEXT`;
- `GrayStringW`'s "Grayed string", in the window text's color and in a red brush;
- `DrawCaption` of the window's own title: active with `DC_GRADIENT`, inactive, and `DC_INBUTTON`;
- `TabbedTextOutW`'s "Name", "Size" and "Date" at stops 80 and 160, and "a", "b" and "c" at the default stops;
- `DrawFrameControl`'s checked check box, checked radio button, up scroll arrow, push button and menu check mark, a diagonal `DrawEdge`, and a `DrawTextW` line cut with `DT_END_ELLIPSIS`.

With `icons`, the title is "Icons" and the client area shows user32's icons:

- the program's own 16 by 16 icon (`CreateIcon`, 32 bits, its top left corner transparent) by `DrawIconEx` with `DI_NORMAL`, `DI_MASK` and `DI_IMAGE`, stretched to 32 by 32, and over a yellow flicker-free brush;
- `DrawIcon` of the six stock icons, `IDI_APPLICATION` to `IDI_WINLOGO`;
- `DrawCaption` with `DC_ICON`, active with `DC_GRADIENT` and inactive: the window's small icon (`WM_SETICON`'s `IDI_APPLICATION`) and its title;
- `DrawStateW`'s `DST_ICON` of `IDI_APPLICATION`, normal and disabled.
- two `SS_ICON` statics: `IDI_HAND` by `STM_SETICON` (the static sized to it), and `IDI_QUESTION` by `STM_SETIMAGE` centred in a 48 by 48 `SS_CENTERIMAGE` one.

Its caption shows the window's small icon, as every caption with a system menu does.

It prints `drawshow: ready` once the window shows and its queue is idle.
Closing the window (Alt+F4) ends it with exit code 0; it ends with 1 if the window cannot be made.
