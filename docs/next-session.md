# Next session: the tests column

This is a prompt for picking the work up. It says where things stand, what
to build next, and what to watch for.

## Where things stand

rs-slight is a small Lisp built around one-shot continuations, in Rust,
with a memory-tight cell heap. It began as a rebuild of the continuation
core of ts-slight and now does more than the original. Read these first:

- `README.md`: what exists, in brief.
- `docs/language.md`: the language. Its `; =>` examples are run by
  `tests/docs.rs`.
- `docs/interpreter-design.md`, `docs/scheduler-design.md`,
  `docs/browser-design.md`: how it works.
- `CLAUDE.md`: how to build, test and avoid the mistakes already made.

The most recent work is a documentation browser, `slight --browse`, written
in Slight. It has four of its five planned stages:

1. Namespaces for every global, aliases, private names, kept source text,
   introspection (`sys/*`). Done.
2. A read-only browser: namespaces, names, source. Done.
3. A third column of users, a transcript, an input line. Done.
4. The editor as a pane: edit a definition, reload it, save its file. Done.
5. **A tests column. Not started. This is the next piece of work.**

## What to build

The owner's words, from the discussion that started the browser:

> Eventually I would want this browser to be able to help with writing and
> managing unit tests as well. The idea I had was that the tests associated
> with a function would be a third browser column, and the browser would be
> able to run these tests.

And later, about the third pane, which then showed bare facts:

> I think this will be a good place to show the associated tests and/or
> examples where a function is used.

That pane now lists the definitions that use the chosen name. So the goal
is for it to show, for the chosen function, its tests and examples as well
as its users, and to let the browser run them.

### The proposal already on the table

The owner agreed in principle to this, but the details are not settled, so
confirm before building much:

- **Examples in a comment are tests.** The language guide already checks
  every `; => value` comment in its code blocks. The same convention
  inside the comment block above a definition would make documentation
  and tests one thing:

  ```
  ;; (list/take n lst) is the first n items.
  ;;
  ;;   (list/take 2 (list 1 2 3))   ; => (1 2)
  ;;   (list/take 0 (list 1 2 3))   ; => ()
  (defun list/take (n lst) ...)
  ```

- **The third column fills itself** from those, with a mark for pass or
  fail, and the browser runs them when the definition is accepted and on
  demand.
- **Hand-written tests** in `lib/Test.slight` style could be associated
  with a function by some convention, later.

### Questions to put to the owner first

1. Is the `; =>` convention inside doc comments the right first step, or
   do they want tests kept apart from documentation?
2. How should the third column show three kinds of thing (users, examples,
   tests)? One list with sections, or a way to switch what it shows?
3. Should tests run automatically when an edit is accepted?
4. Where do hand-written tests live, and how is one tied to a function?
   A naming convention, a file convention, or a `deftest` form?

### A sketch of how it could go

- A host function, perhaps `(sys/examples name)`, that reads the comment
  block above a definition and gives a list of `(expression expected)`
  pairs as strings. `Vm::definition` in `src/debug.rs` already finds the
  comment block; `tests/docs.rs` already has the `; =>` splitting logic,
  in Rust, to copy.
- Running one: evaluate the expression in a process of its own, as the
  input line does (`browser/evaluate`), and compare `(str/repr value)`
  with the expected text. An error is a failure with its message.
- In the browser: the third pane becomes a list of entries of different
  kinds. Each entry would be a small list such as `(user name)`,
  `(example expression expected outcome)`. `browser/enter` already acts on
  the selected entry; it would run an example where it now follows a user.
- Results arrive as messages, like evaluation results, so the browser
  never blocks.

### What would make it more than a toy

- Running every example in the system from one key, with a summary in the
  transcript.
- Adding an example from the input line: evaluate something, like the
  answer, and have it written into the comment as an example. That needs
  `sys/edit-source`, which exists.
- The Prelude's functions have no examples yet. Adding some would be the
  first real use, and would test the feature on itself.

## Things to know before changing anything

- **Run `cargo test --workspace` before and after.** 134 tests pass. The
  core tests take about 20 seconds because they run each program a second
  time collecting before every step.
- **Everything is in a namespace.** New functions go in one, and get a
  comment above them, which is their documentation. Internal ones use
  `defun-`.
- **The browser's tests queue their keys in advance** and read the final
  screen. Read "Testing it" in `docs/browser-design.md` before adding any;
  the first two harnesses written for it were wrong in instructive ways.
- **There is no preemption.** Code that loops without performing an effect
  freezes everything, the browser included. The owner knows, and chose to
  build on and see when it hurts. Running tests from the browser is a
  place it might.
- **Arithmetic takes two arguments.** `(- a b c)` is an arity error.
- **Code is permanent.** Every `code/eval`, `code/load` and `code/reload`
  leaks what it compiles. Running the same examples repeatedly through
  `code/load` will grow the heap; parse once and keep the data, or accept
  it and say so.

## Other things left open

None of these is the next task, but each came up and was set aside:

- Adding, renaming and deleting definitions from the browser.
- Preemption, at least for code run from the browser.
- Reclaiming code.
- A generational collector. Profiling showed it is not needed for message
  passing since the scheduler's hot path moved to Rust; a program with a
  lot of long-lived data would still want one.
- Tagged effects, so that a `try` does not add a hop to every `proc/send`.
- A WebAssembly build of the core, and a browser host for it.
- Porting ts-slight's remaining examples (the game of life, the window
  managers as a tiling workspace).
- The browser has never been used by a person at a real terminal. Ask the
  owner how it felt before building more on it.
