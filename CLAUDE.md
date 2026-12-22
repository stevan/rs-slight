# Working on rs-slight

## Layout

- `src/`: the language, as a library with no dependencies.
- `lib/`: the standard library, the process library and the test library,
  in Slight. `Prelude.slight` and `Process.slight` are compiled into the
  library.
- `cli/`: the `slight` command. Adds the terminal (`ratatui-core`,
  `crossterm`, `ratatui-widgets`) and the Slight libraries built on it in
  `cli/lib/`: `Tty`, `Ui`, `Edit`, `Browser`. Adds `net/fetch` (`ureq`,
  the `net` feature, `cli/lib/Net.slight`).
- `docs/`: start with `next-session.md` if you are picking work up.
- `editors/sublime/`: a Sublime Text package that highlights `.slight`
  files. A new special form goes in its syntax and its syntax test too;
  its README says how to run the test.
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
- Take a list, a message or an event apart with `match`, and write a
  process's loop with `recv`. A clause is one machine step, so it is
  cheaper than `car` and `cadr` as well as clearer. `^name` in a pattern
  is the value of a variable.
- A request and its reply go through `proc/ask` and `proc/reply`, not a
  bare `proc/send` followed by `proc/recv`, which takes whatever message
  comes next.
- A child that will not be joined is detached: write its `fork` where the
  value is thrown away, or use `proc/detach`. Otherwise its parent holds
  its result for as long as the parent lives.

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
- `net/fetch` is tested against a server the test starts on 127.0.0.1
  (`cli/tests/net.rs`). No test may reach the network.
- Tests that use the temp directory must not depend on how long its path
  is. macOS paths are long, and one test failed there for that reason.
- A test run collecting before every step costs by its steps times what
  is live. A 5,000-item list in one made the suite take six minutes.
  Keep such programs small, and assert that something stays bounded by
  comparing a long run with a short one, not against a fixed number of
  cells: the libraries' own data moves that number.
- Something that must not grow gets a test that would catch it growing:
  see the `..._leave_nothing_behind` tests in `tests/library.rs`.

## Things that have gone wrong before

- **Do not run `git checkout -- .`, `git reset --hard` or `git clean`** to
  tidy up. A stray one nearly discarded uncommitted work.
- A process given a share of steps (`(proc/run thunk 4096)`) can be stopped
  between any two steps. A test or a program that takes `(proc/yield)` to
  mean "the child has finished" is wrong there; wait for a message.
- Arithmetic is binary: `(- a b c)` is an arity error.
- `(proc/self)` inside `(fork ...)` is the child. Bind the parent's pid
  first.
- A handler that swallows every effect breaks processes inside it. Pass on
  what you do not handle, as `err/try` does.
- A mass rename by script will also rename words in prose, test names and
  local function names. Check the diff.
- An empty list given to a widget as text is no text, not `"()"`.
- `let` and `define` are one word: a global at top level (and in a
  top-level `do`), a local anywhere else. A top-level `let` of a name the
  Prelude uses replaces it for the code that follows.
- The reader has no dotted pairs. `(cons 1 2)` makes one.
- An effect handled in `lib/Process.slight` costs about 110 machine steps
  and one handled in `src/sched.rs` about 3. Measure before putting
  something used for every message in the Slight loop.
- The ring benchmark varies by several percent from run to run. Compare
  two binaries by interleaving a dozen runs of each, or by machine steps
  (`--stats`), which do not vary.
- A benchmark's figures move when the example is rewritten, not only
  when the interpreter changes. Say which it was.

## What the owner cares about

- Memory first, then speed. Measure before claiming either.
- Anything that can pile up in a long-lived process is a bug, however
  small each piece is.
- Honest reports: say what was tested and how, and what was not.
- The owner knows Perl and JavaScript deeply, reads Rust, and prefers to
  understand things from first principles with a picture of the whole
  before the details.
