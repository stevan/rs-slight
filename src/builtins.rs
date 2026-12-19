//! Primitives. A builtin receives the machine, so it can change machine
//! state and not only return a value: `handle`, `perform` and `resume` are
//! ordinary first-class values, not special forms.

use std::io::Write;

use crate::heap::PAIR;
use crate::machine::{Step, Vm};
use crate::word::Word;

const VARIADIC: usize = usize::MAX;

/// (name, arity). The position is the builtin's id.
pub const BUILTINS: &[(&str, usize)] = &[
    ("+", 2),
    ("-", 2),
    ("*", 2),
    ("<", 2),
    ("=", 2),
    ("eq?", 2),
    ("cons", 2),
    ("car", 1),
    ("cdr", 1),
    ("null?", 1),
    ("pair?", 1),
    ("not", 1),
    ("print", 1),
    ("list", VARIADIC),
    ("handle", 2),
    ("perform", 1),
    ("resume", 2),
];

impl Vm {
    /// `rev` is the argument list in reverse. It has a single owner, so its
    /// cells are freed as they are read.
    pub(crate) fn call_builtin(&mut self, id: u32, rev: Word) -> Step<()> {
        let (name, arity) = BUILTINS[id as usize];
        if arity == VARIADIC {
            let (mut out, mut p) = (Word::NIL, rev);
            while p != Word::NIL {
                let (item, next) = (self.heap.get(p, 0), self.heap.get(p, 1));
                self.heap.free(p);
                out = self.cons(item, out);
                p = next;
            }
            self.ret(out);
            return Ok(());
        }
        let mut n = self.list_len(rev);
        if n != arity {
            return self.raise("arity", Word::builtin(id));
        }
        let mut a = [Word::NIL; 2];
        let mut p = rev;
        while p != Word::NIL {
            n -= 1;
            a[n] = self.heap.get(p, 0);
            let next = self.heap.get(p, 1);
            self.heap.free(p);
            p = next;
        }
        let [x, y] = a;
        match name {
            "+" | "-" | "*" | "<" | "=" => {
                if !x.is_int() {
                    return self.raise("not-a-number", x);
                }
                if !y.is_int() {
                    return self.raise("not-a-number", y);
                }
                let (i, j) = (x.as_int(), y.as_int());
                let result = match name {
                    "+" => i.checked_add(j).and_then(Word::int),
                    "-" => i.checked_sub(j).and_then(Word::int),
                    "*" => i.checked_mul(j).and_then(Word::int),
                    "<" => Some(Word::bool(i < j)),
                    _ => Some(Word::bool(i == j)),
                };
                match result {
                    Some(v) => self.ret(v),
                    None => return self.raise("overflow", Word::builtin(id)),
                }
            }
            "eq?" => self.ret(Word::bool(x == y)),
            "cons" => {
                let pair = self.cons(x, y);
                self.ret(pair);
            }
            "car" | "cdr" => {
                if !self.heap.is(x, PAIR) {
                    return self.raise("not-a-pair", x);
                }
                self.ret(self.heap.get(x, if name == "car" { 0 } else { 1 }));
            }
            "null?" => self.ret(Word::bool(x == Word::NIL)),
            "pair?" => self.ret(Word::bool(self.heap.is(x, PAIR))),
            "not" => self.ret(Word::bool(!x.truthy())),
            "print" => {
                let text = self.show(x);
                let _ = writeln!(self.out, "{text}");
                self.ret(Word::NIL);
            }
            "handle" => return self.handle(x, y),
            "perform" => return self.perform(x),
            "resume" => return self.resume(x, y),
            _ => unreachable!(),
        }
        Ok(())
    }
}
