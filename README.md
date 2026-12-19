# rs-slight

A small Lisp built around first-class, one-shot continuations, with a heap
designed to stay small. It is the continuation-based core of
[ts-slight](https://github.com/stevan/ts-slight), rebuilt in Rust with no
dependencies.

The language has no built-in processes, scheduler or exceptions. It has three
control primitives, and those other things are written in the language on top
of them (see `examples/`).

```
cargo run --release -- examples/scheduler.sl
cargo run --release -- --stats examples/fib.sl
cargo run --release                 # a line-at-a-time REPL
cargo test
```

## The language

| Form | Meaning |
|---|---|
| `(quote x)`, `'x` | data |
| `(if test then [else])` | only `#f` and `()` are false |
| `(lambda (params) body ...)` | a closure |
| `(lambda name (params) body ...)` | a closure that can call itself as `name` |
| `(do e1 e2 ...)` | sequence |
| `(let x value)` | binds `x` for the rest of the enclosing sequence |
| `(define name value)`, `(defun name (params) body ...)` | top level only |

Values are integers (31-bit), symbols, booleans, `()`, pairs, closures,
builtins and continuations. There is no mutation: `let` extends the
environment, it never changes one. The global table is the only thing that
is ever overwritten.

Builtins: `+ - * < = eq? cons car cdr null? pair? not list print`, and the
three control primitives.

## Control

| Call | Meaning |
|---|---|
| `(handle thunk handler)` | run `thunk` in a new segment; returns its value |
| `(perform payload)` | detach the current segment as a continuation `k` and call `(handler payload k)` in the segment below |
| `(resume k value)` | put the segment back under the same handler and deliver `value` to it |

- Handlers are deep: a resumed segment keeps its handler.
- Continuations are one-shot: a second `resume` raises `dead-continuation`.
- `perform` goes to the nearest handler. A handler passes an effect outward
  by performing it again.
- Errors raised by the machine (`unbound`, `not-a-pair`, `arity`, ...) are
  delivered as `(perform '(error kind irritant))`, so a handler catches them
  and may even resume with a replacement value.

Because the handler's return value becomes the value of the `handle` (or
`resume`) call, the handler `list` turns an effect into plain data:
`(payload k)`. A scheduler is then an ordinary loop that carries its run
queue as an argument. `examples/scheduler.sl` is 30 lines.

## How it works

```
text --reader--> data --resolver--> code --machine--> value
```

**Words.** Every value is one tagged 32-bit word: a small integer, an
immediate (symbol, boolean, `()`, builtin), or the index of a heap cell.

**Cells.** The heap is an array of two-word cells plus one metadata byte
each, nine bytes per cell. Pairs, environment links, closures, continuations
and frames are all built from them. One size means a free list with no
fragmentation and no compaction.

**Resolver.** Before anything runs, names are replaced by positions and
special forms by opcodes. No names exist at runtime. Resolved code is
allocated permanent: the collector neither frees nor scans it.

**Environments.** An environment is an immutable list of values, and a
variable reference means "skip n cells". A call evaluates the callee first
and then conses each argument straight onto the closure's captured
environment; when the last argument arrives, that list is the callee's
environment.

**Machine.** Two states, `Eval(expr, env)` and `Return(value)`, and five
frame kinds (if, sequence, let, define, call). Frames are chains of cells on
the heap, so recursion depth is limited by memory, not by the Rust stack.
Every call pops its frame before the body runs, so tail calls take no space.

**Segments.** The frame chain `k` is the current segment. The meta-stack `m`
holds the suspended segments beneath it, each with its handler. `handle`
pushes onto `m`, `perform` pops it and wraps `k` in a continuation cell, and
`resume` pushes it back. Capture and resume are both a handful of pointer
moves, whatever the depth of the stack.

**Memory.** Three properties keep the heap simple and acyclic:

- Values are immutable.
- Environments are immutable.
- Continuations are one-shot, so every frame has exactly one owner. A popped
  frame goes straight back on the free list, and so do builtin argument
  lists. Calls and returns alone produce no garbage.

What remains (environments, closures, data) is reclaimed by mark-sweep. The
collector only ever runs between machine steps, when every live reference is
in a register or the global table, so the evaluator never has to protect
temporaries. `--gc-stress` collects before every step; the test suite runs
each program both ways and requires the same answer.

## Measurements

Release build on x86-64 Linux, one run each:

| | |
|---|---|
| Binary | 348 KB |
| Resident memory at an idle REPL | 2.0 MB |
| `fib 25` (5.6M steps) | 0.06 s in a 1024-cell (9 KB) heap |
| 100,000 parked processes | 10 cells (90 bytes) each; 15.6 MB peak resident |
| 1,000,000-iteration tail loop | heap stays at or under 2048 cells (asserted in the tests) |

## Not here yet

- Strings, floats, variadic lambdas, macros, `eval`.
- I/O beyond `print`; anything asynchronous.
- Preemption. A scheduler written in the language is cooperative; preempting
  would mean the host forcing a `perform` after a step budget.
- Tagged effects. With one untagged `perform`, forwarding through several
  handlers is done by hand.
- Cloning a continuation (the explicit, pay-per-use route to multi-shot).
- Heap shrinking, and a hard heap limit.
- Stack traces. Frames carry no names, so errors report what failed but not
  where.
- `no_std`. The core uses `Vec`, `HashMap` and `String` from the standard
  library for the heap arrays and the symbol table.
