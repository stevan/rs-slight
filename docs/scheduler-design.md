# Scheduler design

Processes are not part of the machine. They are built on the three control
primitives (`handle`, `perform`, `resume`) by a scheduler that is partly
Slight and partly Rust. This document explains how the two halves fit and
follows one message through them.

It assumes the segment model described in
[interpreter-design.md](interpreter-design.md#layer-5-control). For how to
use processes, see [language.md](language.md#processes).

## The picture

```
   your processes        (proc/send p msg)  (proc/recv)  (proc/join p)  (io/sleep 100) ...
          │ perform
          ▼
   ┌──────────────────────────────────────────────────────────────┐
   │ src/sched.rs  (Rust)      run queue, mailboxes               │
   │   handles: send  recv  yield  self          ── hot, every msg│
   └──────────────────────────────────────────────────────────────┘
          │ anything else, as the value (pid effect k)
          ▼
   ┌──────────────────────────────────────────────────────────────┐
   │ lib/Process.slight        process table, I/O tickets         │
   │   handles: spawn exit join kill io error    ── cold, rare    │
   └──────────────────────────────────────────────────────────────┘
          │
          ▼
   the machine:  handle / perform / resume
```

## Two ideas it rests on

**A process is a segment.** The machine has a frame chain `k`, which is the
code running now, and a meta-stack `m` of suspended chains beneath it, each
paired with a handler. A parked process is its frame chain wrapped in a
continuation cell. Nothing else about a process exists in the machine: no
thread, no stack, no process object.

**A handler is anything callable.** `perform` pops the top of `m`, wraps
the current `k` in a continuation cell, switches to the chain beneath, and
calls the handler with `(payload continuation)`. Nothing requires the
handler to be Slight code.

A scheduler value, printed as `#<scheduler 0>`, is callable. That is how
the Rust half gets in.

## Every process call is an effect

The functions a program calls are one line each in `lib/Process.slight`:

```
(defun proc/send  (pid msg) (perform (list :proc/send pid msg)))
(defun proc/recv  ()        (perform '(proc/recv)))
(defun proc/yield ()        (perform '(proc/yield)))
(defun proc/spawn (thunk)   (perform (list :proc/spawn thunk)))
...
```

A process does not know what a scheduler is. It performs, and whatever
handler is beneath it decides what that means.

## One message, step by step

**1. The Slight loop asks for work.**

```
(let event (sched/run s))
```

At this moment `k` is the loop's own continuation: "bind the result to
`event` and carry on". Call it `K_L`.

**2. `sched/run` starts a process.** It pops the run queue and does what
`resume` does:

```
m:  (s . K_L) → ...        the scheduler as handler, the loop parked below
k:  the process's frames
```

The process runs.

**3. The process calls `(proc/send p msg)`**, which performs
`(proc/send p msg)`. The machine pops `m`, so `k` is `K_L` again, and calls
the handler `s` with the payload and the process's continuation.

**4. The handler recognises a hot effect.** In Rust, with no Slight code
running:

- the sender's continuation goes to the back of the run queue;
- if `p` is waiting in `proc/recv`, it is queued with the message; otherwise the
  message goes into `p`'s mailbox;
- it calls `sched_run` again, which is step 2 for the next process.

`K_L` is not touched by any of this. It sits underneath while any number of
processes take turns.

**5. Eventually a process performs something else**, say `(proc/join p)`. The
handler does not recognise it, so it returns a value:

```
(pid (proc/join p) k)
```

A returned value goes to the current `k`, and that is `K_L`. So the Slight
loop's call to `(sched/run s)` finally returns, with that list as `event`.

**6. The Slight loop handles it** in `proc/effect`, updates its process
table, and goes round to step 1.

Seen from Slight, `sched/run` is a function that means: run processes until
something interesting happens, then say what.

## What `sched/run` returns

| Value | Meaning | What the loop does |
|---|---|---|
| `(pid effect k)` | a process performed an effect the host does not handle | `proc/effect` |
| `poll` | I/O is outstanding, and 64 process switches have passed | check for completions without waiting, then carry on |
| `()` | the run queue is empty | wait for I/O if any is outstanding; otherwise finish |

The `poll` return exists because the hot path never comes back to Slight by
itself. Without it, two processes exchanging messages would starve every
timer and key press.

## Who owns what

| | Rust (`sched.rs`) | Slight (`Process.slight`) |
|---|---|---|
| Run queue | yes | |
| Mailboxes | yes | |
| Who is waiting in `proc/recv` | yes | |
| Parent, joiners, unclaimed children | | yes |
| I/O tickets | | yes |
| Next pid; process 1's result | | yes |
| Which pids are alive | a set | the keys of the process table |

Slight reaches the Rust half through these builtins:

| | |
|---|---|
| `(sched/new)` | make a scheduler |
| `(sched/run s)` | run until a cold effect, as above |
| `(sched/spawn s pid thunk)` | register a process and queue it |
| `(sched/resume s pid k value)` | queue a continuation at the front, so it goes next |
| `(sched/wake s pid k value)` | queue it at the back |
| `(sched/kill s pid)` | forget a process |
| `(sched/free s)` | discard the scheduler |

### The Rust half

```
Sched
  queue     entries of (pid, start thunk) or (pid, continuation, value)
  procs     pid → { mailbox, receiver }
  current   the pid running now
```

`receiver` is the continuation of a process parked in `proc/recv`, or `()`. A
mailbox is only allocated when a message has to wait, since most processes
have an empty one most of the time.

Killing a process removes it from `procs`. Entries of its still in the
queue are not searched for; they are skipped when their turn comes, because
their pid is no longer alive. Pids are never reused.

### The Slight half

The loop's state is its arguments:

```
(proc/loop s procs next main io)

  s       the scheduler value
  procs   dict: pid → (proc/parent joiners zombies ticket detached)
  next    the next pid to hand out
  main    () until process 1 finishes, then its result
  io      dict: ticket → (pid . k)
```

Nothing here is mutated. Each turn of the loop calls itself with new
values, and the dictionaries share structure with their predecessors.

`proc/effect` has one clause per cold effect:

| Effect | What happens |
|---|---|
| `proc/spawn` | allot a pid, add a record, `sched/spawn` the child, `sched/resume` the parent with the pid; a third item in the effect marks the child detached |
| `proc/detach` | mark a running child of the caller detached, or drop a finished one from the caller's zombies |
| `proc/exit` | the process finished; pass on its result (below) |
| `(error ...)` | the process failed; report it if nobody is joining, then as for exit |
| `proc/join` | add to the target's joiners; or collect a held result; or raise `no-process` |
| `proc/kill` | cancel any I/O ticket, then as for exit with `(error killed pid)` |
| `proc/io` | submit the request, park the process against its ticket |
| `proc/parent` | resume with the parent's pid |
| anything else | perform it again outside `proc/run`, and resume with the answer |

**Passing on a result** (`proc/reap`): if anyone is joining, they are all
woken with it. Otherwise, if the parent is alive, it is recorded among the
parent's zombies, to be collected by a later `proc/join` or discarded when the
parent itself ends. That bounds how long a result can linger: no longer
than the process that might ask for it.

That bound is not enough for a parent that lives long and never asks: a
loop that forks a handler per request held one result per request, 860,000
cells after 100,000 children that each gave a four-item list. So a child
can be **detached**, and its result is then dropped at its end. It happens
in two ways. `(proc/detach pid)` marks a child whose pid the parent keeps,
as the browser does with its evaluations, which it may kill but never
joins. And the resolver turns a `(fork ...)` that is a form of a sequence
other than the last into a call of `proc/spawn-detached`, since nothing
holds the pid to join with. The rule goes by where the `fork` is written,
and looks no further: a `fork` that is the last form of a `do` or an `if`
is not detached, even if that form's own value is thrown away. The same
100,000 children then peak at 234 cells.

## I/O

A process that calls `(io/sleep 100)` performs `(proc/io (io/sleep 100))`. The
loop submits the request to the host's completion queue, gets a ticket, and
records `ticket → (pid . k)` in `io` and the ticket in the process's
record. The process is now parked: it is in neither the run queue nor a
mailbox.

When `io/poll` returns that ticket, `proc/deliver` wakes the process with
the result. If the process was killed meanwhile, the ticket had already
been cancelled and removed.

The loop polls at two moments: without waiting, whenever `sched/run`
returns `poll`; and with no time limit, when the run queue is empty. The
second is the only time the program is idle.

## Smaller decisions

**Exit is an effect.** A process body is wrapped as
`(perform (list :proc/exit (thunk)))`. Every return to the Slight loop
therefore goes through the handler and has the same shape, and a process
that simply finishes needs no special case.

**Continuations the host alone has seen are freed on resume.** A
continuation made by a hot effect never reaches Slight code, so nothing
else can hold it, and its cell is freed the moment it is resumed. This is
why the hot path creates no garbage. Continuations Slight has seen, such as
a joiner's, are left to the collector.

**A scheduler is a value, not a global.** Each `proc/run` makes its own, and the
handler installed on a process is that particular scheduler. A process can
call `proc/run` itself, and the outer scheduler can interleave two such inner
ones without their queues or pids mixing.

**Scheduling order.** `proc/send` and `proc/recv` put the calling process at the back
of the queue even when it could continue, so processes that communicate
take turns. `proc/self`, `proc/spawn` and `proc/parent` let the caller continue at once.

## Where the mutable state sits

The queue and mailboxes are ordinary Rust collections outside the cell
heap; the heap itself stays immutable. The collector scans them as roots,
alongside the registers and the global table.

Schedulers are discarded at the start of each top-level form, so none
outlives the form that made it. A continuation that escaped into a global
and is resumed later finds its scheduler gone, and its next effect raises
`not-a-scheduler`.

## Why it is split this way

The scheduler was first written entirely in Slight, with the run queue and
mailboxes as immutable data threaded through the loop. That version is
simpler to describe, and `examples/scheduler.slight` is a miniature of it.

Profiling it showed two things. Nine machine steps in ten went on
scheduling, about 820 per message. And the garbage those steps produced
was what made the collector's cost grow with the number of live processes:
with 100,000 parked processes, nearly half the run time was collection.

Moving only the four hot effects to Rust brought a message down to about 90
steps, nearly all of them the program's own, and the collector's share on
the same benchmark from 47% to about a quarter of a much shorter run.

| Ring benchmark | All in Slight | Hot path in Rust |
|---|---|---|
| 1,000 actors, 100,000 messages | 1.6 s | 0.15 s |
| 10,000 actors, 1,000,000 messages | 17 s | 1.5 s |
| 100,000 actors, 1,000,000 messages | 30 s | 3.3 s |

What was given up:

- The hot path is no longer written in the language. How `proc/send` and `proc/recv`
  schedule cannot be changed from Slight; everything rare still can.
- One piece of mutable state now exists outside the language.
- The idea of "a process" is split across two files that must agree.

## Limits

- **Cooperative only.** Nothing interrupts a process that does not perform
  an effect.
- **No selective receive.** `proc/recv` takes the oldest message.
- **No links or monitors.** `proc/join` is the only way to learn that a process
  has ended.
- **An inner scheduler waiting for I/O blocks the outer one.** Its loop
  waits in `io/poll`, which stops the whole machine.
- **A `try` between a process and the scheduler adds a hop** to every
  `proc/send` and `proc/recv` made inside it, because it must pass them outward by
  hand.

## Reading order

1. `src/sched.rs`: `sched_run` and `sched_dispatch` are steps 2 and 4
   above.
2. `lib/Process.slight`: `proc/loop`, then `proc/effect`.
3. `src/machine.rs`: `perform` and `resume`, for the segment switching.
