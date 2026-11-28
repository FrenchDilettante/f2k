# flushkept

`flushkept.exe` writes a file, flushes it, and keeps its handle open, so that a machine ended at that moment finds the file on the disk.
It is a test program: `tests/core/test_flush_kept.py` runs it.

## Usage

```text
flushkept
```

## Output

It writes `\FLUSHED.TMP`, 70,000 bytes in 1,000-byte writes, byte `n` being `n % 251 + 1`, calls `FlushFileBuffers`, and prints `FLUSHED.TMP written and flushed: yes` (or `no`).
It then sleeps for ever with the file's handle open: no cleanup, no close.

## Exit code

1 when the file could not be created or written; it never ends otherwise.
