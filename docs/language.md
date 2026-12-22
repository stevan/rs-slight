# The Slight language

Slight is a small Lisp. Its values are immutable, its functions are
closures, and its one unusual feature is that the rest of a computation can
be captured as a value and resumed later. Exceptions, generators and
processes are all built on that.

This guide covers the language and how to use it. For how the interpreter
works, see [interpreter-design.md](interpreter-design.md) and
[scheduler-design.md](scheduler-design.md).

In the examples, `; =>` shows the value of the form before it. Those
examples are run by the test suite.

## Contents

- [Running programs](#running-programs)
- [Syntax](#syntax)
- [Values](#values)
- [Definitions and bindings](#definitions-and-bindings)
- [Names and namespaces](#names-and-namespaces)
- [Functions](#functions)
- [Conditionals](#conditionals)
- [Lists](#lists)
- [Strings](#strings)
- [Dictionaries](#dictionaries)
- [Records and generic functions](#records-and-generic-functions)
- [Errors](#errors)
- [Effects and continuations](#effects-and-continuations)
- [Processes](#processes)
- [Input and output](#input-and-output)
- [The terminal](#the-terminal)
- [Code as data](#code-as-data)
- [Testing](#testing)
- [Looking around](#looking-around)
- [When something goes wrong](#when-something-goes-wrong)
- [Things that may surprise you](#things-that-may-surprise-you)

## Running programs

```
cargo build --release              # the binary is target/release/slight

slight program.slight              # run a file
slight a.slight b.slight           # run several, in order, in one machine
slight program.slight -- 10 "x"    # arguments after -- arrive in @ARGV
slight                             # a prompt: one line in, one value out
```

| Flag | Effect |
|---|---|
| `--stats` | print step, heap and collector figures on exit |
| `--profile` | count machine steps by function and print the table; slow |
| `--gc-stress` | collect before every step; very slow, for finding collector bugs |
| `--no-prelude` | start without the standard library and the process library |
| `--browse` | after loading the files, open the documentation browser |

Files conventionally end in `.slight`. Each top-level form is read, run to
completion, and then the next is read.

`@ARGV` is a list. An argument that looks like a number is a number;
anything else is a string.

## Syntax

```lisp
42  -7  3.14            ; numbers
"text\n"                ; a string; \n \t \r \e \" \\ are understood
name  list?  proc/send  ; symbols: any run of characters without spaces or ( ) ' " ;
#true  #false           ; booleans (also #t and #f)
()                      ; the empty list, also called nil
(f a b)                 ; a list; evaluated, it is a call
'x                      ; the same as (quote x)
:x                      ; also (quote x): a symbol used as a name for itself
'(:x :y)                ; inside a quote it is just the symbol: the list (x y)
; from a semicolon to the end of the line is a comment
```

Evaluating a list calls its first element with the rest as arguments, unless
the first element is one of the special forms described below.

```lisp
(+ 1 2)                 ; => 3
'(+ 1 2)                ; => (+ 1 2)
:red                    ; => red
(list :a "b" 3)         ; => (a "b" 3)
```

## Values

| Type | `type-of` | Notes |
|---|---|---|
| number | `num` | one type; see below |
| string | `str` | immutable, UTF-8, indexed by character |
| symbol | `sym` | compared by identity; cheap |
| boolean | `bool` | `#true` and `#false` |
| nil | `nil` | `()`, the empty list |
| pair | `cons` | lists are chains of pairs |
| function | `lambda` | a closure |
| builtin | `builtin` | a function supplied by the host |
| continuation | `continuation` | the rest of a computation |
| dictionary | `dict` | an immutable map |

Nothing can be changed in place. Every operation that seems to change a
value gives a new one.

**Numbers.** There is one number type. Whole values are exact up to about a
billion; beyond that, and for fractions, numbers are 64-bit floats.

```lisp
(/ 6 3)                 ; => 2
(/ 1 2)                 ; => 0.5
(+ 0.5 0.5)             ; => 1
(* 100000 100000)       ; => 10000000000
```

Arithmetic takes exactly two arguments: `+ - * / %`, and `max min pow`.
One-argument functions are `abs sqrt exp sin cos tan floor ceil round
trunc`. `(rand n)` gives a whole number from 0 to n-1, and `PI` is defined.

**Truth.** Only `#false` and `()` count as false. Everything else is true,
including `0` and `""`.

```lisp
(if 0 :yes :no)         ; => yes
(if () :yes :no)        ; => no
(not ())                ; => #t
```

**Equality and order.** `eq?` and `ne?` compare any two values by
structure. `== != < <= > >=` compare two numbers, two strings or two
booleans, and it is an error to mix them.

```lisp
(eq? (list 1 "a") (list 1 "a"))   ; => #t
(== "a" "a")                      ; => #t
(< "apple" "banana")              ; => #t
```

Predicates: `nil? atom? list? cons? sym? str? num? bool? lambda? builtin?
callable? continuation? true? false?`, and `literal?` for numbers, strings
and booleans.

## Definitions and bindings

`let` and `define` are the same word: `(let name value)` gives a value a
name. `defun` does it for a function. Where the form is written decides
how long the name lasts.

**At top level** the name is a global. A global can be redefined, and
functions find each other through the global table, so order of definition
does not matter. The form's own value is the name.

```lisp
(define greeting "hello")
(let times 3)
(defun shout (s) (concat (str/uc s) "!"))
(shout greeting)        ; => "HELLO!"
times                   ; => 3
(let times 4)           ; => times
```

**Inside a body** the name lasts for the rest of the sequence the form is
in: the rest of a function body, a `do`, or a clause. Nothing outside can
see it.

```lisp
(defun area (w h)
    (let a (* w h))
    (define label (concat w " by " h))
    (list label a))
(area 3 4)              ; => ("3 by 4" 12)
```

A later binding of the same name hides the earlier one; it does not change
it. A function made in between still has the earlier one.

```lisp
(defun both ()
    (let x 1)
    (let f (lambda () x))
    (let x 2)
    (list x (f)))
(both)                  ; => (2 1)
```

A name can only be used after the form that binds it. Code that uses one
before, when no global has that name, is refused when it is loaded:

```lisp
(try (lambda ()
        (code/eval '(defun early ()
                        (let show (lambda () size))
                        (let size 1)
                        (show))))
     caddr)   ; => "size is bound later in this body; code before it cannot see it"
```

`show` is made before `size` has a value, and nothing is ever added to
what a function captured, so it could not work. Put the `let` first.

`do` runs forms in order and gives the value of the last. A `do` at top
level is still top level: a `let` in it makes a global. The body of
anything else there, a `when` for one, is a body, and a `let` in it ends
with it.

```lisp
(do (let width 80) (let height 24))
(when (> width 40) (let wide #true) wide)        ; => #t
(list width height)                              ; => (80 24)
(try (lambda () wide) cadr)                      ; => unbound
```

## Names and namespaces

Every global has a namespace: the part of its name before the slash.
`str/len` is in `str`, `list/map` in `list`, `proc/send` in `proc`. This is
a naming convention and nothing more; there is no import and no module.

| Namespace | What is in it |
|---|---|
| `math/` | arithmetic and numeric functions |
| `cmp/` | comparison and equality |
| `type/` | `type/of` and the type predicates |
| `list/` | pairs and lists |
| `str/` | strings |
| `dict/` | dictionaries |
| `io/` | printing, time, files |
| `err/` | errors |
| `ctl/` | effects and control |
| `code/` | reading and evaluating code |
| `proc/` | processes |
| `sys/` | the running system |
| `test/` | the test library |
| `tty/` | the terminal |

Writing `(list/map math/inc (list/list 1 2 3))` would be tiresome, so the
standard library gives the most used names a short form:

```lisp
(map inc (list 1 2 3))                    ; => (2 3 4)
(list/map math/inc (list/list 1 2 3))     ; => (2 3 4)
```

There are short names for arithmetic and comparison, the type predicates,
the pair and list functions, and `concat`, `print`, `pprint`, `handle`,
`perform`, `resume`, `apply`, `try`, `raise` and `error?`. The string,
dictionary, process and I/O functions are always written in full. This
guide uses the short names where they exist.

**Aliases.** A short name is made with `alias`, at top level:

```lisp
(defun shape/area (w h) (* w h))
(alias area shape/area)
(area 3 4)                                ; => 12
```

An alias is another name for the same global, not a copy. Redefine the
original and the alias follows:

```lisp
(defun shape/area (w h) (* w h))
(alias area shape/area)
(defun shape/area (w h) :redefined)
(area 3 4)                                ; => redefined
```

Defining something under a name that is an alias takes the name back. The
original is untouched, and code that used the short name before the
definition keeps meaning what it meant then.

```lisp
(defun take (n) (list :my-own-take n))
(take 3)                                  ; => (my-own-take 3)
(list/take 1 (list :a :b))                ; => (a)
```

**Private names.** `defun-` and `define-` work exactly as `defun` and
`define`, and record the name as private: part of how a library works, not
something to call from outside. Nothing enforces it. Tools such as the
browser mark private names.

```lisp
(defun- shape/check (n) (if (< n 0) (raise :negative) n))
(defun shape/square (n) (* (shape/check n) (shape/check n)))
(shape/square 4)                          ; => 16
(sys/private? :shape/check)               ; => #t
```

**Documentation.** The comment directly above a definition is its
documentation. A blank line between them breaks the connection.

```lisp
;; (shape/double n) is twice n.
(defun shape/double (n) (* 2 n))
(sys/doc :shape/double)                   ; => "(shape/double n) is twice n."
```

## Functions

```lisp
(lambda (x) (* x x))                 ; an anonymous function
((lambda (x) (* x x)) 5)             ; => 25

(defun adder (n) (lambda (x) (+ x n)))
((adder 3) 4)                        ; => 7
```

A function body is a sequence, so it can contain `let`s and several forms.

**Rest parameters.** A final parameter written `...name` receives any
further arguments as a list.

```lisp
(defun tag (name ...items) (list name (length items) items))
(tag :a 1 2 3)                       ; => (a 3 (1 2 3))
(tag :b)                             ; => (b 0 ())
```

**Local functions.** A `defun` inside a body makes a function that exists
only there. It can call itself, and it sees the names bound before it.

```lisp
(defun count-down (n)
    (defun go (i acc) (if (> i n) acc (go (inc i) (cons i acc))))
    (go 1 ()))
(count-down 4)                       ; => (4 3 2 1)
```

Local functions written one after another, with nothing between them, are
a group: each can use every other, whichever comes first, to call it or to
hand it to something.

```lisp
(defun parity (n)
    (defun even? (n) (if (== n 0) :even (odd? (dec n))))
    (defun odd? (n) (if (== n 0) :odd (even? (dec n))))
    (even? n))
(parity 7)                           ; => odd

(defun squares (xs)
    (defun all (xs) (map square xs))
    (defun square (x) (* x x))
    (all xs))
(squares (list 1 2 3))               ; => (1 4 9)
```

Any other form between two local functions ends the group. Those after it
see those before it, as they see any name bound before them, but not the
other way round:

```lisp
(defun report (n)
    (defun double (x) (* 2 x))
    (let limit (double n))
    (defun clip (x) (if (> x limit) limit (double x)))
    (list (clip 1) (clip n)))
(report 3)                           ; => (2 6)

(try (lambda ()
        (code/eval '(defun broken ()
                        (defun first () (second))
                        (let between 1)
                        (defun second () between)
                        (first))))
     caddr)   ; => "second is bound later in this body; code before it cannot see it"
```

An anonymous function can also be given a name for calling itself:

```lisp
((lambda fact (n) (if (== n 0) 1 (* n (fact (dec n))))) 5)   ; => 120
```

**Loops are recursion.** There is no loop construct. A function that calls
itself as its last act runs in constant space, however many times round.

```lisp
(defun sum-to (n acc) (if (== n 0) acc (sum-to (dec n) (+ acc n))))
(sum-to 100000 0)                    ; => 5000050000
```

Recursion that is not in tail position is limited only by memory, not by a
stack size.

`(apply f args)` calls a function with a list of arguments.

```lisp
(apply + (list 1 2))                 ; => 3
```

## Conditionals

```lisp
(if (> 3 2) :bigger :smaller)        ; => bigger
(if #false :never)                   ; => ()

(when (> 3 2) :first :second)        ; => second

(defun sign (n)
    (cond
        ((< n 0)  :negative)
        ((== n 0) :zero)
        (#true    :positive)))
(sign -5)                            ; => negative

(defun describe (x)
    (case x
        (:a     "the symbol a")
        (1      "the number one")
        ("s"    "the string s")
        (#true  "something else")))
(describe "s")                       ; => "the string s"
(describe 99)                        ; => "something else"
```

- `when` is an `if` with no else and a body of several forms.
- `cond` tries each test in turn. A final `#true` clause is the default.
- `case` compares its subject with each clause's value using `eq?`.
- `and` and `or` stop early and give the value that decided them.

```lisp
(and 1 2 3)                          ; => 3
(and 1 #false 3)                     ; => #f
(or #false () 7)                     ; => 7
```

### Matching

`match` chooses a clause by the shape of a value, and names the parts.

```lisp
(defun area (shape)
    (match shape
        ((:circle r)        (* 3 (* r r)))
        ((:rect w h)        (* w h))
        ((:square side)     (* side side))
        (_                  0)))
(area '(rect 3 4))                   ; => 12
(area '(circle 2))                   ; => 12
(area "nonsense")                    ; => 0
```

The clauses are tried in order, and the first whose pattern fits is taken.
A pattern is one of:

| Pattern | Fits |
|---|---|
| `_` | anything, and binds nothing |
| `name` | anything, and binds it to `name` |
| `5`, `"text"`, `#true`, `()` | that value |
| `:tag`, `'name`, `'(1 2)` | that quoted data, compared whole with `eq?` |
| `^name` | whatever the variable `name` holds, compared with `eq?` |
| `(p1 p2 ...)` | a list of exactly that many items, each fitting its pattern |
| `(p1 p2 ...rest)` | a list of at least that many; `rest` is bound to what is left |
| `(space/class p1 p2 ...)` | a record of that class, each slot fitting its pattern: see [Records](#records-and-generic-functions) |

```lisp
(defun sum (numbers)
    (match numbers
        (()              0)
        ((n ...others)   (+ n (sum others)))))
(sum '(1 2 3 4))                     ; => 10

(match '(move (3 4) fast)
    ((:move (x y) _)  (list x y)))   ; => (3 4)

(match '(1 2 3)
    ((a b)       :two)
    ((a b c)     :three))            ; => three
```

- Patterns nest to any depth.
- A name is bound for its own clause's body and nowhere else. It can be
  bound once in a pattern; to ask that two parts be equal, bind both and
  compare them in the body.
- A bare name always binds. To compare with the value of a variable,
  write `^name`:

  ```lisp
  (defun price (item table)
      (match table
          (()                      :unknown)
          (((^item cost) ..._)     cost)
          ((_ ...rest)             (price item rest))))
  (price :tea '((coffee 3) (tea 2)))    ; => 2
  (price :milk '((coffee 3) (tea 2)))   ; => unknown
  ```

  `^name` means what `name` would mean as an expression at that place: a
  local variable or a global, from outside the match. A pattern cannot
  both bind a name and ask for it, and a variable that does not exist is
  the error `(error unbound name)` when the clause is tried.
- If no clause fits, the error `(error no-match value)` is raised. End
  with a `_` clause to make that impossible.
- There are no guards. Match the shape, and test the rest in the body.
  `^name` covers the commonest test, equality with something already
  known.
- A clause's body is in tail position, so a function that loops through
  `match` runs in constant space.
- It costs less than the same thing written by hand. A clause is tried
  in one machine step, whatever its pattern: a match on `(:add amount)`
  is 3 steps where `case` on the `car` with `cadr` for the amount is 22,
  and a loop over a list is 17 steps an item where one written with
  `car` and `cdr` is 30.

A process's loop reads well as a match on its next message:

```lisp
(defun counter (n)
    (match (proc/recv)
        ((:add amount)  (counter (+ n amount)))
        ((:get to)      (proc/reply to n) (counter n))
        (:stop          n)))

(proc/run (lambda ()
    (let c (fork (counter 0)))
    (proc/send c '(add 5))
    (proc/send c '(add 10))
    (let seen (proc/ask c '(get)))
    (proc/send c :stop)
    (list seen (proc/join c))))
; => (15 15)
```

A message that fits no clause ends such a process with `no-match`. A
final `(_ (counter n))` clause ignores what it does not understand.
`recv`, under Processes, is a match on the next message that does that
for you.

## Lists

```lisp
(cons 1 (list 2 3))                  ; => (1 2 3)
(car (list 1 2 3))                   ; => 1
(cdr (list 1 2 3))                   ; => (2 3)
(cadr (list 1 2 3))                  ; => 2
```

`head` and `tail` are other names for `car` and `cdr`. There are also
`cddr` and `caddr`.

The standard library, written in Slight (`lib/Prelude.slight`):

```lisp
(map inc (list 1 2 3))                           ; => (2 3 4)
(filter (lambda (x) (> x 1)) (list 1 2 3))       ; => (2 3)
(remove (lambda (x) (> x 1)) (list 1 2 3))       ; => (1)
(foldl 0 + (list 1 2 3))                        ; => 6
(foldr () cons (list 1 2 3))                    ; => (1 2 3)
(length (list :a :b))                            ; => 2
(reverse (list 1 2 3))                           ; => (3 2 1)
(append (list 1 2) (list 3))                     ; => (1 2 3)
(take 2 (list 1 2 3))                            ; => (1 2)
(skip 2 (list 1 2 3))                            ; => (3)
(nth 1 (list :a :b :c))                          ; => b
(find (lambda (x) (> x 1)) (list 1 2 3))         ; => 2
(member? 2 (list 1 2 3))                         ; => #t
(range 1 5 1)                                    ; => (1 2 3 4 5)
(sum (list 1 2 3))                               ; => 6
```

`filter` keeps what its function says yes to and `remove` drops it; `grep`
is another name for `filter`. `map`, `filter` and `remove` call their
function on the items in order. `foldl` calls
`(f acc x)` from the left and runs in constant space; `foldr` calls
`(f x acc)` from the right.

`(dotimes start end f)` calls `(f i)` for each `i` from `start` up to but
not including `end`.

Association lists, for small tables:

```lisp
(define table (assoc :b 2 (assoc :a 1 ())))
(lookup :b table)                    ; => 2
(lookup :z table)                    ; => not-found
```

## Strings

Strings are indexed by character, starting at 0.

```lisp
(concat "n = " 42 ", " :sym)         ; => "n = 42, sym"
(~ "foo" "bar")                      ; => "foobar"
(str/len "héllo")                    ; => 5
(str/sub "hello" 1 3)              ; => "el"
(str/split "a,b,c" ",")              ; => ("a" "b" "c")
(str/join ", " (list "a" "b"))       ; => "a, b"
(str/index-of "hello" "l")               ; => 2
(str/starts-with "hello" "he")           ; => #t
(str/pad-start "7" 3 "0")                ; => "007"
(str/uc "abc")                           ; => "ABC"
(str/format-num 7 3 "0")                 ; => "007"
(str/repr (list 1 "two"))            ; => "(1 \"two\")"
```

- `concat` takes any number of values of any type and joins them as text.
  `~` joins exactly two strings.
- `str/repr` gives the text a value would be written as, quotes included.
- Also: `lc str/repeat str/last-index-of str/ends-with str/pad-end hex`.
- A string too long to hold, asked of `str/repeat` or the padding
  functions, is `(error too-long n)`.
- `(str/split-at s i)` gives the two halves. `(str/splice-at s i text)`
  inserts text at `i`; with `()` in place of the text it deletes the
  character before `i`.

## Dictionaries

A dictionary maps keys to values. Keys are integers, symbols or booleans.
The empty dictionary is `()`, and every update gives a new dictionary that
shares almost all of its structure with the old one.
`(dict/with d key value ...)` changes several keys at once.

```lisp
(define d (dict/put (dict/put () :a 1) :b 2))
(dict/get d :a :none)                ; => 1
(dict/get d :z :none)                ; => none
(dict/has? d :b)                     ; => #t
(dict/keys (dict/del d :a))          ; => (b)
(dict/get d :a :none)                ; => 1
```

The last line shows that `dict/del` did not change `d`.

Use a dictionary when a table is large or keyed by number; an association
list is simpler for a handful of entries.

## Records and generic functions

A record is a value with named slots, made from a class. Like everything
else it is never changed: `rec/with` gives another record.

`(defrecord name (parent) (slot ...))` defines a class, and the class is a
function that makes records: call it with a value for each slot, in order.
A class with no parent is written with `()` where the parent goes.

```lisp
(defrecord shape/any () (name))
(defrecord shape/circle (shape/any) (r))
(defrecord shape/rect (shape/any) (w h))
(define b (shape/rect "box" 2 3))
b                                    ; => #<shape/rect "box" 2 3>
(rec/get b :h)                       ; => 3
(rec/with b :w 10 :h 1)              ; => #<shape/rect "box" 10 1>
b                                    ; => #<shape/rect "box" 2 3>
(eq? b (shape/rect "box" 2 3))       ; => #t
(rec/slots :shape/rect)              ; => (name w h)
(rec/values b)                       ; => ("box" 2 3)
```

A class has at most one parent, and its slots come after its parent's.
Every value has a class, records or not, and `type/is?` asks whether a
value is of a class or of one that inherits from it.

```lisp
(defrecord shape/any () (name))
(defrecord shape/rect (shape/any) (w h))
(define b (shape/rect "box" 2 3))
(type/class b)                       ; => shape/rect
(rec/ancestors b)                    ; => (shape/rect shape/any record any)
(type/is? b :shape/any)              ; => #t
(map type/class (list 1 "s" :s () (list 1) car))   ; => (num str sym nil cons builtin)
(type/is? () :list)                  ; => #t
(type/is? car :function)             ; => #t
```

The classes of other values are the names `type/of` gives, with three
over them: `list` over `cons` and `nil`; `function` over `lambda`,
`builtin`, `generic` and `class`; and `any` over everything.

`match` takes a record apart with a pattern that looks like the call that
makes one: the class, and a pattern for each slot.

```lisp
(defrecord shape/any () (name))
(defrecord shape/circle (shape/any) (r))
(defrecord shape/rect (shape/any) (w h))

(defun shape/size (s)
    (match s
        ((shape/circle _ r)   (* 2 r))
        ((shape/rect _ w h)   (list w h))
        ((shape/any name)     name)))
(map shape/size (list (shape/circle "dot" 2) (shape/rect "box" 2 3) (shape/any "blob")))   ; => (4 (2 3) "blob")

(match (shape/rect "box" 2 3) ((shape/any name) name))              ; => "box"
(match (shape/rect "box" 2 3) ((shape/any name ...more) more))      ; => (2 3)
(match '(shape/any "box") ((shape/any name) name) (_ :not-a-record))   ; => not-a-record
(try (lambda () (match 5 ((shape/rect w h) w))) cadr)               ; => arity
```

- The class must have a namespace. A list pattern whose first name has a
  `/` in it, `(shape/rect ...)`, is for a record; one whose first name has
  none, `(point x y)`, is for a list and binds `point`. So a class to be
  used in `match` needs a name like `geo/point`.
- A pattern for a class fits a record of any class that inherits from it.
  It has a pattern for each of its own class's slots, and the slots the
  other adds are passed over. So put the more particular class first.
- `(shape/rect ..._)` asks only what class it is. `...rest` is a list of
  the slots left, those an inheriting class adds included.
- The wrong number of patterns is the error `(error arity class)` when the
  clause is tried, whatever the value. A name that is not defined is
  `unbound`, and one that is not a class is `not-a-class`.
- A record made before its class was defined again fits only if the slots
  the class has now are the first ones the record has, in the same order.

A generic function is one name for several functions, its methods, and
chooses among them by the classes of its arguments.
`(defgeneric name (parameter ...))` defines one, and the comment above it
is its documentation. `(defmethod name ((parameter class) ...) body ...)`
gives it a method for arguments of those classes.

```lisp
(defrecord shape/any () (name))
(defrecord shape/circle (shape/any) (r))
(defrecord shape/rect (shape/any) (w h))

;; (shape/area s) is how much room a shape takes up.
(defgeneric shape/area (s))
(defmethod shape/area ((c shape/circle)) (* 3 (* (rec/get c :r) (rec/get c :r))))
(defmethod shape/area ((b shape/rect))   (* (rec/get b :w) (rec/get b :h)))

(shape/area (shape/rect "box" 2 3))  ; => 6
(map shape/area (list (shape/circle "dot" 2) (shape/rect "box" 2 3)))   ; => (12 6)
(try (lambda () (shape/area 5)) cdr) ; => (no-method (shape/area num))
(sys/doc :shape/area)                ; => "(shape/area s) is how much room a shape takes up."
```

A parameter written as a name alone is of the class `any`. Of the methods
that apply, the one called is the most specific: the one whose class is
nearest the argument's own. In its body `(next-method argument ...)` calls
the next most specific, and the arguments are given again.

```lisp
(defrecord shape/any () (name))
(defrecord shape/rect (shape/any) (w h))
(defrecord shape/square (shape/rect) ())

(defgeneric describe (x))
(defmethod describe (x)                (list :a-thing))
(defmethod describe ((s shape/any))    (cons (rec/get s :name) (next-method s)))
(defmethod describe ((s shape/square)) (cons :square (next-method s)))

(describe (shape/square "tile" 4 4)) ; => (square "tile" a-thing)
(describe (shape/rect "box" 2 3))    ; => ("box" a-thing)
(describe 42)                        ; => (a-thing)
```

A generic function chooses by every parameter it is defined with, up to
four, not counting a rest parameter. The first decides first: a method
nearer in its first class comes before one nearer in its second.

```lisp
(defrecord a () ())
(defrecord b (a) ())
(defgeneric meet (x y))
(defmethod meet ((x a) (y a)) (list :a-a))
(defmethod meet ((x b) (y a)) (cons :b-a (next-method x y)))
(defmethod meet ((x a) (y b)) (cons :a-b (next-method x y)))
(meet (b) (b))                       ; => (b-a a-b a-a)
(meet (a) (b))                       ; => (a-b a-a)
```

Defining a class again with other slots makes a new version of it under
the same name. A record made before is of the old version: its slots are
read by name as they were, and methods for the class apply to it still.
Defining a generic function again keeps its methods, and a method for the
same classes as one it has takes that one's place.

The three forms are written with functions, which a program can call
itself. `(rec/define name parent slots)` gives a class,
`(gen/define name n)` a generic function that chooses by its first `n`
arguments, and `(gen/add generic classes function)` adds a method. There
the function's first parameter is the methods after it, and
`(gen/next next argument ...)` is what `next-method` becomes.

```lisp
(define point (rec/define :point () '(x y)))
(define total (gen/define :total 1))
(gen/add total '(point) (lambda (next p) (+ (rec/get p :x) (rec/get p :y))))
(gen/add total '(list)  (lambda (next xs) (if (nil? xs) 0 (+ (total (car xs)) (total (cdr xs))))))
(total (list (point 1 2) (point 3 4)))    ; => 10
(gen/methods total)                       ; => ((point) (list))
```

- `defrecord` and `defgeneric` are for the top level, as `alias` is.
  `defrecord-` and `defgeneric-` make private names. A `defmethod` may be
  anywhere, but the generic function must already be defined.
- A record costs one cell and one for each slot; a dictionary with the
  same five keys, fifteen times as much. Use a record for a few named
  things, and a dictionary for a table.
- A record is written `#<class value ...>`, and cannot be read back.
- A record is not a dictionary key.
- The browser shows a class and a generic function with their comment
  and source, but not the methods' source yet.
- [records-design.md](records-design.md) says how this is built.
- `examples/shapes.slight`, `collide.slight`, `expr.slight` and
  `account.slight` are complete programs. The last shows the way to
  something that changes: a process that holds a record, and at each
  message carries on with another.

## Errors

An error is a list: `(error kind detail)`. The machine raises them for
mistakes such as calling something that is not a function.

`(try thunk on-error)` runs `thunk`. If an error is raised inside it,
`on-error` is called with the error, and its value is the result.

```lisp
(try (lambda () (car 5)) (lambda (e) e))          ; => (error not-a-pair 5)
(try (lambda () (+ 1 2)) (lambda (e) :failed))    ; => 3
(try (lambda () (raise :my-reason)) caddr)        ; => my-reason
```

`(raise x)` raises `(error raised x)`. `(error? x)` tests whether a value
is an error list.

Kinds the machine raises include `unbound`, `not-callable`, `arity`,
`not-a-pair`, `not-a-number`, `not-a-string`, `not-comparable`, `syntax`,
`io` and `dead-continuation`. The list functions raise `not-a-list` for
something that is not one, and `take` and `skip` raise `list-too-short`
with how many items were missing. A `match` that nothing fits raises
`no-match`.

```lisp
(try (lambda () (map inc 5)) (lambda (e) e))        ; => (error not-a-list 5)
(try (lambda () (take 3 '(1))) (lambda (e) e))      ; => (error list-too-short 2)
```

An error that nothing catches ends the program with a stack trace; see
[When something goes wrong](#when-something-goes-wrong).

## Effects and continuations

`try` is not built in. It is written with three primitives, and so are
generators and processes.

| Call | Meaning |
|---|---|
| `(handle thunk handler)` | run `thunk`; if it performs, call `handler` |
| `(perform payload)` | stop here and call the nearest handler with `(payload k)` |
| `(resume k value)` | carry on from where `perform` was called, giving it `value` |

`k` is a continuation: everything the thunk still had left to do.

```lisp
;; The handler answers the question and the body carries on.
(handle (lambda () (+ 1 (perform :how-many)))
        (lambda (payload k) (resume k 41)))       ; => 42

;; The handler declines to resume: the rest of the body is abandoned.
(handle (lambda () (+ 1 (perform :how-many)))
        (lambda (payload k) (list :gave-up payload)))   ; => (gave-up how-many)
```

Things to know:

- **The handler's value is the value of the `handle` call.** If the thunk
  finishes without performing, `handle` gives the thunk's value.
- **A continuation can be resumed once.** A second `resume` raises
  `dead-continuation`.
- **The handler stays installed** when a continuation is resumed, so the
  body can perform again and reach the same handler.
- **`perform` reaches the nearest handler.** A handler that only wants some
  payloads passes the others outward by performing them again and resuming
  with the answer. `try` does exactly this for anything that is not an
  error:

```
(defun try (thunk on-error)
    (handle thunk
        (lambda (eff k)
            (if (error? eff)
                (on-error eff)
                (resume k (perform eff))))))
```

### A generator

Because the handler's value becomes the value of `handle` and of `resume`,
the builtin `list` makes a useful handler: it turns a `perform` into the
plain data `(payload k)`.

```lisp
(defun numbers-from (n)
    (perform (list :yield n))
    (numbers-from (inc n)))

;; Run a generator until its next yield: gives ((proc/yield n) k).
(defun start (thunk) (handle thunk list))
(defun next  (event) (resume (cadr event) ()))
(defun value (event) (cadr (car event)))

(defun first-n (n event)
    (if (== n 0) ()
        (cons (value event) (first-n (dec n) (next event)))))

(first-n 5 (start (lambda () (numbers-from 10))))   ; => (10 11 12 13 14)
```

The generator is infinite; the consumer simply stops asking.

## Processes

A process is an independent thread of execution with a mailbox. Processes
share nothing and communicate by sending each other messages.

| Call | Meaning |
|---|---|
| `(proc/run thunk)` | run `thunk` as process 1 with everything it starts; gives its value |
| `(proc/run thunk share)` | the same, stopping any process that takes more than `share` steps in one turn |
| `(proc/spawn thunk)` | start a process; gives its pid |
| `(fork body ...)` | the same, for a body written in place |
| `(proc/self)`, `(proc/parent)` | this process's pid, and its parent's |
| `(proc/send pid msg)` | put a message in a mailbox; never waits; gives `msg` |
| `(proc/recv)` | take the next message, waiting if there is none |
| `(recv (pattern body ...) ...)` | take the next message and match it; one that fits nothing is dropped |
| `(proc/yield)` | let the other runnable processes go first |
| `(proc/join pid)` | wait for a process to finish; gives its value |
| `(proc/join-race pids)` | wait for the first of several to end; gives `(pid result)` |
| `(proc/join-any pids)` | the value of the first of several to finish without failing |
| `(proc/join-all pids)` | the values of all of them, once all have finished |
| `(proc/kill pid)` | end a process; a process may kill itself, and a parent that kills its child keeps no result for it |
| `(proc/detach pid)` | say that nobody will join a child; gives its pid |
| `(proc/address)` | a new inbox that only the caller reads |
| `(proc/read address)` | take the next message sent to an address, waiting if there is none |
| `(proc/after ms to msg)` | send `msg` to a pid or an address after `ms` milliseconds; gives a timer |
| `(proc/cancel timer)` | take a timer back; `#true` if it had not fired |
| `(proc/monitor pid [to])` | have `(exit pid result)` sent when a process ends; gives a monitor |
| `(proc/demonitor monitor)` | stop a monitor; `#true` if it had not told yet |
| `(proc/ask pid msg)` | send `msg` with an address to answer at, and wait for the answer |
| `(proc/ask-within ms pid msg)` | the same, giving up after `ms` milliseconds |
| `(proc/reply to value)` | answer an ask |

Process calls only work inside `proc/run`. Top-level code is not a process.

```lisp
(proc/run (lambda ()
    (let child (fork (+ 1 2)))
    (proc/join child)))                   ; => 3
```

**State lives in the loop.** Since nothing can be changed in place, a
process that needs state keeps it in the arguments of a function that calls
itself. Sending it a message is how you ask it to change.

```lisp
(defun counter (n)
    (let msg (proc/recv))
    (case (car msg)
        (:add  (counter (+ n (cadr msg))))
        (:get  (proc/send (cadr msg) n) (counter n))
        (:stop n)))

(proc/run (lambda ()
    (let c (fork (counter 0)))
    (proc/send c (list :add 5))
    (proc/send c (list :add 10))
    (proc/send c (list :get (proc/self)))
    (let seen (proc/recv))
    (proc/send c (list :stop))
    (list seen (proc/join c))))           ; => (15 15)
```

**Take care with `(proc/self)` inside `fork`.** The body of a `fork` runs in the
new process, so `(proc/self)` there is the child. Bind the parent's pid first,
or use `(proc/parent)`.

```lisp
(proc/run (lambda ()
    (let me (proc/self))
    (let child (fork (proc/send me (list :from (proc/self)))))
    (proc/recv)))                         ; => (from 2)
```

How processes behave:

- **Scheduling is cooperative.** A process runs until it calls `proc/send`,
  `proc/recv`, `proc/yield`, `proc/join`, or an I/O function. A process that loops without
  doing any of these stops everything else, unless `proc/run` is given a
  share: see [A share of steps](#a-share-of-steps).
- **Messages arrive in order** from any one sender. `proc/recv` takes the oldest
  message; there is no way to pick one out of the middle.
- **Sending to a process that has finished** is not an error; the message
  is dropped.
- **An uncaught error ends the process.** Whoever joins it has the same
  error raised, so `try` around a `proc/join` catches a child's failure. If
  nobody is joining, the process prints its error and stack trace.
- **A result is held until joined.** A finished process's value goes to its
  joiners. If there are none yet, its parent holds it until the parent
  joins or itself finishes. Only a parent can join a process after it has
  ended, and only once.
- **Unless nobody can ask for it.** A parent that starts many children and
  never joins them would hold every result for as long as it lives. So a
  `fork` whose value is thrown away, because it is a form of a body other
  than the last, starts a detached child: its result is dropped when it
  ends. `(proc/detach pid)` does the same for a child whose pid is kept,
  to send to or to kill. A detached child can still be joined while it
  runs; afterwards joining it raises `(error no-process pid)`.
- **`proc/run` ends when nothing can run.** Processes still waiting in `proc/recv`
  are discarded if process 1 has finished. If process 1 is itself stuck,
  `proc/run` raises `(error deadlock pids)`.
- **A mistake ends the process that made it, and no other.** Something
  that is not a pid, given to `proc/join`, `proc/kill` or `proc/detach`,
  is `(error not-a-pid value)` where it was given, and a `try` there
  catches it. So is joining oneself, `(error join-self pid)`. A process
  that performs an effect nothing handles ends with
  `(error unhandled effect)`, unless a handler is installed around
  `proc/run`: then the effect is passed out to it.
- **A process may call `proc/run`.** The inner run has its own processes,
  pids and timers, and while it runs nothing else of the outer one does,
  unless the outer one was given a share.

```lisp
(proc/run (lambda ()
    (let child (fork (car 5)))
    (try (lambda () (proc/join child)) (lambda (e) (list :child-failed (cadr e))))))
; => (child-failed not-a-pair)
```

```lisp
(proc/run (lambda ()
    (let odd (fork (perform (list :no-such-effect))))
    (list (try (lambda () (proc/join "nobody")) cdr)
          (try (lambda () (proc/join odd)) cdr))))
; => ((not-a-pid "nobody") (unhandled (no-such-effect)))
```

```lisp
(proc/run (lambda ()
    (let me (proc/self))
    (fork (proc/send me :working) :unwanted)     ; detached: nothing is kept
    (let kept (fork :wanted))
    (let dropped (proc/detach (fork :unwanted)))
    (list (proc/recv)
          (proc/join kept)
          (try (lambda () (proc/join dropped)) cadr))))
; => (working wanted no-process)
```

### A share of steps

A number after the thunk is how many machine steps a process may take
before the others have a turn. One that has taken them is stopped,
wherever it is, put at the back of the queue, and later carries on as if
nothing had happened.

```lisp
(defun forever () (forever))
(proc/run (lambda ()
    (let stuck (fork (forever)))
    (io/sleep 5)
    (proc/kill stuck)
    :stopped) 4096)                   ; => stopped
```

- **It is off unless asked for.** Without a share that program never ends.
- **4,096 is a good share.** It costs a busy program about a third of a
  percent. A smaller one gives quicker turns and costs more.
- **A process cannot tell.** No handler hears of it, and as nothing can be
  changed there is nothing for another process to disturb. What can differ
  is the order in which messages from different processes arrive.
- **Do not count on turns.** Without a share, everything between two
  effects happens before anyone else moves, and a program can come to lean
  on that. With one it does not. Wait for a message or a `proc/join`, and
  not for a `proc/yield` to have been long enough.
- **The screen is the exception**, being shared and changed in place. Leave
  drawing to one process.
- **One call of a builtin is one step**, however long it takes.
- A share under 16 is taken as 16. Anything but a whole number above nought
  is `(error not-a-share value)`.

### Receiving by pattern

`(recv (pattern body ...) ...)` takes the next message and matches it, as
`(match (proc/recv) ...)` would, with one difference: a message that fits
no pattern is dropped, and the next one is taken. So a process written
with `recv` is not ended by a message it does not understand.

```lisp
(defun counter (n)
    (recv
        ((:add amount)  (counter (+ n amount)))
        ((:get to)      (proc/reply to n) (counter n))
        (:stop          n)))

(proc/run (lambda ()
    (let c (fork (counter 0)))
    (proc/send c '(add 5))
    (proc/send c '(add 10))
    (let seen (proc/ask c '(get)))
    (proc/send c :stop)
    (list seen (proc/join c))))
; => (15 15)
```

- A dropped message is passed to `(proc/dead-letter message)` first,
  which prints `process 2 dropped a message nothing fits: ...`. Define
  `proc/dead-letter` again to do something else with them.
- When the last pattern fits anything, as `_` or a bare name does,
  nothing can be dropped, and `recv` is exactly a `match` on
  `(proc/recv)`.
- `recv` gives the value of the clause it took, can be written anywhere
  an expression can, and its clause bodies are in tail position.
- It reads the process's own mailbox. For an address, write
  `(match (proc/read address) ...)`.

### Asking, and addresses

`proc/recv` takes the oldest message, whatever it is. A process that sends
a request and then calls `proc/recv` for the answer may be handed something
else that arrived first. An **address** is the way round that: a second
inbox, which only the process that made it reads.

```lisp
(proc/run (lambda ()
    (let me (proc/self))
    (let a  (proc/address))
    (proc/send me :to-my-pid)
    (proc/send a  :to-my-address)
    (list (proc/read a) (proc/recv) (type-of a))))
; => (to-my-address to-my-pid address)
```

- `proc/send` takes an address wherever it takes a pid, so an address can
  go in a message for another process to answer at.
- `proc/read` takes only what was sent to that address, in order, and
  `proc/recv` never takes it.
- Only the process that made an address can read it. `proc/read` of
  anything else is `(error not-an-address value)`, and ends the caller.
- What is sent to an address whose process has ended is dropped.
- There is nothing to close. When no value refers to an address any more
  it is gone, with whatever was still waiting there.

`proc/ask` is the usual way to use one. It adds a new address to the end
of a message, sends it, and reads the answer there; the other process
answers with `proc/reply`.

```lisp
(defun counter (n)
    (let msg (proc/recv))
    (case (car msg)
        (:add (counter (+ n (cadr msg))))
        (:get (proc/reply (cadr msg) n) (counter n))))

(proc/run (lambda ()
    (let c (proc/detach (fork (counter 0))))
    (proc/send c (list :add 5))
    (proc/send (proc/self) :something-else)
    (list (proc/ask c (list :get)) (proc/recv))))
; => (5 something-else)
```

If the process ends before it answers, or had ended already, `proc/ask`
raises `(error ended pid)`. If it lives and never answers, `proc/ask`
waits for ever; `(proc/ask-within ms pid msg)` raises `(error timeout pid)`
instead once `ms` milliseconds have passed.

```lisp
(defun deaf () (proc/recv) (deaf))

(proc/run (lambda ()
    (let d (proc/detach (fork (deaf))))
    (try (lambda () (proc/ask-within 5 d (list :hello))) (lambda (e) e))))
; => (error timeout 2)
```

### Monitors

`(proc/monitor pid)` asks to be told when a process ends. The caller does
not wait. When the process ends, `(exit pid result)` arrives in the
caller's mailbox, where `result` is `(ok value)` if it finished and
`(error payload)` if it failed or was killed.

```lisp
(proc/run (lambda ()
    (let worker (proc/detach (fork (proc/recv) :finished)))
    (proc/monitor worker)
    (proc/send worker :go)
    (proc/recv)))
; => (exit 2 (ok finished))
```

`(proc/monitor pid to)` sends the notice to another pid, or to an address,
which is how `proc/ask` hears that the process it asked has gone:

```lisp
(proc/run (lambda ()
    (let worker (fork (proc/recv) (car 5)))
    (let a (proc/address))
    (proc/monitor worker a)
    (proc/send worker :go)
    (let told (proc/read a))
    (list told (try (lambda () (proc/join worker)) cadr))))
; => ((exit 2 (error (error not-a-pair 5))) not-a-pair)
```

How a monitor differs from `proc/join`:

- It does not wait, and it raises nothing: a failure arrives as data.
- It takes nothing. The result stays where it was for whoever joins, as
  the example shows, and a child that is only ever monitored should be
  detached.
- Any process can monitor any other, as often as it likes. Each monitor
  tells once.
- A process that fails still prints its error and stack trace if nobody
  is joining it, monitored or not. A monitor is told; it has not caught
  anything.

`proc/monitor` gives a monitor, a number, and `(proc/demonitor monitor)`
stops it, giving `#false` if it had told already. Monitoring a process
that has ended sends `(exit pid (error (error no-process pid)))` at once,
whatever its result was, and gives `0`. A monitor whose own process has
ended, or whose address is gone, is forgotten.

### Joining several

`proc/join` waits for one process. Three functions wait for several at
once, each taking a list of pids. They are JavaScript's `Promise.race`,
`Promise.any` and `Promise.all`.

```lisp
(proc/run (lambda ()
    (let slow (fork (proc/recv) :slow))
    (let fast (fork :fast))
    (let won  (proc/join-race (list slow fast)))
    (proc/send slow :go)
    (list won (proc/join slow))))
; => ((3 (ok fast)) slow)
```

- `(proc/join-race pids)` waits for the first to end, and gives
  `(pid result)`: which it was, and `(ok value)` or `(error payload)`.
  It raises nothing for a process that failed, since the caller needs to
  know which one it was. If some have ended already, it is the first of
  those in the list.
- `(proc/join-any pids)` gives the value of the first to finish without
  failing. If every one fails, it raises `(error all-failed payloads)`,
  the payloads in the order of `pids`.
- `(proc/join-all pids)` gives the values in the order of `pids` once all
  have finished. If one fails, its error is raised at once, as
  `proc/join` would raise it, without waiting for the rest.
  `(map proc/join pids)` is the one that waits for every process.

```lisp
(proc/run (lambda ()
    (let stuck (proc/detach (fork (proc/recv))))
    (list (proc/join-all (list (fork (proc/yield) 1) (fork 2)))
          (proc/join-any (list (fork (car 5)) stuck (fork :good)))
          (try (lambda () (proc/join-all (list stuck (fork (car 7))))) (lambda (e) e)))))
; => ((1 2) good (error not-a-pair 7))
```

What they share:

- **They join.** The result of each process they report is taken, as
  `proc/join` takes it, so joining it again raises `no-process`. And a
  process that fails while one of them waits for it does not print its
  error, since the error is going to the caller.
- **The rest are left running**, and are still the caller's: join, kill
  or detach them. A child that is left to finish, and never joined or
  detached, has its result held by its parent. Killing one that has
  already finished does nothing, so it does not let that result go;
  detaching does.
- **Any process can be waited for**, not only a child, as long as it is
  still running when the wait begins.
- An empty list is an error for `join-race`, which would wait for ever,
  gives `()` from `join-all`, and raises from `join-any`. A list with the
  caller in it raises `(error join-self pid)`.

A time limit on any process is a race against a timer:

```lisp
(defun within (ms pid)
    (let timer (fork (io/sleep ms)))
    (let won   (proc/join-race (list pid timer)))
    (let lost  (if (== (car won) pid) timer pid))
    (proc/kill lost)
    (proc/detach lost)        ; in case it had just finished, and could not be killed
    (if (== (car won) pid) (cadr won) :timed-out))

(proc/run (lambda ()
    (list (within 500 (fork :quick))
          (within 5 (fork (proc/recv))))))
; => ((ok quick) timed-out)
```

### Timers

`(proc/after ms to msg)` sends `msg` to a pid or an address once `ms`
milliseconds have passed. The caller does not wait: the message arrives
later like any other. It gives a timer, a number, and `(proc/cancel timer)`
takes the timer back.

```lisp
(proc/run (lambda ()
    (let me (proc/self))
    (proc/after 2 me :second)
    (proc/after 1 me :first)
    (let never (proc/after 60000 me :never))
    (list (proc/recv) (proc/recv) (proc/cancel never) (proc/cancel never))))
; => (first second #t #f)
```

- `proc/cancel` gives `#false` for a timer that has fired. Its message has
  been sent by then, and may still be waiting to be read.
- A pending timer keeps the program running, as a sleeping process does.
  One whose process has ended is dropped, and does not.
- A timer set for a process that had already ended is never set, and the
  timer given is `0`.
- A timer outlives the process that set it. It belongs to the process it
  will send to.
- To time out a wait on the main mailbox, send yourself a message with
  `proc/after` and handle it in the loop like the rest. There is no
  `proc/recv` with a time limit.

## Input and output

`(print a b ...)` writes its arguments as text and a newline. Strings are
written without quotes. `(pprint x)` writes one value as it would be
written in a program.

Inside `proc/run`, these wait without stopping other processes:

| Call | Meaning |
|---|---|
| `(io/sleep ms)` | wait; any number that is not negative, and `(/ 1 0)` is for ever |
| `(io/slurp path)` | the contents of a file, as a string |
| `(io/spew path data)` | write a string, or a list one item per line |
| `(io/read-line)` | a line from standard input, or `()` at the end |

A failure is raised in the calling process as `(error io "message")`.

```
(proc/run (lambda ()
    (let ticker (fork (dotimes 0 3 (lambda (i) (io/sleep 100) (print "tick " i)))))
    (io/spew "/tmp/example.txt" (list "one" "two"))
    (print (io/slurp "/tmp/example.txt"))
    (print (try (lambda () (io/slurp "/no/such/file")) caddr))
    (proc/join ticker)))
```

`(io/now)` gives milliseconds since 1970 and `(io/localtime)` a UTC date string;
neither waits.

The `slight` command can also fetch over HTTP and HTTPS, and this too
waits without stopping other processes:

| Call | Meaning |
|---|---|
| `(net/fetch url)` | `(status headers body)`: a number, a list of `(name value)`, and a string |
| `(net/fetch url options)` | the same, with a dictionary of options |
| `(net/header headers name)` | one header's value, or `()`; case in the name does not matter |

The options are `:method` (`"GET"` unless given), `:headers` (a list of
`(name value)`), `:body` (a string), `:timeout` (milliseconds for the
whole exchange, 30000 unless given), `:limit` (the longest body to accept,
in bytes; 10 MB unless given) and `:redirects` (how many to follow; 10
unless given, and past that the redirect itself is the answer).

```
(proc/run (lambda ()
    (match (net/fetch "https://example.com/missing")
        ((404 _ _)            (print "not there"))
        ((status headers body) (print status " " (net/header headers "content-type"))))
    (net/fetch "https://example.com/items"
        (dict/with () :method "POST"
                      :headers '(("content-type" "application/json"))
                      :body "{\"name\": \"one\"}"))))
```

Any status is an answer. What is raised, as `(error io "url: message")`, is
failing to get one: no such host, a certificate the system does not trust,
the time limit, a body longer than the limit, or a body that is not UTF-8
text, since there is no type for bytes yet.

## The terminal

The `slight` command can take over the screen. A program draws into a
buffer, and `(tty/flush)` shows it, writing only what changed.

| Call | Meaning |
|---|---|
| `(tty/with thunk)` | run `thunk` with the screen open, and restore it however that ends |
| `(tty/open)`, `(tty/close)` | the same, by hand |
| `(tty/size)` | `(cols rows)` |
| `(tty/put col row text [style])` | write text; anything off screen is clipped |
| `(tty/clear)`, `(tty/clear col row w h [style])` | blank everything, or a rectangle |
| `(tty/cursor col row)`, `(tty/cursor ())` | show the cursor, or hide it |
| `(tty/flush)` | show what has been drawn |
| `(tty/read)` | wait for the next event; other processes run meanwhile |
| `(tty/widget col row w h description)` | draw a widget; see below |
| `(tty/view col row w h)`, `(tty/view)` | confine drawing to a rectangle; or lift that |
| `(tty/layout direction col row w h sizes)` | divide a rectangle into rows or cols |
| `(tty/take-output)` | the lines printed since the screen opened, not yet taken |
| `(tty/await-output)` | wait until something has been printed |

Positions count from 0, column first.

**Styles** are lists: `(bold)`, `(bold (fg red))`,
`((fg 208) (bg (rgb 0 0 40)) italic)`. Attributes are `bold dim italic
underline reverse`. A colour is a name (`black red green yellow blue
magenta cyan gray white`, or `bright-` and one of those), a number from 0
to 255, or `(rgb r g b)`.

**Events** from `tty/read`:

```
(key "a")          a character is a string
(key "c" ctrl)     modifiers follow: ctrl alt shift
(key enter)        a named key is a symbol: enter escape backspace tab
                   up down left right home end page-up page-down
                   delete insert f1 ...
(resize cols rows)
```

Ctrl-c is an ordinary key. Pressed twice within half a second it stops the
program, which is the way out of a loop that never reads the keyboard.

A typical program has one process waiting on the keyboard and sending what
it reads to the process that owns the picture:

```
(defun keyboard (ui) (proc/send ui (tty/read)) (keyboard ui))

(defun ui (count)
    (tty/clear)
    (tty/put 2 1 (concat "keys pressed: " count) '(bold))
    (tty/flush)
    (let event (proc/recv))
    (if (eq? event '(key "q")) count (ui (inc count))))

(proc/run (lambda ()
    (tty/with (lambda ()
        (let k (fork (keyboard (proc/parent))))
        (let n (ui 0))
        (proc/kill k)
        n))))
```

**Printing.** `print` does not write on an open screen. Its lines are
kept, and `(tty/take-output)` gives them, oldest first, so a program can
show them where it chooses. `(tty/await-output)` parks a process until
there is something to take. That is how the browser's transcript works,
and it means a process that dies while the screen is open reports itself
there too.

**Views.** `(tty/view col row w h)` confines everything drawn afterwards
to a rectangle, and measures positions from its corner; `(tty/view)` lifts
that. A component can then draw as if it had the screen to itself. Views
do not nest. `(ui/within rect thunk)` sets one, calls the thunk, and
lifts it.

**Layout.** `(tty/layout :rows 0 0 80 24 '(3 fill 1))` divides a rectangle
into bands and gives their rectangles, here
`((0 0 80 3) (0 3 80 20) (0 23 80 1))`. `:cols` divides it side by side.
A size is a number of cells, `fill`, `(fill weight)`, `(percent n)`,
`(min n)` or `(max n)`.

### Widgets

`tty/widget` draws a ready-made component into the same buffer and gives
back the rectangle inside its border, as `(col row width height)`, so the
program can draw there itself.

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
| `paragraph` | `text` `wrap` `scroll` `align` `style` |
| `list` | `items` `selected` `highlight-style` `highlight-symbol` `style` |
| `table` | `rows` `header` `selected` `widths` `column-spacing` `highlight-style` `header-style` `style` |
| `gauge` | `ratio` `label` `style` `gauge-style` |
| `sparkline` | `data` `max` `style` |
| `tabs` | `titles` `selected` `divider` `highlight-style` `style` |

Every kind but `block` accepts `(block ...)` to draw a border round itself.

A widget remembers nothing between frames. The program keeps the selected
row or scroll position and passes it each time. When the description
depends on values, build it with `list`:

```
(tty/widget 0 0 20 10
    (list :list
        (list :items names)
        (list :selected current)
        '(block (title "Names"))))
```

A widget that hangs over the edge of the screen, or of the current view,
is cut off there.

### Building blocks

`cli/lib/Ui.slight` has two small components. Each is a plain value with
functions on it; nothing holds state of its own.

| | |
|---|---|
| `(ui/line text)` | a line of text being typed, cursor at its end |
| `(ui/line-key line event)` | the line after a key: characters, backspace, delete, left, right, home, end |
| `(ui/line-text line)` | what has been typed |
| `(ui/line-draw line rect prompt focused)` | draw it; a long line slides to keep the cursor in view |
| `(ui/log-add log text)` | a log with text added; `()` is the empty log |
| `(ui/log-draw log rect title focused)` | draw the newest lines that fit, in a border |
| `(ui/frame title focused)` | a `(block ...)` option, bright when focused |
| `(ui/within rect thunk)` | draw inside a rectangle |

**An editor.** `cli/lib/Edit.slight` is a multi-line text editor as a
component of the same kind: `(edit/new text)` makes one,
`(edit/key ed event rows)` gives the next one for a key, and
`(edit/draw ed rect focused gutter)` draws it. `edit/text`, `edit/lines`,
`edit/line`, `edit/position` and `edit/edits` read it. It knows nothing
about files. `examples/editor.slight` wraps it in loading, saving and a
status bar to make a file editor; the browser puts it in its Source pane.

`cli/lib/Tty.slight` lists what each option accepts.
`examples/widgets.slight` and `examples/editor.slight` are complete
programs.

## Code as data

`(code/parse string)` reads the first form in a string and gives it as data.
`(code/eval data)` runs data as if it were a top-level form, so it can define
globals.

```lisp
(code/parse "(+ 1 2)")                    ; => (+ 1 2)
(code/eval (code/parse "(+ 1 2)"))             ; => 3
(code/eval (list :* 6 7))                 ; => 42
(code/eval (code/parse "(defun twice (x) (* 2 x))"))
(twice 21)                           ; => 42
```

`(code/load name text)` evaluates the first form in a string in the same
way, and also remembers the string as the source of whatever it defines,
filed under `name`. A tool that lets someone type a definition uses it, so
that `sys/source` and the browser can show the definition afterwards.

Data may be nested as deeply as a program cares to build it, and is read,
written and compared all the same. Code may not: forms more than 400 deep
are `(error syntax ...)`.

```lisp
(define deep (code/parse (str/concat (str/repeat "(" 5000) (str/repeat ")" 5000))))
(str/len (str/repr deep))                 ; => 10000
(try (lambda () (code/eval deep)) cadr)   ; => syntax
```

Data made by a program can hold what text cannot: a function itself, where
its name would be, or a dictionary.

```lisp
(code/eval (list (lambda (x) (* x 2)) 21))     ; => 42
(define table (dict/put () :answer 42))
(define lookup (code/eval (list :lambda '(key) (list :dict/get (list :quote table) :key 0))))
(lookup :answer)                          ; => 42
```

Redefining a function with `code/eval` while a program runs changes what later
calls do. Code made by `code/eval` is never reclaimed, and neither is a value
it holds like these, so do not evaluate fresh text in an endless loop.

`(code/gensym)` gives a symbol that is different from every other.

## Testing

`lib/Test.slight` is a small test library that prints TAP. Its functions
are `test/run`, `test/is`, `test/ok` and `test/diag`, with the short names
used below.

```
(run-tests (list
    (diag "arithmetic")
    (is (+ 1 2) 3 "addition")
    (ok (< 1 2) "ordering")))
```

```
$ slight lib/Test.slight my-tests.slight
# arithmetic
ok 1 - addition
ok 2 - ordering
1..2
```

- `(is got expected name)` passes if the two are `eq?`, and shows both
  when they are not.
- `(ok value name)` passes if the value is true.
- `(diag text)` prints a comment.
- `run-tests` gives `#true` if everything passed.

## Looking around

`slight --browse [file ...]` loads the files and opens a browser on
everything that is defined.

```
┌Namespaces──────┐┌Names─────────────────────┐┌Used by (5)─────────────────────────┐
│ctl             ││  foldl                   ││list/join                           │
│dict            ││  foldr                   ││list/length                         │
│err             ││  grep                    ││list/product                        │
│io              ││  join                    ││list/reverse                        │
│list            ││  length                  ││list/sum                            │
└────────────────┘└──────────────────────────┘└────────────────────────────────────┘
┌list/foldl: a function, Prelude:53, also called foldl─────────────────────────────┐
│;; (list/foldl acc f lst) calls (f acc x) for each item from the left, each       │
│;; result becoming the next acc. Runs in constant space.                          │
│(defun list/foldl (acc f lst)                                                     │
│    (if (type/nil? lst) acc                                                       │
│        (list/foldl (f acc (list/car lst)) f (list/cdr lst))))                    │
└──────────────────────────────────────────────────────────────────────────────────┘
┌Transcript────────────────────────────────────────────────────────────────────────┐
│> (foldl 0 + (list 1 2 3))                                                        │
│= 6                                                                               │
└──────────────────────────────────────────────────────────────────────────────────┘
> _
```

The left pane lists namespaces and the middle one the names in the chosen
namespace, private ones with a dash. Names without a namespace are under
`(top)`. The third pane lists the definitions that use the chosen name.
The Source pane shows the definition as it is in its file, with the
comment above it; its title says what the name is, where it is defined and
what else it is called. A builtin shows its usage and a description
instead.

Pressing enter on an entry of Used by goes to that definition, and
backspace returns, so a chain of callers can be followed up and back.

**Editing.** With the Source pane chosen, enter turns it into an editor
on the definition, comment included. Ctrl-s accepts what you have typed:

1. the new text takes the place of the old in the file's text;
2. it is evaluated, so the definition changes at once;
3. the file is written back to disk.

Everything that calls the function uses the new one from its next call,
including processes that are part way through a loop; nothing has to be
restarted. Escape gives up the changes.

The text must still begin with a definition of the same name, and must
read as Slight. If it does not, nothing is changed and the editor stays
open, with the reason in the transcript. A builtin has no source and
cannot be edited. A definition that did not come from a file, such as one
typed at the input line or one in the built-in libraries, is changed in
the running system but not saved anywhere.

**The input line.** Tab round to the bottom line, type an expression and
press enter. It is evaluated in a process of its own, so the browser stays
alive while it runs. The transcript shows the line, anything it printed,
and then `= ` and its value, or `! ` and the error with where it happened.
A definition typed there appears in the panes above, with the text you
typed as its source. Up and down recall earlier lines.

Processes started from the line carry on in the background, and what they
print arrives in the transcript when they print it. An expression that
never finishes leaves the title reading `Transcript (running)`; the
browser itself is unaffected. One that loops without ever pausing does
stop everything, since scheduling is cooperative: ctrl-c twice ends the
program.

| Key | |
|---|---|
| tab | move to the next pane, the input line included |
| left, right | move between the upper panes |
| up, down | choose; in the source pane, scroll; on the input line, recall |
| enter | in Used by: go to that definition; in the source: edit it; on the input line: evaluate |
| ctrl-s, escape | while editing: accept the text, or give it up |
| backspace | go back to where enter was last pressed |
| page-up, page-down | scroll the source |
| q, ctrl-q | quit; while typing, only ctrl-q |

The browser is written in Slight (`cli/lib/Browser.slight`) on the
functions below, which any program can use.

| Call | Gives |
|---|---|
| `(sys/globals)` | every defined name, as a sorted list of symbols |
| `(sys/value name)` | the value of a global |
| `(sys/source name)` | `(file line text)` of its definition, or `()` |
| `(sys/source-text name)` | the definition with the comment above it, as written |
| `(sys/source-file name)` | the path of the file on disk its definition was read from, or `()`: a built-in library and text given to `code/load` are not files |
| `(sys/doc name)` | its documentation, or `()` |
| `(sys/alias name)` | what it is an alias of, or `()` |
| `(sys/private? name)` | whether it was defined as private |
| `(sys/users name)` | the globals whose definitions mention it |

```lisp
(defun twice (x) (* 2 x))
(cadr (sys/source :twice))                ; => 1
(caddr (sys/source :twice))               ; => "(defun twice (x) (* 2 x))"
(sys/alias :map)                          ; => list/map
(sys/doc :str/len)                        ; => "(str/len s)\n\nThe number of characters in a string."
(sys/source :str/len)                     ; => ()
(defun four-times (x) (twice (twice x)))
(sys/users :twice)                        ; => (four-times)
```

`(str/to-sym "name")` makes a symbol from a string, and `(concat :name)`
the reverse.

Three more are what the browser's editor is made of:

| Call | |
|---|---|
| `(sys/edit-source name text)` | put new text in place of a definition and its comment, in the remembered text of its file. Gives `(file contents)`. Evaluates nothing and writes nothing |
| `(code/reload name)` | evaluate a definition again from its remembered text |
| `(sys/undo-edit name)` | put back what the last `sys/edit-source` changed, if it was this definition. Gives `#true`, or `#false` if there was nothing to put back |

```lisp
;; (half n) is n over two.
(defun half (n) (/ n 2))
(defun quarter (n) (half (half n)))
(quarter 8)                               ; => 2
(car (sys/edit-source :half ";; (half n) is n, wrongly.\n(defun half (n) n)"))   ; => "guide"
(quarter 8)                               ; => 2
(code/reload :half)
(quarter 8)                               ; => 8
(sys/doc :half)                           ; => "(half n) is n, wrongly."
```

`quarter` was not touched; it calls `half` through the global table, so it
found the new one.

The text given to `sys/edit-source` must be one definition of the same
name. Anything after it but a comment is refused, because only the first
form would ever be evaluated. So is a definition that shares its top-level
form with another, as both do in `(do (define a 1) (define b 2))`: its
text is the whole form.

New text can read perfectly well and still fail when `code/reload`
evaluates it. The old definition is then still the one running, and
`sys/undo-edit` makes its text the remembered one again.

```lisp
(define rate 2)
(sys/edit-source :rate "(define rate (car 5))")
(try (lambda () (code/reload :rate)) cadr)     ; => not-a-pair
(sys/undo-edit :rate)                          ; => #t
(list rate (sys/source-text :rate))            ; => (2 "(define rate 2)")
```

## When something goes wrong

An error nothing catches ends the run with a trace:

```
$ slight examples/trace.slight
ada: 95
examples/trace.slight: unhandled: (error not-a-number "eighty")
    in foldl (Prelude:36)
    in average (examples/trace.slight:4)
    in report (examples/trace.slight:7)
    in report-all (examples/trace.slight:13)
```

Each line is a call that was still waiting for an answer, innermost first.
A count such as `x1000` means that many frames in a row at the same place.

A call in tail position is not waiting for anything, so it does not
appear. If a function seems to be missing from a trace, that is usually
why.

Inside a handler, `(ctl/trace k)` gives the same information for a
continuation, as a list of strings.

`--stats` shows how much memory a run used and how long the collector
took. `--profile` shows which functions the machine's steps were spent in.

## Things that may surprise you

- **Arithmetic takes two arguments.** `(+ 1 2 3)` is an error; write
  `(+ 1 (+ 2 3))` or `(sum (list 1 2 3))`.
- **Process, string, dictionary and I/O functions have no short names.**
  It is `proc/send` and `str/len`, never `send` or `len`.
- **A name cannot be used before the form that binds it.** A function
  captures the names that exist when it is made, and nothing is added to
  them afterwards, so `(let g (lambda () y))` followed by `(let y 1)` can
  never work. It is refused when the code is loaded: `y is bound later in
  this body; code before it cannot see it`. If a global called `y` has a
  value at that moment, the global is what is meant and nothing is
  refused.
- **A `let` between two local functions separates them.** Local functions
  written one after another can call each other. With another form
  between them, the earlier ones cannot see the later ones.
- **A `let` in a top-level `do` is a global**, as one at top level is.
  Under anything else, a `when` or a function, it is local.
- **`(proc/self)` inside `fork` is the child.**
- **Process and I/O calls need `proc/run`.** `(io/sleep 100)` at top level is an
  unhandled effect.
- **`0` and `""` are true.** Only `#false` and `()` are false.
- **A bare name in a pattern always binds.** `(match x (limit ...))` fits
  anything and calls it `limit`. To compare with a variable write
  `^limit`.
- **`match` raises when nothing fits; `recv` drops the message and takes
  the next.**
- **A child nobody joins is held.** Its result stays with its parent
  until the parent ends, unless the `fork` was written where its value is
  thrown away, or the child was detached.
- **`proc/recv` takes whatever comes next.** After a request, read the
  reply at an address: `proc/ask` does.
- **A quoted list is not evaluated inside.** `'(1 (+ 1 1))` contains the
  list `(+ 1 1)`, not `2`. Use `list` when parts must be computed.
- **A handler that swallows every effect breaks processes inside it.** It
  would intercept `proc/send` and `proc/recv` as well. Pass on what you do not
  handle, as `try` does.
