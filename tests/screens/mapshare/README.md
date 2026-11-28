# mapshare

`mapshare.exe` checks that the views of one file share its pages, as Windows 2000's views share the file's one data control area.
It is a test program: `test_mapshare.py`, beside it, runs it.

## Usage

```text
mapshare
mapshare child
```

## Arguments

None for the test itself.
`child` runs the part the test starts in a second process.

## Output

It makes `\MAPSHARE.TMP`, 16 pages, page `n` filled with the letter `a` + `n`, and maps it through a named mapping, `F2KMapShare`.
Each check prints one line ending in `yes` (or `no`):

- `the file made, 16 pages written`;
- `the first view reads the file's pages`, through a `FILE_MAP_WRITE` view;
- `the second view sees the first's write` and `the first view sees the second's write`: two write views of the one mapping;
- `a second mapping of the file sees both writes`: a read view of a second, unnamed, mapping of the file;
- `a copy view's write stays its own`: a `FILE_MAP_COPY` view's write, which the other views do not see;
- `WriteFile shows in the views at once`: 16 bytes written to page 3 through the file's handle;
- `the child saw both writes: exit code 0`: the child opens `F2KMapShare` by name, checks the two writes, writes page 2 and ends with its view still mapped (exit code 1: no mapping, 2: no view, 3: a write not seen);
- `the child's write shows in the views` and `the child's end wrote its page to the file` (ReadFile);
- `the second view's unmap wrote its page` and `the first view's unmap wrote its page` (ReadFile, after each unmap);
- `a mapping made again sees the file`: every view and mapping gone, a new mapping's view;
- `the file deleted`.

The kernel's debug port says how many pages each write view's unmap wrote back: one of the 16 for the child's view at its process's end, then the second view's, then the first's.

## Exit code

0, or 1 when the file, the mapping or a view could not be made.
