# Records and generic functions

A record is a value with named slots and a class. A generic function is
one name for several functions, and picks which to run by the classes of
its arguments. This document says how both are built, what was left out,
and why. All of it is in `src/records.rs`.

For how to use them, see
[language.md](language.md#records-and-generic-functions).

## The picture

```
   (define shape/circle (rec/define :shape/circle :shape/any '(r)))
   (define shape/area   (gen/define :shape/area 1))
   (gen/add shape/area '(shape/circle) (lambda (next c) ...))

            │                                    │
            ▼                                    ▼
   classes   every version of every class   generics   methods, and a cache
             name, slots, ancestors                     (classes → methods)
            │                                    │
            ▼                                    ▼
   a class value: called, it makes         a generic function value: called,
   a record                                it finds the classes of its
                                           arguments, looks them up, and
   #<shape/circle "c" 2>                   calls the method
   one cell: (version . values)
```

Two tables in the machine, two new kinds of value that can be called, and
one new kind of cell. Nothing in the resolver and no new syntax: for now
classes, generic functions and methods are made by calling functions.

## What this is not

It is the part of CLOS that fits a language with no mutation.

- **A record is never changed.** `rec/with` gives another. There is no
  `setf`, and so nothing for an initializer or a `:before` method on one
  to do. Something with state and identity is a process.
- **One parent.** A class inherits from at most one other.
- **No method combination** but calling the next method, and no
  metaobject protocol.

## Layer 1: a record is a cell and a list

```
   #<shape/rect "b" 2 3>

   RECORD cell          PAIR         PAIR        PAIR
   ┌─────────┬───┐     ┌─────┬───┐  ┌───┬───┐   ┌───┬────┐
   │ version │ ●─┼────▶│ "b" │ ●─┼─▶│ 2 │ ●─┼──▶│ 3 │ () │
   └─────────┴───┘     └─────┴───┘  └───┴───┘   └───┴────┘
```

The heap has one size of cell and no arrays, so a record's values have to
be a chain. Making that chain an ordinary list, and not cells of a kind of
their own as a frame's are, means everything that already walks lists
walks records:

- the collector, with no change at all;
- equality: two records are equal if they are of the same version of a
  class and their values are equal as lists;
- the printer, which writes a record as `#<class value ...>`;
- `rec/values`, which is the second word of the cell.

A record of n slots is n + 1 cells. Reading slot i follows i links.
`rec/with` copies the values up to the last slot that differs and shares
the rest, so changing the first slot of a five-slot record costs two
cells, not six.

The same five things in a dictionary cost 91 cells where a record costs
6. A dictionary is a tree over the bits of its keys, and the paths of
five symbols through it share very little. Much of the state in this
codebase is small dictionaries with fixed keys.

**Why not a dictionary with a class in it?** That needs no change to the
interpreter, and was the first thing considered. It costs fifteen times
the memory, and nothing could tell such a record from any other
dictionary: equality, printing and dispatch would all have to look inside.

## Layer 2: classes, by version and by name

```rust
struct Class {
    name: u32,              // a symbol
    slots: Vec<u32>,        // every slot, the parent's first
    ancestors: Vec<u32>,    // this class, then what it inherits from: names
}
```

**One parent, so slots never move.** A class's slots are its parent's
followed by its own. A slot is therefore at the same place in a class and
in everything that inherits from it, and a reader need know nothing but
the record's own class. With more than one parent a slot's place depends
on the class, and every read becomes a lookup.

**One parent, so the order is given.** What a class inherits from is a
chain, nearest first. There is nothing to linearize.

**Every value has a class.** Those that are not records have a built-in
one, named as `type/of` names them, under a few that group them:

```
any ─┬─ num   str   sym   bool   dict   continuation   address   scheduler
     ├─ list ───── cons   nil
     ├─ function ─ lambda   builtin   generic   class
     └─ record ─── every class made with rec/define
```

**Nothing points back.** The heap has no cycles, and a class that held
its parent and its children would be one. A class names its ancestors; a
record holds the number of its class's version, which is not a reference
at all; a method names the classes it is for. Whatever needs the class
itself looks the name or the number up.

**A class defined again is a new version.** The tables are the one place
here that changes, as the global table is, and this is a system in which
definitions are reloaded while processes hold values. So `classes` is a
list of versions, and a name leads to the latest. A record made before
the change holds the old version's number: its slots are read by name
with the layout it was made with. Methods are for a class by name, so
they apply to records of either. Defining a class again with the same
parent and slots gives the version there already is, which is what
loading a file twice does.

What is not attempted is making an old record into a new one. CLOS does
that by changing the instance in place the next time it is touched, and
there is no in place here.

## Layer 3: a generic function is called like any function

A generic function is a value of its own kind: an immediate word holding
a number, as a builtin and a scheduler are. The machine already had two
things that can be called and are not closures, and gathers their
arguments into a list. A generic function is a third.

```
(shape/area c)

  the callee is a generic function, so its arguments are gathered
  classes of the first n arguments ──▶ the same as the last call's?  yes ─┐
                                        in the cache?                yes ─┤
                                        find and order the methods ───────┤
                                                                          ▼
                              call the first method with (the-rest . arguments)
```

All of it happens inside the step that makes the call, so a call of a
generic function is the same number of machine steps as a call of an
ordinary function with the same arguments. That is asserted in the tests.
Counted in instructions, one turn of a loop that makes one such call is
about 2% more than the same loop calling a plain function.

**Why not find the method in Slight?** The scheduler is split in two
because an effect handled in Slight costs about 110 machine steps and one
handled in Rust about 3. The same would be true here, and a generic
function is called far more often than a process is spawned. With one
parent there is also very little to compute: see below.

**The cache** is keyed by the versions of the classes of the arguments
chosen by, and holds the applicable methods as a list, most specific
first. It is emptied when a method is added. A new version of a class
has a new number, which is simply not in it yet. It has one entry for
each combination of classes the function has been called with, however
many calls there are.

**Choosing.** A method applies if each of its classes is the argument's
own or one of its ancestors. Its distance for that argument is how far
along the chain its class is. Methods are ordered by distance for the
first argument; where two are for the same class there, by the second;
and so on. This is the CLOS rule. With chains it cannot tie, because two
methods at the same distance for every argument are for the same classes,
and those are one method: adding the second replaced the first. So there
is no ambiguity to report.

A generic function chooses by its first n arguments, from 1 to 4, and n
is fixed when it is defined. It may take more arguments than it chooses
by.

## The next method

```
cache entry:   (square-method  rect-method  shape-method)

square-method is called with   next = (rect-method shape-method)
(gen/next next s)       calls  rect-method   with   next = (shape-method)
```

A method is given one argument before its own: the methods after it.
`gen/next` calls the head of that list with the tail. So "the next
method" is a pair that already exists in the cache, and calling it
allocates nothing and needs no closure. It is the same convention as a
function that calls itself being passed itself, and for the same reason.

The arguments are given again in the call. CLOS's `call-next-method` can
pass them on unseen, which here would need either a hidden closure for
each call or a look up the stack.

## What it costs

| | |
|---|---|
| A record of five slots | 6 cells (54 bytes); the same in a dictionary, 91 |
| `rec/with` on the first of five slots | 2 cells |
| A call of a generic function | the machine steps of a plain call |
| `rec/get` | the machine steps of any builtin; one link followed for each slot before it |
| A cache entry | one list cell for each applicable method, and a table entry |
| Every other call | about 1% more instructions, measured on `fib` and the ring benchmark: there are two more kinds of thing that can be called |

That last figure moved by 2% either way with changes that should not have
mattered, such as the order of two tests, so it is what the compiler made
of this arrangement and not a law.

## Left out, and what each would take

- **`defrecord`, `defgeneric` and `defmethod`.** There are no macros, so
  these would be forms the resolver knows, as it knows `fork`: each is a
  rewriting into the calls above. About 150 lines. A method's first
  parameter, the next methods, would then be hidden behind a `next` form.
- **Methods in the source tables.** A name has one definition as far as
  `sys/source`, `sys/edit-source`, `sys/users` and the browser know, and
  a generic function has one for each method. At present a class and a
  generic function made with `define` have their definition and its
  comment like anything else, and a method, added by a call, has none.
  This is the larger piece of work.
- **Records in `match`.** A pattern such as `(shape/rect _ w h)` would be
  the class and a pattern for the list of values. The values being a
  list is what makes it small.
- **A method for one particular value**, as CLOS's `eql`. The cache would
  need to be keyed by values, and `match` inside a method does it.
- **A function to print a record with.** The printer is Rust and cannot
  call Slight and carry on. Records are written as their values; anything
  else is a function to call.

## Limits

- **A class is never forgotten.** Each definition that differs from the
  last is a version for good, as each evaluation of code is.
- **A generic function chooses by at most four arguments.**
- **A record with many slots is slow to read at its far end.** It is a
  list. Twenty slots is twenty links.

## Reading order

`src/records.rs` from the top: the built-in classes, `class_of`,
`rec_define`, `construct`, then `generic_call` and `applicable`. The
places the rest of the machine knows about records are few: `apply` and
`takes_a_list` in `src/machine.rs`, `lists_in` in `src/builtins.rs` for
equality, and `open` in `src/printer.rs`. `tests/slight/records.slight`
shows everything in use.
