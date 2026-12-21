# Browser design

`slight --browse` is a documentation browser in the Smalltalk manner that
has grown an input line, a transcript and an editor. This document explains
how it is put together. For how to use it, see
[language.md](language.md#looking-around).

It is written in Slight, in `cli/lib/Browser.slight`, on three smaller
libraries and a handful of host functions. Nothing in the interpreter
knows it exists.

## The picture

```
 ┌Namespaces┐┌Names─────┐┌Used by────────────┐     upper panes: list widgets
 └──────────┘└──────────┘└───────────────────┘
 ┌name: what it is, where it is defined──────┐     Source: a paragraph widget,
 │ ;; comment                                │     or the editor component
 │ (defun ...)                               │
 └───────────────────────────────────────────┘
 ┌Transcript─────────────────────────────────┐     ui/log
 └───────────────────────────────────────────┘
 > input line                                      ui/line
 hint line
```

| Layer | File | What it gives |
|---|---|---|
| The browser | `cli/lib/Browser.slight` | `browser/run` |
| An editor component | `cli/lib/Edit.slight` | `edit/new`, `edit/key`, `edit/draw` ... |
| Small components | `cli/lib/Ui.slight` | `ui/line-*`, `ui/log-*`, `ui/frame`, `ui/within` |
| The terminal | `cli/lib/Tty.slight`, `cli/src/tty.rs`, `cli/src/widgets.rs` | `tty/*` |
| The running system | `src/builtins.rs`, `src/debug.rs` | `sys/*`, `code/*` |
| Processes | `lib/Process.slight`, `src/sched.rs` | `proc/*`, `io/*` |

## Components are values

Every piece of the screen follows one pattern: a value, a function that
gives the next value for an event, and a function that draws it into a
rectangle.

```
(edit/new text)              -> ed
(edit/key ed event rows)     -> ed'      the same ed if the key meant nothing
(edit/draw ed rect focused gutter)
```

Nothing holds state of its own, and nothing is mutated. The browser's whole
state is one dictionary, and each event produces the next one with
`dict/with`:

| Key | |
|---|---|
| `index` | the namespaces and their names: a list of `(namespace . names)` |
| `ns`, `name`, `user` | what is chosen in each upper pane |
| `scroll` | how far the source is scrolled |
| `focus` | 0 namespaces, 1 names, 2 used by, 3 source, 4 the input line |
| `back` | where enter was pressed from, for backspace |
| `size` | `(cols rows)` |
| `line`, `history`, `recall` | the input line and earlier lines |
| `log` | the transcript |
| `workers` | pids of evaluations still running |
| `editing` | the editor on the chosen definition, or `()` |

Drawing recomputes everything from that dictionary each time. The host
keeps a buffer of what is on screen and writes only the cells that differ,
so redrawing the whole thing is cheap where it matters.

## Processes

The browser is process 1 of its own `proc/run`. It only ever waits in
`proc/recv`; everything that can block is done by another process, which
sends it a message.

```
 keyboard process   (tty/read) forever        -> (key ...) and (resize ...)
 output process     (tty/await-output)        -> (out)
 one per evaluation (code/load ...)           -> (result pid outcome)
```

That is why the browser stays alive while an expression typed at the input
line runs, or never finishes. It is also why a loop that never performs an
effect freezes it: scheduling is cooperative, and there is no preemption.

Two exceptions run in the browser's own process, because they are quick:
accepting an edit (`sys/edit-source`, `code/reload`), and saving the file
afterwards. Saving does wait on the disk; keys pressed meanwhile queue up.

## Where the information comes from

The browser asks the running system; it reads no files of its own.

| | |
|---|---|
| `(sys/globals)` | every defined name |
| `(sys/alias name)`, `(sys/private? name)` | how to label it |
| `(sys/source name)` | file and line, for the title |
| `(sys/source-text name)` | the definition and its comment, exactly as written |
| `(sys/doc name)` | usage and description, for a builtin |
| `(sys/users name)` | the Used by pane |

Behind those, the interpreter keeps:

- **The text of every source it has loaded** that defines anything, and
  for each global the byte span of its definition (`Vm::files`,
  `Vm::defs`). The comment directly above a definition is its
  documentation; that is found when asked for, not stored.
- **A usage line and a description for every builtin**, in the `builtins!`
  table in `src/builtins.rs` and in each `Vm::add_builtin` call.
- **Which names are aliases and which are private** (`Vm::aliases`,
  `Vm::private`).

`sys/users` reads text, not code: it tokenises each definition's source,
skipping strings and comments, and counts a word as a use if it would
resolve to the same global slot. So an alias counts, and so does a local
variable that happens to share the name.

## Namespaces

A namespace is only a naming convention: the part of a name before its
first slash. The browser groups `(sys/globals)`, which is sorted, by that
prefix. Names with no slash go under `(top)`, which is mostly the short
names the Prelude makes with `alias`.

An alias shares its target's slot in the global table. That is what makes
editing safe: redefine `list/map` and `map` follows, because there is
nothing to follow.

## Evaluating

A line typed at the bottom is given to a new process, which calls
`(code/load "(typed)" text)` inside a handler:

- a value comes back as `(ok text)`;
- an error as `(error text trace)`, the trace taken from the continuation
  with `ctl/trace`;
- any other effect is passed outward, so the code can send, receive and
  sleep like any process.

`code/load` evaluates the first form of a string as a top-level form and
records the string as the source of whatever it defines. That is why a
function typed at the input line can then be browsed and edited.

Printed output takes a different route from results. `io/print` does not
write on an open screen; the host keeps its lines, and `tty/take-output`
hands them over. The browser takes them when told something was printed,
and also just before showing a result, so that what an expression printed
always appears above what it gave.

## Editing

Enter on the Source pane puts an `edit/` component there, holding
`(sys/source-text name)`. Ctrl-s accepts:

1. `(sys/edit-source name text)` checks that the text is one definition
   of the same name, with nothing after it but comments, then splices it
   over the old definition and comment in the remembered file text.
   Definitions further down the file have their spans moved, and so do the
   line numbers recorded for their code, so traces stay right.
2. `(code/reload name)` evaluates the definition again from that text.
   Because calls go through the global table, every caller uses the new
   definition from its next call.
3. The file is written back with `io/spew`, if `(sys/source-file name)`
   gives a path: the definition was read from a file on disk. Built-in
   libraries and typed-in definitions were not, and are changed only in
   the running system.

If step 1 or 2 fails, nothing is changed and the editor stays open. Text
can pass step 1 and fail step 2: `(define x (car 5))` reads, and defines
the right name. By then the remembered text has been changed, though the
definition running has not, so `(sys/undo-edit name)` puts the old text
back, with the spans and line numbers that moved. Without that the Source
pane showed the text that failed, and the next edit accepted anywhere in
the file wrote it to disk.

Three mistakes were made here, and each has a test now:

- The file was written if a file of its name could be read. `Prelude` is
  the name of a library built into the program; with a file called
  `Prelude` in the working directory, accepting an edit to `list/append`
  wrote the library's source over it. Where a definition came from is a
  fact the machine keeps (`Vm::eval_file` against `Vm::eval_named`), not
  something to guess from the name.
- Text after the definition went into the file without ever being read.
- A failed write was reported as "is not a file", whatever the reason.
  The error is shown now.

The old code is never reclaimed: code is permanent in this interpreter.

## Testing it

`cli/tests/browser.rs` runs the browser on Ratatui's in-memory screen.

- **Keys are queued before the browser starts**, through
  `tty::events(&mut vm)`, and the screen is read afterwards with
  `tty::test_screen`. Nothing waits on the clock.
- **The last frame is captured** by sending an ignored key (f12) and then
  ctrl-q, and by loading a copy of the browser in which `tty/with` does not
  close the screen.
- **`to_name("list/map")`** asks the browser's own index where a name is
  and returns the keys that select it. Do not count rows on the screen.
- **A session that must wait** (for a file write, a sleeping process) ends
  itself: its last typed line is `QUIT_SOON`, which sleeps and then sends
  the browser the quit key as a message. Queuing ctrl-q instead would let
  it overtake the result.

`tools/pty_drive.py` runs the real program on a pseudo-terminal and prints
the screen, for checking raw mode and key decoding and for capturing
pictures for the documentation.

## Limits

- No tests column yet; see [next-session.md](next-session.md).
- A definition cannot be added, renamed or deleted from the browser.
- The file on disk is overwritten with the browser's copy; changes made to
  it elsewhere meanwhile are lost.
- The transcript shows its last few lines and does not scroll.
- The input line takes one form.
- No undo in the editor; ctrl-q while editing discards without asking.
- `(top)` holds about a hundred short names, with a program's own
  unprefixed functions mixed among them.
- A long title is cut at the pane's width.
