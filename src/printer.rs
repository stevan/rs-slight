//! Values back to text.

use crate::builtins::BUILTINS;
use crate::heap::{ADDR, CLOSURE, CONT, DICT, FLOAT, PAIR, STR};
use crate::machine::Vm;
use crate::word::*;

impl Vm {
    pub fn show(&self, w: Word) -> String {
        let mut out = String::new();
        self.show_into(w, &mut out);
        out
    }

    /// Like `show`, but a string is given as its text, without quotes.
    pub fn display(&self, w: Word) -> String {
        if self.heap.is(w, STR) {
            self.heap.str(w).to_string()
        } else {
            self.show(w)
        }
    }

    /// Writes a value. A list is written in a loop along its length. When
    /// an item is itself a list, where to carry on afterwards is put on a
    /// list of its own and not in a call of this function, so that how
    /// deeply lists are nested is not limited by the stack of the machine
    /// this runs on. A flat list puts nothing there.
    fn show_into(&self, w: Word, out: &mut String) {
        if !self.heap.is(w, PAIR) {
            return self.show_atom(w, out);
        }
        // the rest of each list we are inside, outermost first
        let mut outer: Vec<Word> = Vec::new();
        let mut p = w;
        out.push('(');
        loop {
            // p is a pair, and its first item is the next thing to write
            let first = self.heap.get(p, 0);
            let mut rest = self.heap.get(p, 1);
            if self.heap.is(first, PAIR) {
                outer.push(rest);
                out.push('(');
                p = first;
                continue;
            }
            self.show_atom(first, out);
            // then whatever follows it: more of this list, or its end,
            // which may be the end of several
            loop {
                if self.heap.is(rest, PAIR) {
                    out.push(' ');
                    p = rest;
                    break;
                }
                if rest != Word::NIL {
                    out.push_str(" . ");
                    self.show_atom(rest, out);
                }
                out.push(')');
                match outer.pop() {
                    Some(after) => rest = after,
                    None => return,
                }
            }
        }
    }

    /// Anything but a pair.
    fn show_atom(&self, w: Word, out: &mut String) {
        if w.is_int() {
            out.push_str(&w.as_int().to_string());
        } else if w == Word::NIL {
            out.push_str("()");
        } else if w == Word::TRUE {
            out.push_str("#t");
        } else if w == Word::FALSE {
            out.push_str("#f");
        } else if let Some(id) = w.as_imm(SUB_SYM) {
            out.push_str(&self.symbols[id as usize]);
        } else if let Some(id) = w.as_imm(SUB_BUILTIN) {
            out.push_str("#<builtin ");
            out.push_str(match BUILTINS.get(id as usize) {
                Some(builtin) => builtin.0,
                None => &self.host_fns[id as usize - BUILTINS.len()].0,
            });
            out.push('>');
        } else if let Some(n) = w.as_imm(SUB_VAR) {
            out.push_str(&format!("#var:{n}"));
        } else if let Some(n) = w.as_imm(SUB_GLOBAL) {
            out.push_str(&format!("#global:{}", self.symbols[self.global_syms[n as usize] as usize]));
        } else if let Some(n) = w.as_imm(SUB_OP) {
            out.push_str(&format!("#op:{n}"));
        } else if let Some(n) = w.as_imm(SUB_SCHED) {
            out.push_str(&format!("#<scheduler {n}>"));
        } else if !w.is_cell() {
            out.push_str("#<unbound>");
        } else {
            match self.heap.kind(w) {
                FLOAT => out.push_str(&self.heap.float(w).to_string()),
                STR => {
                    out.push('"');
                    for c in self.heap.str(w).chars() {
                        match c {
                            '"' => out.push_str("\\\""),
                            '\\' => out.push_str("\\\\"),
                            '\n' => out.push_str("\\n"),
                            '\t' => out.push_str("\\t"),
                            '\r' => out.push_str("\\r"),
                            '\x1b' => out.push_str("\\e"),
                            c => out.push(c),
                        }
                    }
                    out.push('"');
                }
                CLOSURE => out.push_str("#<lambda>"),
                CONT => out.push_str("#<continuation>"),
                DICT => out.push_str("#<dict>"),
                ADDR => out.push_str(&format!("#<address {}>", self.heap.get(w, 0).0)),
                _ => out.push_str("#<frame>"),
            }
        }
    }
}
