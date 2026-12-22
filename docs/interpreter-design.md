# Interpreter design

The interpreter is a small register machine that walks resolved code, with
all of its state in one array of fixed-size cells. This document explains
how the pieces fit, from the bottom up.

For the language itself see [language.md](language.md); for processes see
[scheduler-design.md](scheduler-design.md); for the browser built on all of
it see [browser-design.md](browser-design.md).

## The picture

```
 text ──reader──▶ data ──resolver──▶ code ──machine──▶ value
                                              │
            ┌─────────────────────────────────┴────────────┐
            │ registers:  c  e  k  m                       │
            └──────┬───────────────────────────────────────┘
                   │ every reference is a cell index
   ┌───────────────▼──────────────┐   ┌──────────────┐  ┌─────────────┐
   │ cell heap: 2 words + 1 byte  │   │ text arena   │  │ global table│
   │ pairs, envs, closures,       │   │ string bytes │  │ the mutable │
   │ frames, code, floats, dicts  │   │              │  │ root        │
   └──────────────────────────────┘   └──────────────┘  └─────────────┘
```

| File | What it holds |
|---|---|
| `src/word.rs` | the tagged 32-bit value |
| `src/heap.rs` | cells, the free list, the text arena, the collector |
| `src/reader.rs` | text to data |
| `src/resolver.rs` | data to code |
| `src/machine.rs` | the evaluator and the control primitives |
| `src/builtins.rs` | primitives |
| `src/debug.rs` | source positions, stack traces, the profiler |
| `src/io.rs` | the completion queue |
| `src/sched.rs` | the scheduler's hot path |

The library at the repository root is all of the above and has no
dependencies. `cli/` is the `slight` command, which adds the terminal.

## Goals

The design was chosen to keep memory small, at some cost in speed if need
be, and to make continuations cheap enough to build everything else on.
Most decisions below follow from one of those two.

## Layer 1: a value is one word

Every value is a 32-bit word, tagged in its low bits.

```
...............................1   small integer, 31 bits, signed
..............................00   reference: the index of a heap cell
pppppppppppppppppppppppppp ssss 10   immediate: 4-bit subtag, 26-bit payload
```

Immediates are `()`, the booleans, symbols, builtins and schedulers. Three
more appear only inside code: a local variable position, a global slot and
a special-form opcode. One is internal: `UNBOUND`, a marker that is never a
user value.

A reference is an index, not an address. That is what lets the whole heap
be one array, keeps a reference at four bytes on a 64-bit machine, and
makes the design portable to anything that can hold an array of integers.

## Layer 2: the heap is one array of cells

A cell is two words, with one byte of metadata in a parallel array holding
its kind and two collector bits. A pair costs nine bytes.

Everything is built from cells:

| Kind | First word | Second word |
|---|---|---|
| pair | first | rest |
| closure | code | captured environment |
| continuation | frames | handler |
| float | low half | high half |
| string | offset in the text arena | length in bytes |
| dictionary node | value | children |
| address | slot in its scheduler's table | the scheduler's serial |
| record | the version of its class | its values, a list |
| frame | a field | the next cell of the frame |

An environment is a chain of pairs, and so is code.

One size of cell means allocation is popping a free list and there is no
fragmentation, ever. Things that need more than two fields, such as frames,
are short chains of cells.

Two things sit beside the cell array.

**The text arena.** Strings are the one variable-size value. Their bytes
live in a separate buffer; each entry is a four-byte header (the index of
the owning cell) followed by UTF-8. A string cell is the only thing that
points at its bytes, so the collector can slide live text to the front of
the arena and fix up exactly one cell per string.

**The global table.** A plain array of words, indexed by slot number. It is
the only thing a program can overwrite.

## Layer 3: the resolver removes names

The reader produces ordinary data. Before any of it runs, the resolver
rewrites it into code:

- A local variable becomes `VAR(n)`: skip n environment cells.
- Any other name becomes `GLOBAL(i)`: a slot in the global table.
- A special form becomes a list headed by an opcode.

There are eight opcodes: `QUOTE`, `IF`, `LAMBDA`, `DO`, `LET`, `DEFINE`,
`MATCH`, `IN`.
Everything else in the language is rewritten into those:

| Written | Becomes |
|---|---|
| `(when c body ...)` | `(IF c (DO body ...) ())` |
| `(cond (test body ...) ...)` | nested `IF`s |
| `(case x (v body ...) ...)` | `LET` the subject, then `IF`s on `(eq? subject v)` |
| `(and a b)`, `(or a b)` | `LET a`, then `IF` on it |
| `(fork body ...)` | `(proc/spawn (LAMBDA ...))` |
| `(match x (pattern body ...) ...)` | `LET` the subject, then a `MATCH` for each clause |
| `(recv (pattern body ...) ...)` | that, on `(proc/recv)`, inside a `LAMBDA` that calls itself to take the next message after one nothing fits |
| `(defun- ...)`, `(define- ...)` | as `defun` and `define`; the name is noted as private |
| `(alias new old)` | no code: `new` is made to resolve to `old`'s slot |
| `(defun f ...)` inside a body | `LET` of a named `LAMBDA` |
| `(defun f ...) (defun g ...)` inside a body | `(LET F (LET (IN 1 G) ...))`, and `g` inside `f` is `(IN depth G)`: see below |
| `(let x v)`, `(define x v)` at top level | `(DEFINE slot v)` |
| `(do a (let x v) b c)` | `(DO a (LET v (DO b c)))` |

The last row is the important one. `let` is not an assignment: it wraps the
rest of the sequence, which is evaluated in an environment one cell longer.
`define` inside a body is the same word, and `let` at top level is
`define`.

**Local functions that call each other.** An environment is never added
to, so a function cannot capture one defined after it. Local functions
written one after another get round that without it. All of them close
over one environment, E: the one where the first is defined. Inside `f`,
then, `g` is simply "the closure of `g`'s `LAMBDA` over E", and E is the
tail of whatever environment `f`'s code is running in, a known number of
cells down. The resolver writes a reference to `g` there as
`(IN depth G)`, where `G` is the `LAMBDA` node itself and `depth` is how
many names have been bound since the group began: `f`'s own slot, its
parameters, and anything bound inside it down to the reference. The
machine drops that many cells from the environment and makes the closure.
Each reference makes a new closure, one cell, which is equal in every way
that can be observed to the one bound to `g` after the group.

After the group each function is an ordinary variable. The first is bound
to its `LAMBDA`, evaluated in E. The second is bound with E one cell down
by then, so its value is `(IN 1 G)`, the third's `(IN 2 H)`. A function
refers to itself through its self slot, as any named lambda does, and one
local function on its own is compiled exactly as before.

The nodes are allocated first, with empty bodies, so that every body can
hold the others' nodes; each body is written into its node when it has
been resolved. That is the one place code is written after it is
allocated, and it is finished before any of it can run.

**Names bound later.** While a body is resolved, the names its `let`,
`define` and local `defun` forms bind are kept. A name that is not a local
where it is used, is one of those, and is not a global with a value at
that moment, is an error: it could only become a global lookup that fails
when the code runs. A global that has a value is taken to be what was
meant, since `(let count (count xs))` after a use of `count` is ordinary
code.

No names exist at run time. A variable reference is a count, a global is an
index, and a closure's environment holds only values.

Code is allocated as permanent cells: the collector neither frees nor scans
it. Permanent cells come from blocks appended to the heap, so code gets
ever-increasing indices in the order it is produced. The debug tables rely
on that.

Quoted data and literals are copied into permanent cells with the code.
One kind of value cannot be: a dictionary, a function, a continuation or
an address that a program put into data and gave to `code/eval`. The code
refers to the value itself, in the ordinary heap, where the collector
would never find the reference. So the machine keeps a set of such cells
and marks from it at every collection. They are kept for as long as the
code is, which is for good. Before this the value was freed and the code
went on pointing at its cell, which soon held something else.

## Layer 4: the machine

Four registers:

| | |
|---|---|
| `c` | the expression being evaluated, or the value being returned |
| `e` | the environment |
| `k` | the frame chain: what to do with the value when it arrives |
| `m` | the meta-stack: suspended frame chains, each with a handler |

There are two states, and the whole evaluator is two functions.

**Eval** (`step_eval`) looks at `c`. A literal, variable or global becomes
a value at once. A special form or call pushes a frame onto `k` and
evaluates a sub-expression.

**Return** (`step_return`) pops the top frame of `k` and gives it the
value. The frame decides what happens next.

`IN` pushes no frame either: `(IN depth expr)` is `expr` in the
environment `depth` cells down, and when `expr` is a `LAMBDA`, which is
all the resolver puts there, the closure is made in the same step. A call
of a function defined beside the caller therefore costs the steps of a
call of a global, and one cell for the closure.

`MATCH` is the one operation that does more than that in a step.
`(MATCH depth pattern body otherwise)` reads the variable `depth` cells
down the environment, sets `pattern` against it, and goes on with `body`
in an environment extended by the parts the pattern names, or with
`otherwise`, which is the next clause. It pushes no frame, so both are in
tail position.

It is in the machine because of what it cost outside it. `match` was
first rewritten into `IF`s and `LET`s over `car`, `cdr` and `cons?`, then
onto helper functions that checked a list's length in one call. Each
clause tried was still several calls: a loop over a list took 54 steps an
item against 30 for one written by hand. As an operation a clause is one
step whatever its pattern, the same loop is 17 steps an item, and the
scheduler's own loop, which matches every effect, went from 911 steps for
a spawn, join and exit to 704.

A pattern for a record is stored as a cell of the kind a record is, so a
list pattern is never asked whether it might be one. See
[records-design.md](records-design.md#records-in-match).

### Frames

| Frame | Fields | On receiving a value |
|---|---|---|
| if | position, environment | evaluate one branch |
| sequence | position, environment | discard it and evaluate the next form |
| let | position, environment | cons it onto the environment and evaluate the body |
| define | global slot | store it |
| call | position, accumulator, callee, environment | see below |
| marker | position | pass it on unchanged |

The marker is not pushed by evaluation. It is left where a builtin failed,
so that the continuation given to a handler records where; see Layer 7.

A frame is a chain of cells: one per field, the last also holding the link
to the frame beneath. The machine never uses the Rust stack for a Slight
call, so recursion is limited by memory and not by a stack size.

"Position" is the code cell of the sub-expression the frame is waiting on.
The machine needs it to find what comes next, and the same cell is what a
stack trace reads.

### Environments

An environment is an immutable list of values. `VAR(n)` walks n links and
takes the first of what it finds. Nothing is ever changed in place, so:

- a closure is just a code pointer and an environment pointer;
- capturing a continuation never has to copy an environment;
- two closures made in the same scope share it safely.

### Calls

A call evaluates the callee first. If it is a closure, the accumulator
starts as the closure's captured environment, and each argument is consed
onto it as it is produced. When the last argument arrives, the accumulator
is the callee's environment.

```
(f a b)   where f is a closure over environment E

  evaluate f          accumulator = E
  evaluate a          accumulator = (a . E)
  evaluate b          accumulator = (b a . E)
  pop the frame; evaluate f's body in (b a . E)
```

There is no argument list to build and then bind, and a call allocates one
cell per argument plus its frame.

For a builtin the accumulator is a plain list of the arguments, which the
builtin consumes and frees.

### Tail calls

The call frame is popped before the callee's body is evaluated. Nothing of
the caller remains unless it pushed some other frame first, which is
exactly the case where it still has work to do.

So tail position is not something the resolver analyses. It is a fact about
the shape of `k`: a call is a tail call when no frame was pushed between it
and its caller's caller. A loop written as recursion runs in constant
space, and the test suite checks that a million iterations leave the heap
no larger than a thousand do.

## Layer 5: control

`k` is the current segment. `m` holds the segments beneath it.

```
 m:  (handler2 . k2) → (handler1 . k1) → ()
 k:  the frames running now
```

| | What it does |
|---|---|
| `(handle thunk handler)` | push `(handler . k)` onto `m`; start `thunk` with an empty `k` |
| `(perform payload)` | pop `m`; wrap the current `k` in a continuation cell; switch to the saved `k`; call the handler with `(payload continuation)` |
| `(resume c value)` | push `(handler . k)` onto `m` using the continuation's handler; switch to its frames; return `value` into them |
| a segment ends | pop `m`; return the value into the saved `k` |

Each is a handful of pointer moves, whatever the depth of the stack.

Three properties:

- **One-shot.** `resume` clears the continuation's frames, so a second
  resume fails. This is what gives every frame a single owner.
- **Deep.** A continuation remembers its handler, and resuming reinstalls
  it.
- **Nearest handler.** `perform` always goes to the top of `m`. There are
  no effect tags; a handler that wants only some payloads performs the rest
  again to pass them outward.

One thing detaches more than a segment: the scheduler stopping a process
that is inside handlers of its own. See
[scheduler-design.md](scheduler-design.md#stopping-a-process-inside-handlers).

Errors use the same route. When the machine detects one, it builds
`(error kind detail)` and performs it. If `m` is empty the run ends with a
trace; otherwise the nearest handler receives it like any other payload,
and may even resume with a replacement value.

Exceptions, generators and processes are all library code on these three
operations.

## Layer 6: memory management

Two mechanisms work together.

**Eager free.** Continuations are one-shot, so a frame is referenced by
exactly one thing: the frame above it, the `k` register, or a continuation
cell. When a frame is popped nothing else can reach it, and it goes
straight back on the free list. The same is true of a builtin's argument
list, of meta-stack entries, and of continuations that only the scheduler
has seen. Ordinary calls and returns therefore produce no garbage.

**Mark and sweep.** Everything else (environments, closures, data) is
reclaimed by a conventional collector, with one rule that keeps it simple:

> The collector runs only between machine steps.

At that moment every live reference is in a register, the global table,
the scheduler, or the set of values that code refers to (below). A step that is building something never has to protect it
from the collector, which removes the most common source of bugs in a
hand-written collector. Allocation never collects; if the free list runs
out mid-step, the heap grows.

That rule has a cost which has to be paid for somewhere. The machine
starts each step with a reserve of free cells, 32 to begin with, and
collects first if it has fewer. A step that needs more than is free when
it starts (`dict/keys` of a large dictionary, `str/split` of a long text,
`code/parse`) runs the free list out, and the heap grows to let it
finish. Cells once added are never given back, so this must not be able
to happen over and over. Three things see to that:

- The heap grows by what the step turns out to need, not by a share of
  its own size: 256 cells, then as many again as it has already added.
  A step that needs n more cells adds fewer than 2n + 256.
- The next step begins with a collection, since most of what the heap
  held was probably dead.
- The reserve is raised to what was free when the step began plus what
  was added, which is at least what the step needed. A step of that size
  never runs the free list out again.

So the heap is bounded by what is live and a few times the largest single
step the program has taken, however long it runs. It used to grow by half
its size whenever the free list ran out, with no collection to follow.
Whether a collection or that growth came first depended on where in the
program's rhythm the free list happened to empty, and a program with a
few hundred live cells and uneven allocation reached hundreds of
megabytes. A loop that allocates the same amount every time round never
showed it, because for such a loop the answer is always the same.

A collection is: mark from the roots, slide live text to the front of the
arena, sweep. Marking follows the second word of each cell in a loop and
queues the first, so long chains (lists, environments, frame chains) need
almost no worklist.

The sweep steps over code. Permanent cells are allocated in blocks of
256, and the heap keeps where each block starts, so a collection costs by
the cells that can be collected and not by how much has been loaded.

The heap grows by half when a collection leaves less than a quarter of it
free, or less than twice the reserve. That leaves it between half and
three quarters full, and where in that range a program settles decides
how much collecting it does: the fuller, the more. A burst of string
allocation triggers a collection even when cells are plentiful.

The heap starts at 6,144 cells (54 KB). The collector's work at each run
is what is live plus the size of the heap, and the libraries' own
closures are a few hundred live cells, so a much smaller start means
many more runs for a program that allocates at all: `fib` was 5% slower
starting from 1,024.

`--gc-stress` collects before every step. The tests run their programs
both ways and require the same answer.

**What is and is not immutable.** Values and environments are never
changed. Frames are updated in place as a call collects its arguments,
which is safe because they have one owner. The heap has no cycles: a
closure that calls itself receives itself as an argument, and global
functions find each other through the global table.

## Layer 7: knowing where you are

Stack traces cost nothing while a program runs.

A frame already holds the code cell it is waiting on. Code cells have
increasing indices in allocation order. So three small tables, each sorted
by cell index, turn a cell into a place:

| Table | Entry | When |
|---|---|---|
| sources | first cell, name, file | once per text evaluated |
| lines | first cell, line | each time the line changes |
| functions | first cell, end cell, name | once per lambda |

A trace walks `k` and then each segment in `m`, looking up every frame.
Lambdas nest, and an inner one is recorded before the one around it, so the
first function range containing a cell is the innermost.

One gap needed closing. A call's frame is popped before the callee runs, so
when a builtin fails there is no frame recording where it was called. The
machine keeps that position in a register for the duration of a builtin
call, and if the builtin raises, pushes a one-cell marker frame holding it
before the error is performed. The handler's continuation then contains
the place, and `(ctl/trace k)` reports it like any other frame. Resumed
with a replacement value, the marker passes it through and is gone.

A tail call leaves no frame and so no line in a trace. That is the price of
constant-space loops.

The profiler (`--profile`) uses the same tables: it charges each step to
the function owning the code being evaluated.

### Names and source text

Tools need more than positions, so the machine also keeps:

| | | |
|---|---|---|
| `files` | name, text | every text loaded; the text is kept if it defines a global |
| `defs` | name → file, start, end | the byte span of each global's definition |
| `aliases` | name → name | which globals are other names for one slot |
| `private` | names | those defined with `defun-` or `define-` |

An alias costs nothing at run time: the resolver gives both names the same
slot in the global table, so there is one value and redefining it is seen
through either name.

The documentation of a definition is the comment block directly above it,
found by reading back from its span when asked for. A builtin has no
source; the `builtins!` table gives each a usage line and a description.

Because the text and spans are kept, a definition can be changed where it
stands. `sys/edit-source` splices new text over a definition and its
comment, moves the spans of the definitions after it, and moves the line
numbers recorded for their code, which is why each stretch of code knows
its file. `code/reload` evaluates a definition again from its span. Every
caller reaches a global through its slot, so the new definition is used
from the next call; nothing else has to be reloaded.

## Layer 8: the outside world

**Builtins** receive the machine, not just their arguments. Most compute a
value; some change the machine's state and return nothing, which is how
`handle`, `perform`, `resume`, `apply` and `code/eval` are ordinary first-class
values and not special forms.

**I/O is a completion queue.** `io/submit` starts an operation and returns
a ticket; `io/poll` returns the next finished ticket with its result.
Timers sit in a heap and are fired by the poll. File and standard-input
reads run on a small pool of worker threads, since a file cannot be polled
for readiness. Workers hand back plain Rust data, and only the interpreter
thread turns it into heap values, so the heap is never locked. Unsolicited
events such as key presses arrive on named streams in the same queue.

**Hosts extend the machine** with `Vm::add_builtin` and `vm.io.stream`. The
terminal and widgets are built that way in `cli/`; the core has no
knowledge of them. The host may also replace `Vm::out`, where `io/print`
writes; the terminal does, so that printing while the screen is open is
kept for a transcript instead of scribbling on the display.

**The scheduler's hot path** is in `src/sched.rs`, and is the one piece of
mutable state apart from the global table. See
[scheduler-design.md](scheduler-design.md).

## What it costs

Figures from a release build on x86-64 Linux:

| | |
|---|---|
| Resident memory, idle, all libraries loaded | about 3.2 MB |
| A pair | 9 bytes |
| A string | its bytes, plus 13 |
| A parked continuation | about 10 cells for a simple process |
| A call | one cell per argument, plus a four-cell frame that is freed at once |
| A machine step | 10 to 15 ns |

## Trade-offs made

- **Fixed cells over variable objects.** Simple allocation and no
  fragmentation, at the price of chaining cells for anything with more
  than two fields.
- **Indices over pointers.** Half the size on a 64-bit machine and a heap
  that can be relocated or serialised, at the price of an add on every
  access.
- **Resolved tree over bytecode.** The machine walks list structure, which
  is larger and slower than bytecode but keeps code and data the same
  shape.
- **One-shot continuations.** Frames can be freed eagerly and updated in
  place. Resuming a continuation twice is impossible; cloning one
  explicitly would be the way to add it.
- **No mutation.** No write barriers, no cycles, and safe sharing between
  processes without copying. State has to live in function arguments or in
  a process.
- **Stop-the-world, non-generational collection.** Short to write and easy
  to trust. Every collection re-marks everything live, so a program with a
  great deal of long-lived data pays for it repeatedly.
- **The resolver calls itself.** A program's own recursion is frames on
  the heap, and so is the collector's marking, but the Rust code around
  the machine runs on the stack of whatever thread it is given. Anything
  there that called itself once for each list inside a list could be run
  off the end of that stack by data nested deeply enough, which a program
  can build in a loop, or read from text: the reader, the printer,
  equality and the copying of quoted data all did, and ended the program.
  Each is now a loop with a list of what remains to be done. The resolver
  itself is too large to turn inside out, and has a limit instead: code
  nested more than 400 forms deep (64 in a debug build, where every call
  takes ten times the room) is refused as a syntax error. Data has no
  limit.
- **Permanent code.** The collector skips it entirely, but anything made by
  `code/eval`, `code/load` or `code/reload` is never reclaimed, and neither
  is a dictionary or function that data given to `code/eval` held. Each edit
  accepted in the browser leaves the old definition's code behind.

## Reading order

1. `src/word.rs` and `src/heap.rs`, about 400 lines, for the data model.
2. `src/machine.rs`: `step_eval` and `step_return` are the evaluator;
   `handle`, `perform` and `resume` are below them.
3. `src/resolver.rs`, to see what the machine is given.
4. `src/debug.rs` for traces.
5. `src/sched.rs` and `lib/Process.slight` for processes.
