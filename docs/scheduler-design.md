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
| Addresses: their mailboxes, owners and readers | yes | |
| Monitors: who is to be told of whose end | yes | |
| When a process has ended, and its result | | yes |
| Timers: what each will send, and to whom | yes | |

Slight reaches the Rust half through these builtins:

| | |
|---|---|
| `(sched/new share)` | make a scheduler; `share` is the steps a process may take in a turn, or `()` |
| `(sched/run s)` | run until a cold effect, as above |
| `(sched/spawn s pid thunk)` | register a process and queue it |
| `(sched/resume s pid k value)` | queue a continuation at the front, so it goes next |
| `(sched/wake s pid k value)` | queue it at the back |
| `(sched/kill s pid result)` | forget a process, and tell its monitors `(exit pid result)` |
| `(sched/preempt)` | stop the running process here and put it at the back of the queue, performing nothing |
| `(sched/joined? s pid)` | whether one of the join-several functions is waiting for a process |
| `(sched/timers s)` | how many timers are waiting to send, after dropping those with nobody to tell |
| `(sched/free s)` | discard the scheduler |

### The Rust half

```
Sched
  queue     entries of (pid, start thunk) or (pid, continuation, value)
  procs     pid → { mailbox, receiver }
  current   the pid running now
  share     how many steps a turn may take, if there is a limit
  began     the step at which this turn began
  serial    which scheduler this is, of all the machine has made
  addrs     slot → { owner, mailbox, receiver, made }
  monitors  monitor → (the pid watched, where to tell)
  watched   pid → the monitors watching it
```

`receiver` is the continuation of a process parked in `proc/recv`, or `()`. A
mailbox is only allocated when a message has to wait, since most processes
have an empty one most of the time.

Killing a process removes it from `procs`. Entries of its still in the
queue are not searched for; they are skipped when their turn comes, because
their pid is no longer alive. Pids are never reused.

### Stopping a process inside handlers

A process that performs an effect is cut off from the scheduler at one
place: `perform` detaches the segment on top, and the nearest handler gets
it. A process in a `try` is two segments or more above the scheduler, so
that is not a way to stop it from outside: the `try` would be handed an
effect it never asked for.

`detach_process` in `src/machine.rs` takes everything above the nearest
scheduler at once, as one continuation:

```
 k:  the frames running now
 m:  (try's handler . k1) → (scheduler . k2) → below

 becomes   CONT (k . EXT (scheduler . segments))     segments: (try's handler . k1)
 and leaves   k: k2    m: below
```

The cells of `m` have one owner, so they are cut off and later joined on
again as they are; nothing is copied, and no handler hears of it. Both
walk the segments in between, so it costs by how many handlers the process
is inside (about 10 ns for each), and not by how deep its calls are. A
process directly under its scheduler gives the one-cell continuation it
always did.

Only the queue ever holds a continuation of several segments. Every effect
still gives the Slight loop one of a single segment.

### A share of steps

`(proc/run thunk 4096)` gives each process a share of 4,096 machine steps
for a turn. The machine's run loop compares its count of steps with
`next_tick` before each one, which is how it notices ctrl-c, and does
nothing else for a program that asked for no share. At a tick it looks
down `m` for schedulers whose process has had its share, and stops that
process as above. `(sched/preempt)` does the same on request, for tests.

- **Only as a value is returned.** Then the frames are all there is to
  keep. In the middle of evaluating there would be an expression and its
  environment too. The moment is never more than a few steps away, so the
  tick is put off by one until it comes.
- **A share goes with a turn, not with a dispatch.** `(proc/self)` and
  others like it put the process back at the front of the queue. If that
  began a new share, a loop around it could never be stopped. So a share
  begins when the process is not the one that ran last.
- **One scheduler inside another.** The outermost whose share is over is
  the one obeyed, and what it stops includes the whole of the inner one,
  its loop and all. The inner's own share is looked at again on the first
  step after that is put back. If it waited for the next tick, which is
  the end of the outer share, the outer would win every time and the inner
  process would never be stopped.
- **I/O is looked at after each stop**, and not after 64 turns as
  otherwise. Processes that have to be stopped take long turns.
- **The least share is 16.** Stopping costs a step for each scheduler, so
  with a share of one or two everything could go on that.

| | |
|---|---|
| Not asked for | 0.2% to 0.3% more instructions, on `fib` and the ring benchmark |
| 4,096, on the ring benchmark | 0.3% more again |
| 4,096, twenty processes counting inside a `try` | 0.3% |
| A 5 ms sleep beside three processes that never stop | wakes about 0.3 ms late |

### The Slight half

The loop's state is its arguments:

```
(proc/loop s procs next main io)

  s       the scheduler value
  procs   dict: pid → (proc/parent joiners zombies waiting detached)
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
| `proc/join` | add to the target's joiners, and note in the joiner's record whom it is joining; or collect a held result; or raise `no-process` |
| `proc/kill` | cancel any I/O ticket, take it out of the joiners of whatever it was joining, then as for exit with `(error killed pid)`; if the killer is the parent, the child is detached first, so nothing is held |
| `proc/io` | submit the request, park the process against its ticket |
| `proc/parent` | resume with the parent's pid |
| one of the above, put together wrongly | the process ends with `(error bad-effect effect)` |
| anything else | if any handler is installed outside `proc/run`, perform it again there and resume with the answer; if none is, the process ends with `(error unhandled effect)` |

**A process's mistake is its own.** The loop is ordinary Slight code
running outside every process, so an error raised in it ends `proc/run`
and every process with it. Nothing a process can put in an effect may do
that. There are three kinds of mistake, and each stays with the process
that made it:

- *A pid that is not one*, given to `proc/join`, `proc/kill` or
  `proc/detach`. The process table is a dictionary, and a string or a
  fraction is not a key: looking one up raised `not-a-key` in the loop.
  Now the loop checks first (`sched/pid?`) and answers with an error
  value, `(error (error not-a-pid value))`, which the function that
  performed the effect raises where it was called, as `proc/join` always
  has with a failed process's error. A `try` around the call catches it.
  Joining oneself gets `join-self` the same way; it used to wait for ever.
- *An effect of the scheduler's own, with the wrong shape*, such as
  `(proc/spawn)` with no function. It fits no clause, and used to be taken
  for somebody else's effect and passed outward. The Rust half had the
  same fault in a worse form: it took the items of `(proc/send)` without
  looking, and read off the end of the heap.
- *An effect nobody knows.* Passing it outward is right when a handler is
  there to receive it. When none is, performing it would end the program,
  so the loop asks first (`ctl/handled?`).

In the last two the process ends with the error, as it would for one it
raised itself: reported if nobody is joining it, raised in whoever is.

**A killed joiner is forgotten.** A process waiting in `proc/join` is in
its target's list of joiners as `(pid . continuation)`. If it was killed
while it waited, the entry used to stay until the target ended, and with
it the dead process's whole continuation: a long-lived server that
clients join and are killed waiting for held every one of them. The
joiner's record now says whom it is joining, in the field that holds an
I/O ticket when it waits for that instead (a process waits for one thing
at a time), and `proc/kill` takes it out of that list. The list is
searched to do it, so killing many joiners of one process costs by their
number each time.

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

## Addresses

`proc/recv` takes the oldest message. Erlang's answer to "but I am waiting
for one reply in particular" is selective receive: search the mailbox for
a match and leave the rest. The answer here is a second inbox.

```
            pid 7's mailbox  ──►  (proc/recv)       anyone may send
process 7
            address A        ──►  (proc/read A)     only 7 reads
```

**An address is a cell.** `(proc/address)` allocates a cell of kind `ADDR`
holding two raw numbers, a slot and the scheduler's serial, and makes the
entry for that slot in the scheduler's table: the owner's pid, a mailbox,
and the owner's continuation while it waits in `proc/read`. Like a
process's mailbox, the entry is mutable state beside the heap; the cell
never changes.

**The collector closes it.** Nothing in the heap points at a table entry
but the cell. So when the sweep frees an `ADDR` cell, it notes the slot,
and the machine clears the entry and puts the slot on a free list. That is
all the lifetime management there is: no call to close one, no list of
addresses per process, and no identifier that runs out, since a slot is
only given out again once no reference to it can exist. Twenty thousand
asks leave the table and the heap no larger than one does (asserted in
the tests).

What that costs: a message sent to an address nobody holds any more
stays until the next collection, since mailboxes in the table are roots.

**An owner that ends.** `sched/kill` does not look for the addresses of
the process it forgets. An entry whose owner is no longer alive is emptied
when it is next sent to, or before the next collection, whichever comes
first, so a dead process's continuation does not outlive it by more than
one collection.

**`proc/send` to an address** takes one more branch than to a pid, and only
when the target is not a number. `proc/address` and `proc/read` are handled
in Rust, like the other hot effects, so a `proc/ask` without its monitor
cost 234 machine steps where a send and a `proc/recv` to the same process
cost 131; the difference is building the message with the address on its
end and unwrapping the reply.

**A scheduler's serial** is needed because scheduler slots are used again.
An address made under one `proc/run` and used under another names a
scheduler that is gone: sending to it does nothing, and reading it is an
error.

## Monitors

`(proc/monitor pid to)` asks that `(exit pid result)` be sent to `to` when
`pid` ends. `proc/ask` is the reason they exist: it monitors the process it
asks, to the address it will read the reply at, so a process that dies
with a request in hand wakes its asker instead of leaving it waiting.

**They are in the Rust half, and that was not the first plan.** The plan
was a field in the process record, walked by `proc/reap`. Two things
changed it.

- An effect handled in the Slight loop cost about 156 machine steps, and
  one handled in Rust about 3. An ask needs a monitor set and stopped, so
  it would have gone from 234 steps to about 550.
- A monitor in the loop holds its address, which is a value, so the
  address could never be collected while the monitor lasted. Every ask
  would then have to stop its monitor, and an asker killed in the middle
  of one would leave a monitor on the process it asked for as long as
  that process lived. Curing that needs a second table from each process
  to the monitors it is owed, kept in step with the first.

In Rust a monitor names an address by its slot and the number the address
was `made` with, not by the cell. So it does not keep the address alive,
the collector closes the address as before, and a monitor left pointing at
a closed or reused slot is recognised and dropped. Nothing has to be
stopped by hand for memory to come back, though `proc/ask` does stop its
monitor, to keep the table short between collections.

**What stayed in Slight** is everything that decides. `proc/reap` still
determines that a process has ended and with what result, and says so
with `(sched/kill s pid result)`. The Rust half only delivers the notices:
it removes the process's list from `watched`, and for each monitor still
in `monitors` builds the notice and puts it where a `proc/send` would.

**Forgetting.** Before each collection, monitors with nobody left to tell
(a process that has ended, an address that is closed or whose owner has
ended) are dropped, and the lists in `watched` lose the numbers of
monitors that are gone. That costs one check per monitor per collection.
Twenty thousand monitors set on one long-lived process and never stopped
leave fewer than a few thousand behind at any moment (asserted in the
tests).

**A monitor does not silence the report** a failing process prints when
nobody is joining it. A joiner has the error raised in it, so the error
is going somewhere; a monitor is handed it as data and may ignore it.
A supervisor that restarts its children will therefore see each failure
printed. Whether that is wanted is the owner's to say.

`proc/ask` cost 294 machine steps with its monitor. It is 275 now that the
scheduler's loop is written with `match`, which also brought an effect
handled in that loop down from about 156 steps to about 110.

**Joining several.** `proc/join-race`, `proc/join-any` and `proc/join-all`
are written in Slight on monitors and one address: monitor every process
to the address, then read notices. Three details:

- Their monitors carry a mark, and `(sched/joined? s pid)` asks whether
  one is watching a process. `proc/report` treats that as a joiner, so a
  process that fails while one of these waits for it is silent, as it is
  for `proc/join`.
- Each notice is followed by `proc/detach` of that process, which drops
  the result a parent would otherwise go on holding. That is a trip
  through the Slight loop, and most of why `proc/join-all` costs about 240
  machine steps more for each process than `proc/join` does.
- A process that ended before it was monitored is told of as
  `no-process`, because the host does not know results. Its parent may
  hold the real one, so on that notice they try `proc/join`.

## Timers

`(proc/after ms to msg)` sends a message later. Like monitors, timers are
in the Rust half, and like monitors they were not at first.

```
Sched
  timers    sleep ticket → (where to send, what to send)
  timed     pid → the timers that will send to it, or to an address of its
```

**Setting one** submits an ordinary sleep to the host's I/O queue and
records the ticket in `timers`. The ticket is the timer a program holds,
and `proc/cancel` removes the entry and cancels the ticket.

**Firing.** The Slight loop still does the polling, since that is where
the machine waits. But `sched/poll` asks about each sleep that ends, and
if it was a timer's, the message is delivered there and then and
`sched/poll` gives `#true`, which the loop takes to mean "go round
again". A timer's sleep belongs to its scheduler like any other ticket
(see I/O, below): one that ends while an inner `proc/run` is waiting is
kept, and sends when the outer loop next polls, which is the first moment
anything of the outer scheduler's could run.

**A timer belongs to whoever will read its message**, not to whoever set
it: `timed` is keyed by that process, and `sched/kill` cancels what it
finds there. Without that, a timer for a process that has ended would
hold up the end of the program until it fired. For the same reason the
loop asks `(sched/timers s)` before deciding that nothing is left to wait
for, and timers with nobody to tell are dropped at that moment and
before each collection.

**A timer names an address by slot**, as a monitor does, and does not keep
it alive.

**Why they moved.** The first version kept each timer in the loop's `io`
dictionary and in a field of its reader's record. Setting one and taking
it back were two trips through the loop and a good deal of list and
dictionary work, and `proc/ask-within` cost about 1,250 machine steps
against 294 for `proc/ask`. It cost 365 once they had moved, and 346 now
that the loop is written with `match`; and a process record is
back to five fields.

## I/O

A process that calls `(io/sleep 100)` performs `(proc/io (io/sleep 100))`. The
loop submits the request to the host's completion queue, gets a ticket, and
records `ticket → (pid . k)` in `io` and the ticket in the process's
record. The process is now parked: it is in neither the run queue nor a
mailbox.

When `sched/poll` returns that ticket, `proc/deliver` wakes the process
with the result. If the process was killed meanwhile, the ticket had
already been cancelled and removed.

The loop polls at two moments: without waiting, whenever `sched/run`
returns `poll`; and with no time limit, when the run queue is empty. The
second is the only time the program is idle.

**Every ticket has an owner.** There is one completion queue and there
can be more than one loop polling it, because a process may call
`proc/run`. The loop submits with `(sched/submit s request)` and polls
with `(sched/poll s ms)`, and the queue records which scheduler each
ticket is for. A loop is given only its own. What finishes for another is
set aside until that one polls, and a wait with no time limit ends when
nothing of the caller's own is outstanding. When a scheduler is freed,
whatever it still had outstanding is cancelled.

Before this the inner loop was handed whatever finished. A ticket it had
not submitted was not in its `io` dictionary, so it was dropped, and the
outer process waiting for it waited for ever: `(error deadlock ...)` at
best. In the browser the ticket was the next key press. `io/submit` and
`io/poll` remain for code with no scheduler; their tickets are nobody's,
and `io/poll` gives only those.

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
call `proc/run` itself, and the inner scheduler's queue, pids and I/O are
its own. To the outer scheduler the whole inner run is one long step of
that process: nothing else of the outer one runs until it returns.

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

Moving only the four hot effects of the time to Rust brought a message down to about 90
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

- **Cooperative unless given a share.** Then nothing interrupts a process
  that does not perform an effect. Nothing interrupts a builtin at all.
- **No selective receive.** `proc/recv` takes the oldest message; a reply
  is read at an address instead.
- **A timer for an address nobody holds** is only dropped once the
  collector has closed the address. If nothing else is left to run, the
  program waits for such a timer to end.
- **No links.** A process can be told of another's end with a monitor,
  but nothing ends one process because another did.
- **An inner scheduler blocks the outer one** while it runs, unless the
  outer gives a share, and always while it waits for I/O: its loop waits in `sched/poll`, which stops the whole
  machine. What the outer one was waiting for is kept for it, not lost.
- **An unknown effect is contained only when nothing is outside.** With a
  handler around `proc/run`, such as a `try`, the loop cannot tell whether
  that handler knows the effect, and passes it on. If it does not, the
  effect reaches the top and ends the program, as it would from anywhere.
- **A scheduler whose loop is killed is not freed** until the top-level
  form ends: a process that called `proc/run` and was killed during it
  leaves that inner scheduler, and what it was waiting for, behind.
- **A `try` between a process and the scheduler adds a hop** to every
  `proc/send` and `proc/recv` made inside it, because it must pass them outward by
  hand.

## Reading order

1. `src/sched.rs`: `sched_run` and `sched_dispatch` are steps 2 and 4
   above.
2. `lib/Process.slight`: `proc/loop`, then `proc/effect`.
3. `src/machine.rs`: `perform` and `resume`, for the segment switching.
