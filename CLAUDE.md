# Working on rs-slight

## Layout

- `src/`: the language, as a library with no dependencies.
- `lib/`: the standard library, the process library and the test library,
  in Slight. `Prelude.slight` and `Process.slight` are compiled into the
  library.
- `cli/`: the `slight` command. Adds the terminal (`ratatui-core`,
  `crossterm`, `ratatui-widgets`) and the Slight libraries built on it in
  `cli/lib/`: `Tty`, `Ui`, `Edit`, `Browser`.
- `docs/`: start with `next-session.md` if you are picking work up.
- `examples/`, `tests/`, `cli/tests/`, `tools/`.

## Commands

```
cargo build --release
cargo test --workspace          # all of it; about a minute
cargo clippy --all-targets --workspace
target/release/slight file.slight -- args
target/release/slight --browse file.slight
tools/pty_drive.py "down down ctrl-q" -- target/release/slight --browse
```

Keep clippy at zero warnings.

## Conventions

- Every global is in a namespace (`str/len`, `proc/send`). The Prelude
  aliases the common ones to short names. Process, string, dictionary and
  I/O functions have no short names.
- The comment directly above a definition is its documentation and is
  shown by the browser. Write one for anything public.
- `defun-` and `define-` for names that are internal to a library.
- A builtin needs a usage line and a description in the `builtins!` table
  (`src/builtins.rs`), or in its `add_builtin` call for a host function.
- State in Slight programs is a dictionary changed with `dict/with`, or
  the arguments of a loop. There is no mutation.
- UI components are a value, a function giving the next value for an
  event, and a function drawing it into a rectangle.

## Testing

- Core tests run each program twice, the second time collecting before
  every step, and require the same answer (`tests/common/mod.rs`).
- `tests/slight/*.slight` are written in Slight with `lib/Test.slight`.
- `tests/docs.rs` runs every `; => value` example in `docs/language.md`.
  If you change the language, the guide must change with it.
- Terminal code is tested on Ratatui's in-memory screen. Queue keys with
  `tty::events(&mut vm)` before running, read with `tty::test_screen`. Do
  not feed keys from a thread or sleep: see "Testing it" in
  `docs/browser-design.md`.
- Tests that use the temp directory must not depend on how long its path
  is. macOS paths are long, and one test failed there for that reason.

## Things that have gone wrong before

- **Do not run `git checkout -- .`, `git reset --hard` or `git clean`** to
  tidy up. A stray one nearly discarded uncommitted work.
- Arithmetic is binary: `(- a b c)` is an arity error.
- `(proc/self)` inside `(fork ...)` is the child. Bind the parent's pid
  first.
- A handler that swallows every effect breaks processes inside it. Pass on
  what you do not handle, as `err/try` does.
- `:name` inside a quoted list is still `(quote name)`. Write `'(fg red)`.
- A mass rename by script will also rename words in prose, test names and
  local function names. Check the diff.
- An empty list given to a widget as text is no text, not `"()"`.

## What the owner cares about

- Memory first, then speed. Measure before claiming either.
- Honest reports: say what was tested and how, and what was not.
- The owner knows Perl and JavaScript deeply, reads Rust, and prefers to
  understand things from first principles with a picture of the whole
  before the details.
