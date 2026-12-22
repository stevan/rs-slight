# rs-slight

A small Lisp built around first-class, one-shot continuations, with a heap
designed to stay small. It is the continuation-based core of
[ts-slight](https://github.com/stevan/ts-slight), rebuilt in Rust.

The repository is two packages. The library at the root is the whole
language and has no dependencies. `cli/` is the `slight` command: the
library plus a terminal and widgets, built on Ratatui and crossterm, and a
browser for looking at, trying out and editing whatever is loaded.

The machine has no built-in processes, scheduler or exceptions. It has three
control primitives, and those other things are written in the language on top
of them: `try` is a few lines of the Prelude, and the process scheduler is
`lib/Process.slight`, with its busiest paths in Rust. The browser and the
text editor are written in the language too.

Documentation:

- [docs/language.md](docs/language.md): the language and how to use it
- [docs/interpreter-design.md](docs/interpreter-design.md): how the
  interpreter works
- [docs/scheduler-design.md](docs/scheduler-design.md): how processes are
  built
- [docs/browser-design.md](docs/browser-design.md): how the browser is
  built
- [docs/records-design.md](docs/records-design.md): how records and
  generic functions are built
- [docs/next-session.md](docs/next-session.md): where the work stands and
  what comes next
- [editors/sublime](editors/sublime/README.md): a Sublime Text package
  that highlights `.slight` files

```
cargo run --release -- examples/ping-pong.slight
cargo run --release -- examples/ring.slight -- 1000 100
cargo run --release -- examples/io.slight
cargo run --release -- examples/shapes.slight
cargo run --release -- examples/account.slight
cargo run --release -- examples/keys.slight
cargo run --release -- examples/widgets.slight
cargo run --release -- examples/editor.slight -- some-file.txt
cargo run --release -- --browse examples/ring.slight
cargo run --release -- --stats examples/fib.slight
cargo run --release -- lib/Test.slight tests/slight/strings.slight
cargo run --release                 # a line-at-a-time REPL
cargo test
```

Flags: `--browse` opens the browser on the files after loading them,
`--stats` prints heap and collector figures on exit, `--profile` counts
machine steps by function (slowly) and prints the table, `--gc-stress`
collects before every step, and `--no-prelude` starts without the standard
library. Anything after `--` is given to the program as the list `@ARGV`.

## The language

| Form | Meaning |
|---|---|
| `(quote x)`, `'x`, `:name` | data; `:name` is a quoted symbol, and inside a quoted list just the symbol: `'(:fg :red)` is `(fg red)` |
| `(if test then [else])` | only `#false` and `()` are false |
| `(lambda (params) body ...)` | a closure |
| `(lambda name (params) body ...)` | a closure that can call itself as `name` |
| `(lambda (a b ...rest) body ...)` | extra arguments arrive as a list |
| `(do e1 e2 ...)` | sequence |
| `(let x value)`, `(define x value)` | the same word: at top level, a global; inside a body, binds `x` for the rest of the enclosing sequence |
| `(defun name (params) body ...)` | at top level, a global function; inside a body, a local one that can call itself, and those defined one after another can call each other |
| `(when test body ...)` | sugar for `if` with no else |
| `(cond (test body ...) ...)` | first true test wins |
| `(case topic (value body ...) ... (#true default ...))` | compares with `eq?` |
| `(match topic (pattern body ...) ...)` | first pattern that fits; binds the names in it |
| `(recv (pattern body ...) ...)` | `match` on the next message; one that fits nothing is dropped and the next taken |
| `(and a b ...)`, `(or a b ...)` | short-circuit; give the deciding value |
| `(fork body ...)` | `(proc/spawn (lambda () body ...))` |

The last seven are rewritten by the resolver: into `if`, `let` and `lambda`,
and for `match` and `recv` into a `match` operation of the machine's.

**Values.** Numbers, strings, symbols, booleans (`#true`, `#false`), `()`,
pairs, closures, builtins and continuations. There is no mutation: `let`
extends the environment, it never changes one. The global table is the only
thing that is ever overwritten.

**Numbers** are one type to a program. A whole value that fits in 31 bits is
stored inside the word itself; anything else is a boxed 64-bit float. Results
move between the two as needed, so `(/ 6 3)` is `2`, `(/ 1 2)` is `0.5`, and
integer overflow becomes a float instead of an error.

**Strings** are immutable UTF-8, indexed by character. Literals understand
`\n \t \r \e \" \\`.

**Names.** Every global lives in a namespace, the part of its name before
the slash, and the Prelude gives the most used ones a short name too:
`(map f xs)` is `(list/map f xs)`.

| Namespace | What is in it |
|---|---|
| `math/` | arithmetic and numeric functions; `math/PI` |
| `cmp/` | `== != < <= > >=`, `eq?`, `ne?`, `not` |
| `type/` | `type/of` and the predicates `nil? cons? str? num?` ... |
| `list/` | pairs, and `map filter remove grep foldl foldr length reverse append take skip nth find range` ... |
| `str/` | `len sub split join concat repeat index-of starts-with pad-start uc lc repr to-sym` ... |
| `dict/` | immutable maps: `get put del has? keys` |
| `io/` | `print pprint now localtime`, and `sleep slurp spew read-line` inside a process |
| `err/` | `try raise error?` |
| `ctl/` | `handle perform resume trace apply dotimes` |
| `code/` | `parse eval load reload gensym` |
| `proc/` | processes: `run spawn self parent send recv yield join kill detach address read after cancel ask reply monitor demonitor join-race join-any join-all` |
| `sys/` | the running system: `globals value source source-text edit-source doc alias private? users argv` |
| `test/` | `run is ok diag` (in `lib/Test.slight`) |
| `match/` | `match/fail`, what a `match` does when nothing fits; internal |
| `tty/` | the terminal and widgets (in the `slight` command) |
| `ui/` | a line input and a log, for building screens |
| `edit/` | a text editor as a component |
| `browser/` | the documentation browser |
| `sched/` | the host half of the scheduler; internal |

Short names exist for arithmetic and comparison, the type predicates, the
pair and list functions, `concat`, `print`, `pprint`, `handle`, `perform`,
`resume`, `apply`, `try` and `raise`. The process, string, dictionary and
I/O functions are always written in full.

`(alias new old)` makes a short name. It is another name for the same
global, not a copy, so redefining `list/map` is seen through `map`. A
program that defines its own `map` simply takes the short name back.

`defun-` and `define-` are `defun` and `define` for names that are an
implementation detail. They work the same; tools show them as private.

`slight --browse [files]` opens a browser on all of it: namespaces, names,
what uses each name, and its documentation and source, with a line at the
bottom for evaluating expressions and a transcript of what they give and
print. The documentation of a definition is the comment directly above it.

The source can be edited in place. Accepting an edit replaces the
definition in the running system, so that its callers use the new one from
their next call, and writes its file back to disk.

**Records and generic functions.** A record is a value with named slots,
made from a class with at most one parent, and never changed. A generic
function chooses a method by the classes of its arguments, more than one
of them if it likes, and a method can call the next most specific.

```lisp
(defrecord shape/any () (name))
(defrecord shape/circle (shape/any) (r))
(defrecord shape/rect (shape/any) (w h))

;; (shape/area s) is how much room a shape takes up.
(defgeneric shape/area (s))
(defmethod shape/area ((c shape/circle)) (* 3 (* (rec/get c :r) (rec/get c :r))))
(defmethod shape/area ((b shape/rect))   (* (rec/get b :w) (rec/get b :h)))

(shape/area (shape/rect "box" 2 3))          ; 6
(rec/with (shape/rect "box" 2 3) :w 10)      ; #<shape/rect "box" 10 3>
```

Four examples use them, and the tests check what each prints:

| | |
|---|---|
| `examples/shapes.slight` | classes, inheritance, methods, the next method, and a record that is never changed |
| `examples/collide.slight` | a method chosen by two arguments |
| `examples/expr.slight` | arithmetic as data: a new operation added without touching the classes, and a new class without touching the operations |
| `examples/account.slight` | something with state is a process, and what it knows is a record |

Differences from ts-slight worth knowing:

- `if` accepts any value as its test; ts-slight required a boolean.
- A closure does not see `let` bindings made after it was created.
- `foldl` and `foldr` are ordinary functions, so they can be passed around.
- `type-of` gives a symbol (`:num`, `:str`, `:cons`, ...), not a string.
- `apply` is a builtin and needs no `code/eval`.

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
- `(ctl/trace k)` gives the stack of a continuation that has not been resumed,
  as a list of strings, innermost first.

## Processes

`lib/Process.slight` is an Erlang-style process library built on the three
control primitives.

| Call | Meaning |
|---|---|
| `(proc/run thunk)` | run `thunk` as process 1, with everything it spawns; gives its value |
| `(proc/spawn thunk)`, `(fork body ...)` | start a process; gives its pid |
| `(proc/self)`, `(proc/parent)` | this process's pid, and its parent's |
| `(proc/send pid msg)` | put a message in a mailbox; never blocks |
| `(proc/recv)` | take the next message, waiting if there is none |
| `(recv (pattern body ...) ...)` | take the next message and match it; one that fits nothing is dropped |
| `(proc/yield)` | let the other runnable processes go first |
| `(proc/join pid)` | wait for a process; gives its value or raises its error |
| `(proc/join-race pids)` | wait for the first of several to end; gives `(pid result)` |
| `(proc/join-any pids)` | the value of the first of several to finish without failing |
| `(proc/join-all pids)` | the values of all of them, once all have finished |
| `(proc/kill pid)` | end a process, which may be the caller; a parent that kills its child keeps no result for it |
| `(proc/detach pid)` | say that nobody will join a child of the caller; gives its pid |
| `(proc/address)` | a new inbox that only the caller reads |
| `(proc/read address)` | take the next message sent to it, waiting if there is none |
| `(proc/after ms to msg)` | send `msg` to a pid or an address in `ms` milliseconds; gives a timer |
| `(proc/cancel timer)` | take a timer back; `#true` if it had not fired |
| `(proc/monitor pid [to])` | have `(exit pid result)` sent to the caller, or to a pid or address, when a process ends; gives a monitor |
| `(proc/demonitor monitor)` | stop a monitor; `#true` if it had not told yet |
| `(proc/ask pid msg)`, `(proc/reply to value)` | send `msg` with an address to answer at, and wait there for the answer; raises `(error ended pid)` if the process ends first |
| `(proc/ask-within ms pid msg)` | the same, raising `(error timeout pid)` after `ms` milliseconds |
| `(io/sleep ms)` | wait, while other processes run |
| `(io/slurp path)`, `(io/spew path data)` | read or write a whole file |
| `(io/read-line)` | a line of standard input, or `()` at the end |

```
(defun counter (n)
    (recv
        ((:add amount)  (counter (+ n amount)))
        ((:get from)    (proc/send from n) (counter n))
        ((:stop)        n)))

(proc/run (lambda ()
    (let c (fork (counter 0)))
    (proc/send c (list :add 5))
    (proc/send c (list :get (proc/self)))
    (print (proc/recv))                  ; 5
    (proc/send c (list :stop))
    (proc/join c)))                      ; 5
```

How it behaves:

- **Scheduling is cooperative, unless asked.** A process runs until it performs an
  effect. `proc/send`, `proc/recv` and `proc/yield` each give the other processes a turn,
  so processes that communicate share time fairly; one that loops without
  doing any of these holds everything up. `(proc/run thunk 4096)` stops a
  process that has taken 4,096 machine steps so that others get a turn.
- **State lives in the loop.** There is no mutation, so a process keeps its
  state in the arguments of its own recursion, as `counter` does.
- **Errors.** An uncaught error ends the process. Whoever joins it has the
  error raised in turn; if nobody is waiting, the process prints the error
  and its stack trace. An error in process 1 is raised by `proc/run`.
- **Results.** A finished process's result goes to whoever is joining it.
  If nobody is, its parent holds it until the parent joins or exits, so a
  result can be collected once, and only a parent can collect it late.
  A parent that never joins would hold each result for as long as it
  lives, about 77 bytes for a four-item list, so a `fork` whose value is
  thrown away (a form of a body other than the last) keeps no result, and
  nor does a child given to `proc/detach`.
- **Ending.** `proc/run` returns when nothing is left to run. Processes still
  waiting in `proc/recv` are dropped if process 1 has finished; if process 1 is
  itself stuck, `proc/run` raises `(error deadlock pids)`.
- **Addresses.** `proc/recv` takes the oldest message, whatever it is, so
  a process waiting for one reply could be handed something else. An
  address is a second inbox: what is sent to it is read only with
  `proc/read`, and `proc/recv` never sees it. `proc/ask` makes one, sends
  it along with the request, and reads the answer there. An address is
  never closed by hand: when nothing holds it any more, the collector
  frees it.
- **So is the end of a process.** `proc/monitor` asks for `(exit pid
  result)` to be sent when a process ends, `result` being `(ok value)` or
  `(error payload)`. Unlike `proc/join` it does not wait, raises nothing,
  and takes nothing away: the result is still there for whoever joins.
  `proc/ask` monitors the process it asks, to its reply address, so the
  answer and the news that there will be none arrive in one place.
- **Timers are messages.** `proc/after` does not wait; the message arrives
  like any other. A timer for a process that ends is dropped with it, so
  it does not keep the program running.
- **Other effects pass through.** An effect the scheduler does not know is
  performed again outside `proc/run`, and the answer is handed back.
- **I/O stops only the caller.** `io/sleep`, `io/slurp`, `io/spew` and `io/read-line`
  park the calling process until the host has an answer. A failure is
  raised in that process as `(error io "message")`. Killing a process that
  is waiting cancels its request. These calls only work inside `proc/run`.

The scheduler is in two parts.

- **`lib/Process.slight`** decides what spawning, exiting, joining,
  killing, failing and waiting for I/O mean. It is a loop that carries the
  process table as an argument, and it is where a process's parent, joiners
  and unclaimed children are kept.
- **`src/sched.rs`** holds the run queue and the mailboxes, and handles
  the ten effects that are performed constantly: `proc/send`, `proc/recv`,
  `proc/yield`, `proc/self`, `proc/address`, `proc/read`, `proc/monitor`,
  `proc/demonitor`, `proc/after` and `proc/cancel`.

They meet at one call. A scheduler value is callable and is installed as
the handler of every process. When a process performs one of the ten hot
effects, the handler updates the queue and resumes the next process
directly, and no Slight code runs. Any other effect comes back to the
Slight loop as `(pid effect k)`, the value of `(sched/run s)`.

The scheduler was first written entirely in Slight, and that version spent
nine machine steps in ten on scheduling. Moving the hot path made the ring
benchmark about ten times faster. The cost is that this one piece of state
is mutable and outside the language: it lives beside the heap, programs
reach it only through the `sched/` builtins, and the collector treats what
it holds as roots.

## Input and output

The machine never waits inside an operation. The host offers a completion
queue through four builtins:

| Call | Meaning |
|---|---|
| `(io/submit request)` | start an operation; gives a ticket at once |
| `(io/poll ms)` | the next finished `(ticket result)`, waiting at most `ms`; `()` if none; `#true` if what finished was a `proc/after` timer, which the scheduler has dealt with. `(io/poll ())` waits as long as anything is pending |
| `(io/cancel ticket)` | lose interest in a ticket |
| `(io/pending)` | how many tickets are outstanding |

Requests are `(io/sleep ms)`, `(io/slurp path)`, `(io/spew path data)` and
`(io/read-line)`. A result is `(ok value)` or `(error payload)`.

The scheduler keeps a dictionary from ticket to parked process. While any
ticket is outstanding it polls without waiting between turns; when no
process can run, it polls with no limit, and that is the only time the
program is idle.

On the host side timers sit in a heap and are fired by the poll itself, so
a thousand sleeping processes cost no threads. File and terminal reads
cannot be polled for readiness, so they run on up to four worker threads,
started on first use. Workers hand back plain Rust data, and only the
interpreter thread turns it into heap values, so the heap is never locked.

`(io/now)` gives milliseconds since 1970 and `(io/localtime)` a UTC date string;
both answer immediately.

## Fetching over HTTP

The `slight` command adds one more request, for a whole HTTP exchange:

```
(proc/run (lambda ()
    (match (net/fetch "https://example.com/")
        ((status headers body)
            (print status " " (net/header headers "content-type") " " (str/len body))))))
```

| Call | Meaning |
|---|---|
| `(net/fetch url)` | `(status headers body)`: a number, a list of `(name value)` with names in lower case, and a string |
| `(net/fetch url options)` | the same, with a dictionary: `:method`, `:headers`, `:body`, `:timeout` (ms, 30000), `:limit` (bytes of body, 10 MB), `:redirects` (10) |
| `(net/header headers name)` | one header's value, or `()` |

- **The host does the exchange**, with [ureq](https://github.com/algesten/ureq):
  the connection, TLS (rustls) checked against the system's certificates,
  redirects, gzip, and `HTTPS_PROXY` and `NO_PROXY` from the environment.
- **Any status is an answer**, 404 included. Failing to get one is raised
  as `(error io "url: message")`: no such host, a certificate that does
  not check, the time limit, a body over the limit.
- **A body must be UTF-8 text**, because there is no type for bytes yet.
  Anything else is raised as an error and not mangled.
- **It runs on the file workers**, so at most four exchanges are in
  flight, a fifth waits for one to end, and file reads queue behind them.
  A killed process's request is forgotten at once, but its thread is busy
  until the exchange ends or times out.
- **It triples the program**: 1.1 MB without, 3.3 MB with. It is the
  `net` feature of the `cli` package, on unless
  `cargo build --release --no-default-features`.
- **Adding a request of your own** is `vm.add_request(name, read)`: `read`
  copies the arguments out of the heap and gives `Request::Host` holding
  the work, which runs on a worker and answers in plain data.
  `cli/src/net.rs` is the worked example.

## The terminal

The `slight` command adds a screen a program can draw on. Drawing goes into
a buffer held by the host; `tty/flush` shows it, writing only the cells that
changed since the last flush.

| Call | Meaning |
|---|---|
| `(tty/open)`, `(tty/close)` | take over the screen and give it back |
| `(tty/with thunk)` | run `thunk` with the screen open; closes it however that ends |
| `(tty/size)` | `(cols rows)` |
| `(tty/put col row text [style])` | write at a position; clipped at the edges |
| `(tty/clear)`, `(tty/clear col row w h [style])` | blank the buffer, or a rectangle |
| `(tty/cursor col row)`, `(tty/cursor ())` | show the cursor there, or hide it |
| `(tty/widget col row w h description)` | draw a widget; gives the rectangle inside its border |
| `(tty/flush)` | show what has been drawn |
| `(tty/read)` | wait for the next event, while other processes run |

A style is a list such as `(bold (fg red))` or `((fg 208) (bg (rgb 0 0 40)))`.
Attributes are `bold dim italic underline reverse`; a colour is a name
(`red`, `bright-blue`, ...), a number from 0 to 255, or `(rgb r g b)`.

Events are data: `(key "a")`, `(key "c" ctrl)`, `(key enter)`,
`(key up shift)`, `(resize cols rows)`. A character key is a string and a
named key is a symbol.

```
(defun keyboard (ui) (proc/send ui (tty/read)) (keyboard ui))

(defun ui (count)
    (tty/clear)
    (tty/put 2 1 (concat "keys pressed: " count) '(bold))
    (tty/flush)
    (recv
        ((:key "q")  count)
        (_           (ui (inc count)))))

(proc/run (lambda ()
    (tty/with (lambda ()
        (let k (fork (keyboard (proc/parent))))
        (let n (ui 0))
        (proc/kill k)
        n))))
```

`examples/keys.slight` is a fuller version, with a clock ticking in a third
process.

### A text editor

`examples/editor.slight` is a working editor: it loads and saves files,
scrolls in both directions, and evaluates the line under the cursor as
Slight with ctrl-e. The editing is a component, `cli/lib/Edit.slight`,
which the browser uses as well; the example adds files, a status bar and a
message line in about 90 lines.

The document is a zipper: the lines above the cursor, the current line, and
the lines below. Every edit happens at the split, so a key press costs the
same anywhere in the file, and each one makes a new editor state that shares
nearly everything with the last. On a 50,000-line, 3.3 MB file a character
typed takes about 5,000 machine steps, most of them redrawing the screen,
and the whole program peaks at 20 MB resident.

How it fits together:

- **The program holds no handle to the screen.** It names positions and
  passes data. The buffer persists between flushes, so a program may redraw
  everything each time or only what changed; either way only differences
  reach the terminal.
- **Keys are a stream.** A host thread reads the keyboard and feeds an
  event stream; `tty/read` is an I/O request like `io/sleep`, so it parks only
  the process that calls it. Unread events are kept, and killing a process
  that is waiting for a key does not lose the next one.
- **Ctrl-c is an ordinary key**, since the terminal is in raw mode. Pressed
  twice within half a second it stops the program with a stack trace,
  which is the way out of a loop that never reads the keyboard.
- **The terminal is restored** when the program ends, fails or panics.
  Errors are printed after the screen has been given back; use `tty/with`
  so that a process which dies does so on the normal screen.

### Widgets

`tty/widget` has Ratatui draw into the same buffer, so widgets and
hand-drawn text share a frame. A widget is described as data, a kind
followed by options:

```
(let inside
    (tty/widget 0 0 30 8
        '(list (items ("ant" "bee" "cat"))
               (selected 1)
               (highlight-symbol "> ")
               (block (title "Pick one") (border-type rounded)))))

(tty/put (car inside) (+ (cadr inside) 4) "drawn by hand" '(dim))
(tty/flush)
```

| Kind | Options |
|---|---|
| `block` | `title` `title-bottom` `borders` `border-type` `padding` `style` `border-style` `title-style` |
| `paragraph` | `text` (a string or a list of lines) `wrap` `scroll` `align` `style` |
| `list` | `items` `selected` `highlight-style` `highlight-symbol` `style` |
| `table` | `rows` `header` `selected` `widths` `column-spacing` `highlight-style` `header-style` `style` |
| `gauge` | `ratio` `label` `style` `gauge-style` |
| `sparkline` | `data` `max` `style` |
| `tabs` | `titles` `selected` `divider` `highlight-style` `style` |

- Every kind but `block` also takes `(block ...)` to put a border round
  itself.
- **Widgets keep no state.** The program holds the selected row or the
  scroll position, in the arguments of its loop like everything else, and
  passes it in each time it draws. A list scrolls as far as it must to keep
  the selected row in view.
- **The return value is the space inside the border**, as
  `(col row width height)`, which is how a program draws inside a widget or
  nests one in another.
- A rectangle partly off the screen is not cut off: the widget is drawn
  whole in the part that is on screen.
- A misspelt option is an error, not ignored.

`cli/lib/Tty.slight` lists every option; `examples/widgets.slight` uses
most of the kinds.

A host adds builtins with `Vm::add_builtin` and event streams with
`vm.io.stream(name)`; `cli/src/tty.rs` is the worked example.

## Stack traces

An error nobody handles ends the run with a trace:

```
$ slight examples/trace.slight
ada: 95
examples/trace.slight: unhandled: (error not-a-number "eighty")
    in foldl (Prelude:36)
    in average (examples/trace.slight:4)
    in report (examples/trace.slight:7)
    in report-all (examples/trace.slight:13)
```

Each line is a call still waiting for an answer, innermost first. Repeated
entries are collapsed (`in count (t:4) x50000`), and a long trace is cut
after 24 lines.

A tail call is not waiting for anything, so it has no entry: in the trace
above `sum` is missing because it tail-calls `foldl`. That is the price of
tail calls running in constant space.

A handler receives the continuation, not a trace, so a supervisor that wants
to log where a process died calls `(ctl/trace k)` before dropping it.

Because the handler's return value becomes the value of the `handle` (or
`resume`) call, the handler `list` turns an effect into plain data:
`(payload k)`. A scheduler is then an ordinary loop that carries its run
queue as an argument. `examples/scheduler.slight` is 30 lines.

## How it works

```
text --reader--> data --resolver--> code --machine--> value
```

**Words.** Every value is one tagged 32-bit word: a small integer, an
immediate (symbol, boolean, `()`, builtin), or the index of a heap cell.

**Cells.** The heap is an array of two-word cells plus one metadata byte
each, nine bytes per cell. Pairs, environment links, closures, continuations,
frames, boxed floats, dictionaries, records and addresses are all built from them. One size means a free list
with no fragmentation and no compaction.

**Text.** Strings are the one variable-size value. Their bytes live in a
separate arena, and a string cell holds an offset and a length. Each arena
entry is a 4-byte owner index followed by the text, so a string costs its
bytes plus 13. The cell is the only thing that points at its bytes, which
lets the collector slide live text to the front of the arena and fix up one
cell per string. A burst of string allocation triggers a collection even
when cells are not short.

**Resolver.** Before anything runs, names are replaced by positions and
special forms by opcodes. No names exist at runtime. Resolved code is
allocated permanent: the collector neither frees nor scans it.

**Environments.** An environment is an immutable list of values, and a
variable reference means "skip n cells". A call evaluates the callee first
and then conses each argument straight onto the closure's captured
environment; when the last argument arrives, that list is the callee's
environment.

**Machine.** Two states, `Eval(expr, env)` and `Return(value)`, and five
frame kinds (if, sequence, let, define, call), plus a marker left where a
builtin fails. A clause of a `match` is one operation that sets a pattern
against a value, binds its names and goes on, with no frame. A local
function naming one defined beside it is one operation too: it makes that
function's closure over the environment they share. Frames are chains of cells on the heap, so recursion depth is
limited by memory, not by the Rust stack. Every call pops its frame before
the body runs, so tail calls take no space.

**Debug information.** Traces cost nothing while a program runs. A frame
already holds the code cell of the expression it is waiting on, because that
is how evaluation continues. Code is allocated with ever-increasing cell
indices, so three small tables sorted by index turn a cell into a function,
a file and a line: one entry per source text, one each time the line
changes, one per lambda. For the Prelude that is about 1 KB.

**Source.** The text of everything loaded that defines a global is kept,
with the span of each definition, so a definition can be shown, edited in
place and evaluated again. The comment above a definition is its
documentation, and every builtin carries a usage line and a description.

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
temporaries. A sweep steps over the blocks that code is kept in, so a
collection costs by what can be collected and not by how much is loaded.
`--gc-stress` collects before every step; the test suite runs each program
both ways and requires the same answer.

## Measurements

Release build on x86-64 Linux, one run each:

| | |
|---|---|
| Binary, with the terminal, widgets and browser | 1.05 MB |
| Resident memory at an idle REPL, all libraries loaded | 3.5 MB |
| The libraries, browser and editor included | about 7,700 cells (69 KB) of permanent code, 12 KB of debug tables |
| `fib 25` (5.6M steps) | 0.06 s; the heap does not grow beyond the libraries |
| 100,000 parked continuations | 10 cells (90 bytes) each |
| A record of five slots | 6 cells (54 bytes), asserted in the tests; the same five keys in a dictionary, 91 cells |
| A call of a generic function | the machine steps of a call of a plain one (asserted in the tests) |
| 1,000,000-iteration tail loop | the heap is no larger than after 1,000 iterations (asserted in the tests) |
| 16,000 turns of a loop that allocates a different amount each time, with the same data live throughout | the heap is within 512 cells of an idle machine's (asserted in the tests) |
| `proc/ask`, against a send and a `proc/recv` to the same process | 275 machine steps against 131 |
| `proc/ask-within` | 346 machine steps |
| A spawn, a join and an exit | 736 machine steps |
| A clause of a `match`, whatever its pattern | one machine step |
| `proc/join-all`, against `proc/join` on each in turn | about 240 machine steps more for each process |
| 1,000,000 addresses held at once | 48 bytes each, with the list that holds them |
| 1,000 processes asleep at once | 3.3 MB resident, one thread |
| 10 MB of strings built and dropped | arena back under 64 KB (asserted in the tests) |

The ring benchmark (`examples/ring.slight`) against the same program in
ts-slight:

| Actors, pings | Messages | rs-slight | ts-slight |
|---|---|---|---|
| 1,000, 100 | 100,000 | 0.12 s, 3.9 MB | 1.1 s, 139 MB |
| 10,000, 100 | 1,000,000 | 1.3 s, 8.2 MB | 9.6 s, 237 MB |
| 100,000, 10 | 1,000,000 | 2.8 s, 55.5 MB | 13.5 s, 898 MB |

Memory is peak resident. A message costs about 70 machine steps, nearly
all of them the program's own; it was about 90 before the actor was
written with `recv`. A process in the ring costs roughly 500
bytes, counting the room the collector keeps free. With the scheduler
written wholly in Slight the same three runs took 1.6, 17 and 30 seconds.

## Not here yet

- Macros.
- The source of methods in the browser. See
  [docs/records-design.md](docs/records-design.md).
- Reclaiming code. What `code/eval` compiles is permanent, like all code, so a
  program that evaluates fresh text forever grows.
- Adding, renaming or deleting a definition from the browser. See
  [docs/next-session.md](docs/next-session.md).
- Styled runs of text within a line, charts, scrollbars.
- Mouse events. Sockets. Reading a file in pieces.
- I/O outside `proc/run`: top-level code is not a process, so it cannot `io/sleep`.
- Links. Selective receive is not planned: addresses do its job.
- Small strings stored inside the cell. A one-character string currently
  costs 14 bytes.
- Tagged effects. `perform` goes to the nearest handler, so a handler that
  only wants some effects must pass the rest on by hand, as `try` does. Each
  such handler between a process and the scheduler adds a hop to every
  `proc/send` and `proc/recv`.
- A generational collector. Every collection re-marks everything live, so
  a program with a great deal of long-lived data pays for it repeatedly.
- Cloning a continuation (the explicit, pay-per-use route to multi-shot).
- Heap shrinking, and a hard heap limit.
- `no_std`, and a WebAssembly build. The library has no dependencies but
  uses `Vec`, `HashMap` and `String`, and `io.rs` uses threads and channels.
