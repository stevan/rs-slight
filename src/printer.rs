//! Values back to text.

use crate::builtins::BUILTINS;
use crate::heap::{CLOSURE, CONT, PAIR};
use crate::machine::Vm;
use crate::word::*;

impl Vm {
    pub fn show(&self, w: Word) -> String {
        let mut out = String::new();
        self.show_into(w, &mut out);
        out
    }

    fn show_into(&self, w: Word, out: &mut String) {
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
            out.push_str(BUILTINS[id as usize].0);
            out.push('>');
        } else if let Some(n) = w.as_imm(SUB_VAR) {
            out.push_str(&format!("#var:{n}"));
        } else if let Some(n) = w.as_imm(SUB_GLOBAL) {
            out.push_str(&format!("#global:{}", self.symbols[self.global_syms[n as usize] as usize]));
        } else if let Some(n) = w.as_imm(SUB_OP) {
            out.push_str(&format!("#op:{n}"));
        } else if !w.is_cell() {
            out.push_str("#<unbound>");
        } else {
            match self.heap.kind(w) {
                PAIR => {
                    out.push('(');
                    let mut p = w;
                    loop {
                        self.show_into(self.heap.get(p, 0), out);
                        p = self.heap.get(p, 1);
                        if p == Word::NIL {
                            break;
                        }
                        if !self.heap.is(p, PAIR) {
                            out.push_str(" . ");
                            self.show_into(p, out);
                            break;
                        }
                        out.push(' ');
                    }
                    out.push(')');
                }
                CLOSURE => out.push_str("#<lambda>"),
                CONT => out.push_str("#<continuation>"),
                _ => out.push_str("#<frame>"),
            }
        }
    }
}
