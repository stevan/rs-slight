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
  `docs/browser-design.md`, `docs/records-design.md`: how it works.
- `CLAUDE.md`: how to build, test and avoid the mistakes already made.

The work before last was a documentation browser, `slight --browse`,
written in Slight. It has four of its five planned stages:

1. Namespaces for every global, aliases, private names, kept source text,
   introspection (`sys/*`). Done.
2. A read-only browser: namespaces, names, source. Done.
3. A third column of users, a transcript, an input line. Done.
4. The editor as a pane: edit a definition, reload it, save its file. Done.
5. **A tests column. Not started. This is the next piece of work.**

The most recent work came from reading a64-slight, the compiler that
followed ts-slight, for what would carry over. It did not touch the
browser's plan. What it added, all of it in `README.md` and
`docs/language.md`:

- Children nobody joins no longer pile up in their parent: detached
  children, and a parent's kill keeps nothing.
- Addresses, `proc/ask`, monitors, timers, and `proc/join-race`,
  `proc/join-any` and `proc/join-all`.
- `match`, `recv` with patterns, and `^name`. The scheduler, the Prelude,
  the browser, the editor and the examples are written with them.
- A sweep that steps over code.

"Addresses, timers and monitors" below has what was decided along the way,
all of it since confirmed by the owner.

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

- **Run `cargo test --workspace` before and after.** 143 tests pass. The
  core tests take about 20 seconds because they run each program a second
  time collecting before every step.
- **Use what is there now.** `match` and `recv` for taking things apart,
  `proc/ask` for a request and its reply, `proc/after` for anything
  later, a monitor to hear that a process has ended. `CLAUDE.md` has the
  conventions. Results arriving as messages, as this document suggests
  for the tests column, is a `recv` with a clause for each.
- **Everything is in a namespace.** New functions go in one, and get a
  comment above them, which is their documentation. Internal ones use
  `defun-`.
- **The browser's tests queue their keys in advance** and read the final
  screen. Read "Testing it" in `docs/browser-design.md` before adding any;
  the first two harnesses written for it were wrong in instructive ways.
- **An evaluation can be watched and timed.** The browser forks one for
  each line typed and detaches it. A monitor would tell the browser when
  one dies, and `proc/after` could give one a time limit, though only
  between its effects.
- **There is no preemption.** Code that loops without performing an effect
  freezes everything, the browser included. The owner knows, and chose to
  build on and see when it hurts. Running tests from the browser is a
  place it might.
- **Arithmetic takes two arguments.** `(- a b c)` is an arity error.
- **Code is permanent.** Every `code/eval`, `code/load` and `code/reload`
  leaks what it compiles. Running the same examples repeatedly through
  `code/load` will grow the heap; parse once and keep the data, or accept
  it and say so.

## Three designs discussed and decided in outline

These came up at the end of the last session. None is started. The owner's
decisions are recorded with each; the rest is the reasoning behind them,
so that it does not have to be worked out again.

The tests column is still the next task. These are what follows it, and
preemption may be worth doing first if running tests from the browser
turns out to freeze it.

### Preemption

**Decided:** it should be a choice. A program picks whether its processes
are preempted, per `proc/run` or per scheduler. Not on by default without
being asked for, and not absent.

**Why it is cheap.** The machine's whole state between steps is in four
registers. A process stopped at a moment when it is returning a value
needs nothing new to describe it: what is left is its frames, resumed with
that value, which is what a continuation already is. So preempting is
doing what `(proc/yield)` does, after a budget of steps, at the next
return. The run loop in `src/machine.rs` already checks a counter every
4,096 steps for the interrupt flag; `sched_dispatch` in `src/sched.rs`
already has the yield path.

**Why it is safe.** No mutation and no shared state: a process cannot
observe being interrupted. Erlang preempts on the same grounds.

**The catch: nested handlers.** A process inside a `try`, or any
`ctl/handle`, runs in an inner segment, and a continuation is one segment.
Two ways to go:

- Preempt only when the process is directly under the scheduler (the top
  of `m` is the scheduler value). About 30 lines. But a process whose body
  is wrapped in a `try` is never preempted, and the browser evaluates
  typed code inside a `handle` (`browser/evaluate`), so this alone does
  not fix the freeze that most wants fixing.
- Multi-segment continuations: a continuation holds its frames plus the
  `m` entries stacked above the scheduler's. Perhaps 100 lines. This was
  the recommendation, because it is also the foundation for tagged
  effects, which would remove the extra hop a `try` adds to every
  `proc/send`.

Do not get round it by injecting a yield effect into the process. An inner
handler would receive it: a generator using `list` as its handler would be
handed a `(proc/yield)` it never asked for.

**Where it is not safe: host state.** The screen buffer and its view
(`tty/view`) are shared and mutable. A process preempted between setting a
view and drawing lets another draw in the wrong place. The convention that
one process owns the screen covers it, but with preemption it becomes a
rule that matters. A way to mark a stretch as not to be interrupted may be
wanted.

**What it would allow.** The browser's keyboard process would keep getting
turns during a runaway evaluation, so the browser could offer a key that
kills it. A server would stay fair under one busy connection.

**Open:** the size of the quantum (a few thousand steps was suggested),
and what the switch looks like: an argument to `proc/run`, or to
`sched/new`.

### Typed arrays

**Decided:** immutable arrays with whole-array operations first. Mutable
buffers later, possibly as a different datatype altogether.

**The model is Erlang's binaries, not JavaScript's typed arrays.** In a
language without mutation the useful thing is an immutable block of
numbers with cheap slices and operations that work on all of it at once.

**Storage follows strings.** Generalise the text arena in `src/heap.rs`:
a cell holding an offset and a length, the sole owner of its bytes,
compacted by the collector. A string is then a byte array with a UTF-8
guarantee, and `str/to-bytes` and its validating inverse are cheap.
One thing strings did not need: an array above a few kilobytes should be
allocated on its own and never moved, or every collection slides
megabytes.

**Three things make immutable arrays usable:**

- Slices that do not copy. A view cell that points at its parent array
  and holds a range. The parent stays alive through the reference, and
  compaction is unaffected because the view holds no offset of its own.
  It needs three fields (parent, start, length), so two cells.
- Whole-array operations as builtins: add, scale, sum, dot product,
  concatenate, search. A builtin cannot call a lambda, but it can loop
  over a million elements natively; this is where the speed comes from,
  in the numpy or APL manner.
- Field readers for binary data: "the 16-bit big-endian number at offset
  4", as JavaScript's `DataView` does.

**Which types, in order:** bytes, because networking and files need them;
then 64-bit floats and 32-bit integers.

**On mutability, for when it comes up again.** The collector would not
mind: array contents are not references, so changing them cannot break
the heap. The cost is in meaning. A mutable buffer sent in a message is
shared between two processes, and with preemption the sharing becomes
observable. Hence a separate, explicitly mutable type if one is wanted,
and not a flag on this one.

**Open:** namespaces and names (`bytes/`, `f64s/`, or one `arr/` with an
element type), and whether there is a literal syntax.

### Networking

**The line:** the interpreter moves bytes and waits on sockets; Slight
does everything that involves deciding. It is the line already drawn for
files, the terminal and the scheduler.

**In the host:**

- Sockets: listen, accept, connect, read, write, close, as requests
  through the completion queue (`src/io.rs`), so a process waiting on a
  socket parks like one waiting on a timer.
- Anything that is a byte-level algorithm: TLS, DNS, compression, and
  probably JSON. A character at a time in Slight costs around a hundred
  machine steps and a small string each.
- Reads that do the scanning: a line, exactly n bytes, up to n bytes.

**In Slight:**

- One process per connection: an accept loop that forks a handler. A
  parked process costs about 500 bytes.
- Protocols. HTTP request lines and headers are string splitting, which
  `str/` does at host speed.
- Routing, timeouts, retries, supervision, back-pressure.
- Distribution between machines, later. For plain data `str/repr` and
  `code/parse` are already a wire format.

**What has to exist first:**

- A bytes type. This is why typed arrays come before networking.
- Ownership of connections. A socket would be a handle into a host table,
  and leaks if its process dies without closing it. The Erlang answer
  fits: the scheduler records each process's handles and closes them when
  it reaps the process (`proc/reap` in `lib/Process.slight`).
- Waiting with a time limit. Built, though not as `proc/recv` with a
  timeout: `proc/after` sends a message later, and `proc/ask-within`
  gives up on a reply (Addresses, below).
- Readiness polling. Files use worker threads because they cannot be
  polled; sockets can, and a thread per waiting connection would not
  scale. This is where `mio` goes in behind `io/submit`. It belongs in
  the `cli` package, to keep the core free of dependencies.

**Open, and the owner's to decide:**

- Pull or push. A process asks for data, which gives back-pressure for
  free; or data is delivered to its mailbox, as with Erlang's active
  sockets. Pull first was the suggestion; the event streams built for
  keys would support push later.
- Whether a server is where the lack of preemption bites, and so whether
  preemption should come first.

### Addresses, timers and monitors

These came from a look at a64-slight, the compiler that followed
ts-slight, which had arrived at them by a long road (its D243, D277).

**Built:** addresses (`proc/address`, `proc/read`), timers (`proc/after`,
`proc/cancel`), monitors (`proc/monitor`, `proc/demonitor`), and on top
of them `proc/ask`, `proc/ask-within`, `proc/reply`, `proc/join-race`,
`proc/join-any` and `proc/join-all`.
`docs/scheduler-design.md` has how, and what each costs.

**Decided.** Each of these was first a choice made while building. The
owner confirmed them all on 21 December 2026, after merging the work:

- An address is a type of its own and is closed by the collector, where
  a64-slight's needed `disconnect`.
- `proc/recv` has no time limit.
- Anyone holding a timer's or a monitor's number may stop it.
- Monitors and timers are in the Rust half of the scheduler. The first
  design had both in the Slight loop; `scheduler-design.md` says why that
  changed. The Rust half now handles ten effects where it handled four.
- `proc/ask` is the safe one: it monitors the process it asks and raises
  `(error ended pid)`. a64-slight made the same choice.
- A failing process still prints its error when it is monitored but not
  joined. A supervisor would find that noisy.
- Monitoring a process that has already ended reports `no-process`, even
  to its parent, who could still join it for the real result. The
  join-several functions work round it by joining on that notice.
- A parent that kills its child keeps no result for it, so joining it
  afterwards raises `no-process`, not `killed`.
  Whoever was joining at the time, and any monitor, still hears `killed`.
- The join-several functions are `proc/join-race` and so on, not
  a64-slight's `join/race`, to stay in the `proc/` namespace. And
  `proc/join-race` takes the winner's result, where a64-slight's left it
  to be joined again.
- `match` is an operation of the machine's, so the machine does now see
  one piece of sugar.
- `^name` is how a pattern asks for the value of a variable.

**`match`** came from the same look at a64-slight, and is built:
`(match topic (pattern body ...) ...)`, in `docs/language.md`. The
scheduler's own effect dispatch in `lib/Process.slight` is written with
it. Left open:

- `(recv (pattern body ...) ...)` is a match on the next message that
  drops what fits nothing, as a64-slight's does. It reads the mailbox
  only; there is no such form for an address.
- `^name` in a pattern compares with a variable, which was added after
  the count below showed that half of what guards would be used for is
  that.
- No guards, and a name cannot appear twice in a pattern. How much
  guards would be used was counted, in a64-slight's examples and
  libraries, which are written with `match` and have none either, and
  in this repository once the Prelude, the browser and the editor were
  written with it:

  | | Clauses | Body opens with a test of a name the pattern bound | ...and its else repeats a later clause |
  |---|---|---|---|
  | a64-slight | 1,265 | 51 (4%) | 8 (0.6%) |
  | rs-slight | 117 | 7 (6%) | 2 |

  The last column is where a guard would do something an `if` in the
  body cannot: let the value fall through to a later clause. Half the
  51 tests are `eq?` or `==` against another value, which a pattern
  that could name an existing variable would cover without guards. The
  count misses code that was shaped to avoid wanting one. There are two
  such places here: `browser/loop`, where what a key means depends on
  who has the keys, is a `match` for the events that always mean one
  thing with a `cond` inside its last clause; and the ring example's
  actor tests whether it is the last in the ring between two patterns.
- The examples are written with `match` and `recv` where they choose
  by the shape of a message or an event. None of them wanted a guard:
  the ring's actor, which looked as if it would, is an `if` inside its
  ping clause.

**What would follow:**

- `io/sleep` still goes through the Slight loop each way. It could be
  made of a timer and an address, which might be cheaper; not measured.

### A sensible order

1. The tests column.
2. Preemption, as a choice, with multi-segment continuations.
3. Typed arrays: bytes first.
4. Process-owned handles.
5. Networking.

## Records and generic functions: what is done and what is next

The core is in (`src/records.rs`, `docs/records-design.md`): records with
one parent, generic functions that choose by up to four arguments, and
the next method. Everything is made by calling functions (`rec/define`,
`gen/define`, `gen/add`). The owner chose immutable records with
multimethods over objects with state, and single inheritance.

What was planned to follow, in this order:

1. **The three defining forms** (`defrecord`, `defgeneric`, `defmethod`)
   in the resolver, as `fork` is: each a rewriting into the calls that
   exist. The comment above a `defgeneric` is the documentation. A
   method's first parameter, the next methods, wants hiding behind a
   `next` form.
2. **Methods in the source tables and the browser.** `defs` maps a name
   to one span of text, and `sys/source`, `sys/edit-source`, `sys/users`,
   `code/reload` and the browser all rely on that. A generic function has
   a definition for each method. This is the larger piece.
3. **Records in `match`**, which is small because a record's values are
   a list.

Not planned: more than one parent, methods for one particular value,
`:before` and `:after`, a metaobject protocol. The design document says
why for each.

The UI components (`cli/lib/Ui.slight`, `Edit.slight`) keep their state
in small dictionaries with fixed keys and dispatch by hand. They are the
obvious first users: a record is a fifteenth of the memory.

## Other things left open

None of these is the next task, but each came up and was set aside:

- Adding, renaming and deleting definitions from the browser.
- Reclaiming code.
- A generational collector. Profiling showed it is not needed for message
  passing since the scheduler's hot path moved to Rust; a program with a
  lot of long-lived data would still want one.
- Tagged effects, so that a `try` does not add a hop to every `proc/send`.
- A WebAssembly build of the core, and a browser host for it.
- Porting ts-slight's remaining examples (the game of life, the window
  managers as a tiling workspace).
- Small strings stored inside their cell; a one-character string costs 14
  bytes.
- From a64-slight, looked at and not taken up:
  - A virtual clock: when nothing can run, jump to the next timer and do
    not wait. Timer tests wait real milliseconds now. Timers are in the
    host, so this is small.
  - Its benchmark programs (`thread-ring`, `fan-in`, `spawn`,
    `idle-memory`, `tak`, `nqueens`, `deriv`, `binary-trees`). There is
    only `ring` and `fib` here to measure against.
  - How its devices are read: the owner of a file or a socket asks for
    the next piece, in a mode it sets (lines, a count of bytes, chunks,
    JSON values). That is the "pull first" suggested under Networking,
    arrived at by experience.
  - The security review in its `docs/`, as a list of what a server
    written here would have to get right: time limits, descriptor limits,
    line breaks injected into HTTP headers, parsing that is quadratic in
    a slow header.
  - Its array builtins, as a ready list of names for typed arrays.
- `io/sleep` still makes a trip through the Slight loop each way. Made
  of a timer and an address it might be cheaper; not measured.

The owner has used the browser at each stage, and was about to try the
editor as the last session ended. Ask how editing felt before building
more on it.
