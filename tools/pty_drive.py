#!/usr/bin/env python3
"""Run a terminal program on a pseudo-terminal, press keys, and show the screen.

The Rust tests use Ratatui's in-memory screen. This drives the real thing:
raw mode, crossterm's key decoding, the alternate screen. Use it to check
that something works on an actual terminal, or to capture a screen for the
documentation.

    tools/pty_drive.py [--rows N] [--cols N] KEYS -- COMMAND ...

KEYS is a space-separated script. Each item is one of

    a name       up down left right enter tab esc backspace delete home end
                 pgup pgdn, or ctrl-X for any letter X
    wait:0.5     pause, in seconds
    type:TEXT    type TEXT, with _ standing for a space

For example, to open the browser, go down twice and quit:

    tools/pty_drive.py "down down ctrl-q" -- target/release/slight --browse

It prints the screen as it stood just before the program gave it back, and
then anything the program wrote afterwards.
"""
import fcntl, os, pty, re, select, struct, sys, termios, time

KEYS = {
    "up": b"\x1b[A", "down": b"\x1b[B", "right": b"\x1b[C", "left": b"\x1b[D",
    "enter": b"\r", "tab": b"\t", "esc": b"\x1b", "backspace": b"\x7f",
    "delete": b"\x1b[3~", "home": b"\x1b[H", "end": b"\x1b[F",
    "pgup": b"\x1b[5~", "pgdn": b"\x1b[6~",
}


def drive(argv, script, rows=30, cols=100, settle=0.5):
    """script is a list of (bytes, seconds to wait afterwards)."""
    pid, fd = pty.fork()
    if pid == 0:
        os.execvp(argv[0], argv)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
    out = b""

    def pump(seconds):
        nonlocal out
        end = time.time() + seconds
        while time.time() < end:
            ready, _, _ = select.select([fd], [], [], 0.05)
            if ready:
                try:
                    chunk = os.read(fd, 65536)
                except OSError:
                    return
                out += chunk
                if b"\x1b[6n" in chunk:  # "where is the cursor?" A terminal answers.
                    os.write(fd, b"\x1b[1;1R")

    pump(settle)
    for keys, wait in script:
        os.write(fd, keys)
        pump(wait)
    pump(settle)
    try:
        _, status = os.waitpid(pid, os.WNOHANG)
    except ChildProcessError:
        status = None
    if not status:
        try:
            os.kill(pid, 9)
        except ProcessLookupError:
            pass
    return out, status


def render(data, rows=30, cols=100):
    """Replay what was written. Gives (the screen before the alternate screen
    was left, the text written after that)."""
    screen = [[" "] * cols for _ in range(rows)]
    row = col = 0
    final = None
    text = data.decode("utf8", "replace")
    i = 0
    while i < len(text):
        ch = text[i]
        if ch == "\x1b":
            m = re.match(r"\x1b\[([0-9;?]*)([a-zA-Z])", text[i:])
            if m:
                arg, cmd = m.group(1), m.group(2)
                if cmd == "H":
                    parts = [int(p) if p else 1 for p in (arg.split(";") if arg else ["1", "1"])]
                    row, col = parts[0] - 1, (parts[1] - 1 if len(parts) > 1 else 0)
                elif cmd == "l" and arg == "?1049":
                    final = ["".join(line).rstrip() for line in screen]
                i += m.end()
                continue
            i += 1
            continue
        if ch in "\r\n":
            i += 1
            continue
        if 0 <= row < rows and 0 <= col < cols:
            screen[row][col] = ch
        col += 1
        i += 1
    after = text[text.rfind("\x1b[?1049l"):] if final else text
    return final, re.sub(r"\x1b\[[0-9;?]*[a-zA-Z]", "", after)


def parse(script):
    steps = []
    for item in script.split():
        if item.startswith("wait:"):
            steps.append((b"", float(item[5:])))
        elif item.startswith("type:"):
            steps.extend((c.encode(), 0.02) for c in item[5:].replace("_", " "))
        elif item.startswith("ctrl-") and len(item) == 6:
            steps.append((bytes([ord(item[5].lower()) - 96]), 0.2))
        elif item in KEYS:
            steps.append((KEYS[item], 0.1))
        else:
            sys.exit(f"unknown key: {item}")
    return steps


if __name__ == "__main__":
    args = sys.argv[1:]
    rows, cols = 30, 100
    while args and args[0] in ("--rows", "--cols"):
        value = int(args[1])
        rows, cols = (value, cols) if args[0] == "--rows" else (rows, value)
        args = args[2:]
    if "--" not in args or args.index("--") != 1:
        sys.exit(__doc__)
    out, status = drive(args[2:], parse(args[0]), rows, cols)
    screen, after = render(out, rows, cols)
    print("\n".join(screen) if screen else "(the program never gave the screen back)")
    if after.strip():
        print("--- written afterwards:")
        print(after.strip())
    print(f"--- exit status: {status}")
