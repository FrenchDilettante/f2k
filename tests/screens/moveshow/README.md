# moveshow

`moveshow.exe` shows windows that are moved, sized, hidden, destroyed and minimized over the desktop and over another window, so what they leave behind can be looked at.
It is a test program: `test_moveshow.py`, beside it, takes a screenshot of it.

## Usage

```text
moveshow
```

## Arguments

None.
Anything on the command line is ignored.

## Output

Seven top-level windows, each made above the ones before:

- "Beneath": a caption and a fixed frame, its client area teal, at (40, 40), 280 by 200;
- "Moved": a caption, white, at (220, 140), 160 by 120, over Beneath and the desktop;
- "Sized": a caption, white, at (420, 40), 180 by 140;
- a bordered white popup at (60, 200), 120 by 100, over Beneath's bottom and the desktop;
- a bordered white popup at (200, 330), 120 by 80;
- "Minimized": a caption with a minimize box, white, at (480, 340), 120 by 100;
- a bordered maroon popup at (330, 120), 60 by 60, over Moved's top right.

Once they have painted and the queue is idle, the program moves Moved to (300, 200) with `MoveWindow`, moves and sizes Sized to (440, 60), 120 by 80, hides the first popup (`ShowWindow(SW_HIDE)`), destroys the second (`DestroyWindow`) and minimizes Minimized (`ShowWindow(SW_MINIMIZE)`); then it makes the maroon popup the foreground window.
Once the queue is idle again it prints `moveshow: ready`.
What the windows left shows the desktop's color or Beneath, its frame included, and the maroon popup is left as it was.
A `WM_CLOSE` (Alt+F4) ends it with exit code 0; it ends with 1 if a window cannot be made.
