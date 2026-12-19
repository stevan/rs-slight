//! Data to code. After this pass no names exist at runtime:
//!
//!   local variable   -> VAR(n)      skip n environment cells
//!   anything else    -> GLOBAL(i)   slot in the global table
//!   special forms    -> lists headed by an opcode
//!
//!   (QUOTE datum)
//!   (IF test then else)
//!   (LAMBDA nparams self? body)
//!   (DO e1 e2 ...)
//!   (LET value body)        body sees the value as VAR(0)
//!   (DEFINE global value)   top level only
//!
//! `(let x v)` binds x for the rest of the enclosing sequence, so
//! `(do a (let x v) b c)` becomes `(DO a (LET v (DO b c)))`. Environments
//! are never mutated.
//!
//! Code is allocated permanent: the collector neither frees nor scans it.

use crate::heap::PAIR;
use crate::machine::Vm;
use crate::word::*;

pub const OP_QUOTE: u32 = 0;
pub const OP_IF: u32 = 1;
pub const OP_LAMBDA: u32 = 2;
pub const OP_DO: u32 = 3;
pub const OP_LET: u32 = 4;
pub const OP_DEFINE: u32 = 5;

type Res = Result<Word, String>;

impl Vm {
    pub fn resolve_top(&mut self, datum: Word) -> Res {
        self.heap.perm = true;
        let mut scope = Vec::new();
        let r = self.resolve(datum, &mut scope, true);
        self.heap.perm = false;
        r
    }

    fn items(&self, list: Word) -> Result<Vec<Word>, String> {
        let mut out = Vec::new();
        let mut p = list;
        while p != Word::NIL {
            if !self.heap.is(p, PAIR) {
                return Err(format!("improper list in code: {}", self.show(list)));
            }
            out.push(self.heap.get(p, 0));
            p = self.heap.get(p, 1);
        }
        Ok(out)
    }

    fn code(&mut self, items: &[Word]) -> Word {
        self.list(PAIR, items)
    }

    fn resolve(&mut self, d: Word, scope: &mut Vec<u32>, top: bool) -> Res {
        if let Some(s) = d.as_imm(SUB_SYM) {
            return Ok(match scope.iter().rposition(|&x| x == s) {
                Some(pos) => Word::var((scope.len() - 1 - pos) as u32),
                None => Word::global(self.global_id(s)),
            });
        }
        if !d.is_cell() {
            return Ok(d);
        }
        let items = self.items(d)?;
        if let Some(s) = items[0].as_imm(SUB_SYM) {
            if !scope.contains(&s) {
                let sp = self.special;
                let bad = |vm: &Vm, what: &str| Err(format!("{what}: {}", vm.show(d)));
                if s == sp.quote {
                    if items.len() != 2 {
                        return bad(self, "quote expects one argument");
                    }
                    let datum = self.copy(items[1])?;
                    return Ok(self.code(&[Word::op(OP_QUOTE), datum]));
                }
                if s == sp.if_ {
                    if items.len() != 3 && items.len() != 4 {
                        return bad(self, "if expects (if test then [else])");
                    }
                    let test = self.resolve(items[1], scope, false)?;
                    let then = self.resolve(items[2], scope, false)?;
                    let els = match items.get(3) {
                        Some(&e) => self.resolve(e, scope, false)?,
                        None => Word::NIL,
                    };
                    return Ok(self.code(&[Word::op(OP_IF), test, then, els]));
                }
                if s == sp.lambda {
                    if items.len() < 3 {
                        return bad(self, "lambda expects ([name] (params) body ...)");
                    }
                    return match items[1].as_imm(SUB_SYM) {
                        Some(name) if items.len() >= 4 => {
                            self.resolve_lambda(Some(name), items[2], &items[3..], scope)
                        }
                        Some(_) => bad(self, "lambda expects ([name] (params) body ...)"),
                        None => self.resolve_lambda(None, items[1], &items[2..], scope),
                    };
                }
                if s == sp.do_ {
                    return self.resolve_seq(&items[1..], scope, top);
                }
                if s == sp.let_ {
                    return self.resolve_seq(&[d], scope, false);
                }
                if s == sp.define || s == sp.defun {
                    if !top {
                        return bad(self, "definitions are only allowed at top level");
                    }
                    let name = items.get(1).and_then(|n| n.as_imm(SUB_SYM));
                    let (Some(name), true) = (name, items.len() >= 3) else {
                        return bad(self, "malformed definition");
                    };
                    let value = if s == sp.define {
                        if items.len() != 3 {
                            return bad(self, "define expects (define name value)");
                        }
                        self.resolve(items[2], scope, false)?
                    } else {
                        if items.len() < 4 {
                            return bad(self, "defun expects (defun name (params) body ...)");
                        }
                        // Recursion goes through the global table, so no self slot.
                        self.resolve_lambda(None, items[2], &items[3..], scope)?
                    };
                    let g = Word::global(self.global_id(name));
                    return Ok(self.code(&[Word::op(OP_DEFINE), g, value]));
                }
            }
        }
        let mut call = Vec::with_capacity(items.len());
        for it in items {
            call.push(self.resolve(it, scope, false)?);
        }
        Ok(self.code(&call))
    }

    /// Scope inside the body is: captured..., [self], p1 ... pn. Arguments
    /// are consed on in order at call time, so the last parameter is VAR(0).
    fn resolve_lambda(&mut self, name: Option<u32>, params: Word, body: &[Word], scope: &mut Vec<u32>) -> Res {
        let params = self.items(params)?;
        let outer = scope.len();
        if let Some(n) = name {
            scope.push(n);
        }
        for p in &params {
            match p.as_imm(SUB_SYM) {
                Some(s) => scope.push(s),
                None => {
                    scope.truncate(outer);
                    return Err(format!("parameter is not a symbol: {}", self.show(*p)));
                }
            }
        }
        let body = self.resolve_seq(body, scope, false);
        scope.truncate(outer);
        let nparams = Word::int(params.len() as i32).unwrap();
        Ok(self.code(&[Word::op(OP_LAMBDA), nparams, Word::bool(name.is_some()), body?]))
    }

    fn resolve_seq(&mut self, forms: &[Word], scope: &mut Vec<u32>, top: bool) -> Res {
        let mut out = Vec::new();
        for (i, &form) in forms.iter().enumerate() {
            if let Some((name, value)) = self.as_let(form, scope)? {
                let value = self.resolve(value, scope, false)?;
                scope.push(name);
                let body = if i + 1 == forms.len() {
                    Ok(Word::var(0))
                } else {
                    self.resolve_seq(&forms[i + 1..], scope, false)
                };
                scope.pop();
                out.push(self.code(&[Word::op(OP_LET), value, body?]));
                break;
            }
            out.push(self.resolve(form, scope, top)?);
        }
        Ok(match out.len() {
            0 => Word::NIL,
            1 => out[0],
            _ => {
                out.insert(0, Word::op(OP_DO));
                self.code(&out)
            }
        })
    }

    fn as_let(&self, form: Word, scope: &[u32]) -> Result<Option<(u32, Word)>, String> {
        if !self.heap.is(form, PAIR) {
            return Ok(None);
        }
        match self.heap.get(form, 0).as_imm(SUB_SYM) {
            Some(s) if s == self.special.let_ && !scope.contains(&s) => {}
            _ => return Ok(None),
        }
        let items = self.items(form)?;
        match (items.len(), items.get(1).and_then(|n| n.as_imm(SUB_SYM))) {
            (3, Some(name)) => Ok(Some((name, items[2]))),
            _ => Err(format!("let expects (let name value): {}", self.show(form))),
        }
    }

    /// Deep-copy quoted data into permanent cells.
    fn copy(&mut self, d: Word) -> Res {
        if !self.heap.is(d, PAIR) {
            return Ok(d);
        }
        let mut items = self.items(d)?;
        for it in items.iter_mut() {
            *it = self.copy(*it)?;
        }
        Ok(self.code(&items))
    }
}
