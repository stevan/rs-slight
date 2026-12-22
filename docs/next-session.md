# What comes next

Where the work stands, what to build next, and what is already known about
each piece. `README.md` says what exists; `CLAUDE.md` says how to build and
test, and lists the mistakes already made.

**Next, in order.**

1. [Typed arrays](#typed-arrays): immutable, bytes first
2. [Process-owned handles](#process-owned-handles): closed when their
   process ends
3. [Networking](#networking): needs 1 and 2

**Deferred**

- [Browser work](#deferred-the-browser), until the language has settled
- [Other things left open](#other-things-left-open)

**Done**

- [What is built](#what-is-built), and where each part is described
- [Decisions already made](#decisions-already-made)

## Typed arrays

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

## Process-owned handles

A socket would be a handle into a host table, and leaks if its process
dies without closing it. The Erlang answer fits: the scheduler records
each process's handles and closes them when it reaps the process
(`proc/reap` in `lib/Process.slight`).

## Networking

**Built ahead of the rest: `net/fetch`.** A whole HTTP exchange as one
request, done by `ureq` on a file worker (`cli/src/net.rs`). It is a
shortcut past everything below, not a start on it: no sockets, no
handles, no bytes. What it leaves open:

- Bodies are UTF-8 text or an error, until there is a bytes type.
- It shares the four file workers. A pool of its own, or sockets polled
  with `mio`, is the fix if fetches are ever many or slow.
- A cancelled fetch keeps its thread until it ends or times out.
- Redirects and the time limit are decided in the host, which is over
  the line drawn below. Acceptable for a client; a server would not be.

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
- [Process-owned handles](#process-owned-handles).
- Waiting with a time limit. Built, though not as `proc/recv` with a
  timeout: `proc/after` sends a message later, and `proc/ask-within`
  gives up on a reply.
- Readiness polling. Files use worker threads because they cannot be
  polled; sockets can, and a thread per waiting connection would not
  scale. This is where `mio` goes in behind `io/submit`. It belongs in
  the `cli` package, to keep the core free of dependencies.

**Open, and the owner's to decide:**

- Pull or push. A process asks for data, which gives back-pressure for
  free; or data is delivered to its mailbox, as with Erlang's active
  sockets. Pull first was the suggestion; the event streams built for
  keys would support push later.

## Deferred: the browser

The owner has put browser work off to let the language settle. Do not pick
this up without asking.

- **Methods in the source tables.** `defs` maps a name to one span of
  text, and `sys/source`, `sys/edit-source`, `sys/users`, `code/reload`
  and the browser all rely on that. A generic function has a definition
  for each method. Today the browser says which classes a generic function
  has methods for, and cannot show or edit them.
- **Records in the UI components.** `cli/lib/Ui.slight` and `Edit.slight`
  keep their state in small dictionaries with fixed keys and dispatch by
  hand. They are the obvious first users of records: a record of five
  slots takes 6 cells where the dictionary takes 91.
- **A share of steps for the browser.** It calls `proc/run` without one, so
  a typed expression that loops still freezes it. With one, its keyboard
  process would keep getting turns, and a key could kill the evaluation.
  Drawing must stay with one process.
- Ask how editing in the browser has felt before building more on it.

## What is built

| | What | Described in |
|---|---|---|
| The core | The reader, resolver, machine, collector and one-shot continuations; `match` | [interpreter-design.md](interpreter-design.md) |
| Processes | The scheduler, addresses, monitors, timers, `proc/ask`, joining several, detached children, a share of steps for each turn | [scheduler-design.md](scheduler-design.md) |
| Records | Records with one parent, generic functions on up to four arguments, the next method, records in `match` | [records-design.md](records-design.md) |
| The browser | Namespaces, names, users and source; a transcript, an input line, an editor | [browser-design.md](browser-design.md) |
| Highlighting | A Sublime Text package | [its README](../editors/sublime/README.md) |

The language as a whole is in [language.md](language.md).

## Decisions already made

The design documents have the reasoning for most of these.

**Processes** (all confirmed by the owner)

- An address is a type of its own and is closed by the collector.
- `proc/recv` has no time limit; `proc/after` and `proc/ask-within` do
  that job.
- Anyone holding a timer's or a monitor's number may stop it.
- Monitors and timers are in the Rust half of the scheduler.
- `proc/ask` monitors the process it asks and raises `(error ended pid)`.
- A failing process prints its error when it is monitored but not joined.
  A supervisor would find that noisy.
- Monitoring a process that has already ended reports `no-process`, even
  to its parent, who could still join it for the real result.
- A parent that kills its child keeps no result for it: joining it
  afterwards raises `no-process`. Whoever was joining at the time, and any
  monitor, still hears `killed`.
- `proc/join-race` takes the winner's result.
- Preemption is a choice, made for each `proc/run` with a number of steps,
  and off without one.

**`match`**

- It is an operation of the machine's, and `^name` in a pattern is the
  value of a variable.
- `(recv (pattern body ...) ...)` drops a message that fits nothing. It
  reads the mailbox only. A form for an address is still open.
- No guards so far, and a name cannot appear twice in a pattern. This was
  counted: of 1,265 clauses in a64-slight and 117 here, 8 and 2 would have
  used a guard for something an `if` in the body cannot do.

**Records**

- Immutable records with multimethods, not objects with state, and single
  inheritance: the owner's choice.
- Not planned: more than one parent, methods for one particular value,
  `:before` and `:after`, a metaobject protocol.

## Other things left open

None of these is the next task, but each came up and was set aside:

- Adding, renaming and deleting definitions from the browser.
- Reclaiming code.
- A generational collector. Profiling showed it is not needed for message
  passing since the scheduler's hot path moved to Rust; a program with a
  lot of long-lived data would still want one.
- Tagged effects, so that a `try` does not add a hop to every `proc/send`.
  Half of what they need is there: a continuation of several segments,
  which preemption uses. `perform` would look further down for its
  handler, and `resume` and `ctl/trace` would have to take such a
  continuation, which they do not now.
- A way to say that a stretch of a process is not to be interrupted. The
  screen and its view (`tty/view`) are shared and mutable, so a process
  stopped between setting a view and drawing lets another draw in the
  wrong place. One process owning the screen, as the convention is, avoids
  it.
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
