//! Data to code. After this pass no names exist at runtime:
//!
//!   local variable   -> VAR(n)      skip n environment cells
//!   anything else    -> GLOBAL(i)   slot in the global table
//!   special forms    -> lists headed by an opcode
//!
//!   (QUOTE datum)
//!   (IF test then else)
//!   (LAMBDA nfixed flags body)   flags: 1 = named (self slot), 2 = rest parameter
//!   (DO e1 e2 ...)
//!   (LET value body)        body sees the value as VAR(0)
//!   (DEFINE global value)   top level only
//!   (MATCH depth pattern body otherwise)   see "match" below
//!   (IN depth expr)         expr in the environment depth cells down
//!
//! `let` and `define` are one word. At top level, and in a `do` there,
//! `(let x v)` is `(DEFINE x v)`: a global. Anywhere else it binds x for
//! the rest of the enclosing sequence, so `(do a (let x v) b c)` becomes
//! `(DO a (LET v (DO b c)))`. Environments are never mutated. A `defun`
//! that is not at top level is the same thing with a named lambda as the
//! value: a local function that can call itself and sees the bindings
//! before it.
//!
//! Local functions defined one after another can also see each other:
//! see `resolve_group`. A name used before the form of its body that
//! binds it is refused: see `variable`.
//!
//! Sugar is rewritten here and never reaches the machine:
//!
//!   (when c body ...)             -> (IF c (DO body ...) ())
//!   (cond (test body ...) ...)    -> nested IFs
//!   (case topic (value body ...)) -> LET topic, then IFs on (eq? topic value)
//!   (match topic (pattern body ...)) -> LET topic, then a MATCH for each
//!                                    clause: see "match" below
//!   (recv (pattern body ...) ...)  -> a match on (proc/recv), in a loop that
//!                                    drops a message nothing fits
//!   (and a b ...), (or a b ...)   -> LET a, then IF on it
//!   (fork body ...)               -> (proc/spawn (lambda () body ...))
//!
//! A `fork` whose value is thrown away, because it is a form of a sequence
//! other than the last, calls proc/spawn-detached instead: nobody holds the
//! pid, so the child's result is not kept for anyone.
//!
//! Three top-level forms manage names and produce no code of their own:
//!
//!   (alias new old)     make `new` another name for the global `old`. Both
//!                       resolve to one slot, so redefining `old` is seen
//!                       through `new`. A later definition of `new` gives it
//!                       a slot of its own again.
//!   (defun- ...)        as defun and define, and the name is recorded as
//!   (define- ...)       private: an implementation detail of its library.
//!
//! Code is allocated permanent: the collector neither frees nor scans it.
//!
//! The resolver also fills in the debug tables (see debug.rs): which source
//! line each stretch of code came from, and which function it belongs to.

use crate::heap::{FLOAT, PAIR, RECORD, STR};
use crate::machine::Vm;
use crate::word::*;

pub const OP_QUOTE: u32 = 0;
pub const OP_IF: u32 = 1;
pub const OP_LAMBDA: u32 = 2;
pub const OP_DO: u32 = 3;
pub const OP_LET: u32 = 4;
pub const OP_DEFINE: u32 = 5;
pub const OP_MATCH: u32 = 6;

/// In the pattern of an OP_MATCH: bind what is here, or let it be anything.
pub const PAT_BIND: u32 = 7;
pub const PAT_ANY: u32 = 8;

/// (IN depth expr): expr, in the environment `depth` cells down from here.
pub const OP_IN: u32 = 9;

pub const LAMBDA_SELF: i32 = 1;
pub const LAMBDA_REST: i32 = 2;

/// A scope entry no source symbol can match: a temporary made by sugar.
const HIDDEN: u32 = u32::MAX;

/// Whether the first name in a list pattern makes it a pattern for a
/// record: it has a namespace, and is not one of the other things a name in
/// a pattern can be.
fn names_a_class(name: &str) -> bool {
    !name.starts_with('^')
        && !name.starts_with("...")
        && name.split_once('/').is_some_and(|(space, rest)| !space.is_empty() && !rest.is_empty())
}

/// What a binding form binds its name to.
enum Bound {
    Value(Word),
    Function(Word, Vec<Word>),
}

/// The trace label of a lambda with no name.
pub const ANONYMOUS: u32 = u32::MAX;

type Res = Result<Word, String>;

/// How deeply code may be nested: forms inside forms, and patterns inside
/// patterns. Each level is several calls deep in the resolver, on the
/// stack of whatever thread the machine is running on, and a program can
/// make code out of data nested as deeply as it likes. Measured on a 1 MB
/// stack, the worst kind of form (a lambda in a lambda, or a let in a do)
/// overflowed at about 780 levels in an optimized build and 80 in a debug
/// one, where every call takes ten times the room. Real code nests twenty
/// or thirty deep. Quoted data is not code, and has no limit.
pub const MAX_DEPTH: u32 = if cfg!(debug_assertions) { 64 } else { 400 };

impl Vm {
    pub fn resolve_top(&mut self, datum: Word) -> Res {
        self.depth = 0;
        self.heap.perm = true;
        self.groups.clear();
        self.later.clear();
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

    /// A code list, all on the current line.
    fn code(&mut self, items: &[Word]) -> Word {
        self.note_line(self.cur_line);
        self.list(PAIR, items)
    }

    fn line_of(&self, datum: Word) -> u32 {
        match datum.is_cell().then(|| self.datum_lines.get(&(datum.index() as u32))) {
            Some(Some(&line)) => line,
            _ => self.cur_line,
        }
    }

    fn resolve(&mut self, d: Word, scope: &mut Vec<u32>, top: bool) -> Res {
        // Code inside code is resolved by calls inside calls, on the stack
        // of the machine this runs on, which has an end. Data can be made
        // into code by a program, and nested as deeply as it likes.
        if self.depth == MAX_DEPTH {
            return Err(format!("code is nested more than {MAX_DEPTH} deep"));
        }
        self.depth += 1;
        let outer = self.cur_line;
        self.cur_line = self.line_of(d);
        let r = self.resolve_form(d, scope, top);
        self.cur_line = outer;
        self.depth -= 1;
        r
    }

    fn resolve_form(&mut self, d: Word, scope: &mut Vec<u32>, top: bool) -> Res {
        if let Some(s) = d.as_imm(SUB_SYM) {
            return self.variable(s, scope);
        }
        if !self.heap.is(d, PAIR) {
            return self.copy(d); // literals, including strings and floats
        }
        let items = self.items(d)?;
        if let Some(s) = items[0].as_imm(SUB_SYM) {
            if !self.is_local(s, scope) {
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
                            self.resolve_lambda(Some(name), name, items[2], &items[3..], scope)
                        }
                        Some(_) => bad(self, "lambda expects ([name] (params) body ...)"),
                        None => self.resolve_lambda(None, ANONYMOUS, items[1], &items[2..], scope),
                    };
                }
                if s == sp.when {
                    if items.len() < 3 {
                        return bad(self, "when expects (when test body ...)");
                    }
                    let test = self.resolve(items[1], scope, false)?;
                    let body = self.resolve_seq(&items[2..], scope, false)?;
                    return Ok(self.code(&[Word::op(OP_IF), test, body, Word::NIL]));
                }
                if s == sp.cond {
                    return self.resolve_clauses(&items[1..], None, scope);
                }
                if s == sp.case {
                    if items.len() < 2 {
                        return bad(self, "case expects (case topic (value body ...) ...)");
                    }
                    let topic = self.resolve(items[1], scope, false)?;
                    scope.push(HIDDEN);
                    let eq = Word::global(self.global_id(sp.eq));
                    let chain = self.resolve_clauses(&items[2..], Some(eq), scope);
                    scope.pop();
                    return Ok(self.code(&[Word::op(OP_LET), topic, chain?]));
                }
                if s == sp.match_ {
                    if items.len() < 2 {
                        return bad(self, "match expects (match topic (pattern body ...) ...)");
                    }
                    // a topic that is a local variable is matched where it is
                    let local = items[1].as_imm(SUB_SYM).and_then(|name| self.local(name, scope));
                    if let Some(at) = local {
                        return self.resolve_match(&items[2..], at, None, scope);
                    }
                    let topic = self.resolve(items[1], scope, false)?;
                    scope.push(HIDDEN);
                    let at = scope.len() - 1;
                    let chain = self.resolve_match(&items[2..], at, None, scope);
                    scope.truncate(at);
                    return Ok(self.code(&[Word::op(OP_LET), topic, chain?]));
                }
                if s == sp.recv {
                    if items.len() < 2 {
                        return bad(self, "recv expects (recv (pattern body ...) ...)");
                    }
                    return self.resolve_recv(&items[1..], scope);
                }
                if s == sp.fork {
                    return self.resolve_fork(d, sp.spawn, scope);
                }
                if s == sp.and || s == sp.or {
                    return self.resolve_logic(s == sp.and, &items[1..], scope);
                }
                if s == sp.do_ {
                    return self.resolve_seq(&items[1..], scope, top);
                }
                if s == sp.defrecord || s == sp.defrecord_private {
                    return self.resolve_defrecord(d, &items, s == sp.defrecord_private, top);
                }
                if s == sp.defgeneric || s == sp.defgeneric_private {
                    return self.resolve_defgeneric(d, &items, s == sp.defgeneric_private, top);
                }
                if s == sp.defmethod {
                    return self.resolve_defmethod(d, &items, scope);
                }
                if s == sp.next_method {
                    // (next-method argument ...), in a method: call the
                    // next one, with the methods after that
                    if self.local(sp.next_methods, scope).is_none() {
                        return bad(self, "next-method is for the body of a method");
                    }
                    let mut arguments = vec![self.variable(sp.next_methods, scope)?];
                    for item in &items[1..] {
                        arguments.push(self.resolve(*item, scope, false)?);
                    }
                    return Ok(self.call(sp.gen_next, &arguments));
                }
                let private = s == sp.define_private || s == sp.defun_private;
                let is_define = s == sp.let_ || s == sp.define || s == sp.define_private;
                let is_defun = s == sp.defun || s == sp.defun_private;
                if (is_define || is_defun) && !top {
                    // a local: bound for the rest of the sequence, which here
                    // is nothing more
                    return self.resolve_seq(&[d], scope, false);
                }
                if s == sp.alias {
                    let names: Vec<Option<u32>> = items[1..].iter().map(|n| n.as_imm(SUB_SYM)).collect();
                    let (true, [Some(new), Some(old)]) = (top, names.as_slice()) else {
                        return bad(self, "alias expects (alias new old), at top level");
                    };
                    let Some(&slot) = self.global_ids.get(old) else {
                        return bad(self, "alias of a name that is not defined");
                    };
                    if self.global_ids.get(new).is_some_and(|&existing| existing != slot) {
                        return bad(self, "alias would replace an existing name");
                    }
                    // an alias of an alias is an alias of what that names
                    let target = self.aliases.get(old).copied().unwrap_or(*old);
                    self.global_ids.insert(*new, slot);
                    self.aliases.insert(*new, target);
                    self.note_definition(*new);
                    return Ok(self.code(&[Word::op(OP_QUOTE), Word::sym(*new)]));
                }
                if is_define || is_defun {
                    let name = items.get(1).and_then(|n| n.as_imm(SUB_SYM));
                    let name = match name {
                        Some(name) if is_defun || items.len() == 3 => name,
                        _ if is_define => {
                            let word = &self.symbols[s as usize];
                            return Err(format!("{word} expects ({word} name value): {}", self.show(d)));
                        }
                        _ => return bad(self, "malformed definition"),
                    };
                    let value = if is_define {
                        // the value may still mean what the name used to
                        let value = self.resolve(items[2], scope, false)?;
                        self.unalias(name);
                        value
                    } else {
                        if items.len() < 4 {
                            return bad(self, "defun expects (defun name (params) body ...)");
                        }
                        // Recursion goes through the global table, so no self
                        // slot; and the body must see the new function.
                        self.unalias(name);
                        self.resolve_lambda(None, name, items[2], &items[3..], scope)?
                    };
                    return Ok(self.definition_of(name, private, value));
                }
            }
        }
        let mut call = Vec::with_capacity(items.len());
        for it in items {
            call.push(self.resolve(it, scope, false)?);
        }
        Ok(self.code(&call))
    }

    /// The code that gives a global its value, with the name noted as
    /// defined here, and as private or not.
    fn definition_of(&mut self, name: u32, private: bool, value: Word) -> Word {
        if private {
            self.private.insert(name);
        } else {
            self.private.remove(&name);
        }
        self.note_definition(name);
        let g = Word::global(self.global_id(name));
        self.code(&[Word::op(OP_DEFINE), g, value])
    }

    /// Something quoted, as code. `datum` is already permanent, or is not
    /// a cell at all.
    fn quoted(&mut self, datum: Word) -> Word {
        self.code(&[Word::op(OP_QUOTE), datum])
    }

    /// The symbols in a list, for one of the defining forms.
    fn names(&self, list: Word, form: Word) -> Result<Vec<u32>, String> {
        let names: Option<Vec<u32>> = self.items(list)?.iter().map(|item| item.as_imm(SUB_SYM)).collect();
        names.ok_or_else(|| format!("a name is not a symbol: {}", self.show(form)))
    }

    /// `(defrecord name (parent) (slot ...))` as
    /// `(define name (rec/define 'name 'parent '(slot ...)))`. With `()`
    /// for `(parent)` the class has no parent.
    fn resolve_defrecord(&mut self, form: Word, items: &[Word], private: bool, top: bool) -> Res {
        let word = self.symbols[items[0].as_imm(SUB_SYM).unwrap() as usize].clone();
        let bad = |vm: &Vm, what: &str| Err(format!("{word} {what}: {}", vm.show(form)));
        if !top {
            return bad(self, "is for the top level");
        }
        let (Some(name), 4) = (items.get(1).and_then(|n| n.as_imm(SUB_SYM)), items.len()) else {
            return bad(self, "expects (name (parent) (slot ...))");
        };
        let parents = self.names(items[2], form)?;
        let slots = self.names(items[3], form)?;
        if parents.len() > 1 {
            return bad(self, "allows one parent");
        }
        let parent = parents.first().map_or(Word::NIL, |&parent| Word::sym(parent));
        let slots: Vec<Word> = slots.into_iter().map(Word::sym).collect();
        let slots = self.code(&slots);
        let arguments = [self.quoted(Word::sym(name)), self.quoted(parent), self.quoted(slots)];
        let value = self.call(self.special.rec_define, &arguments);
        self.unalias(name);
        Ok(self.definition_of(name, private, value))
    }

    /// `(defgeneric name (parameter ...))` as `(define name (gen/define
    /// 'name n))`, where n is how many parameters there are before any
    /// rest parameter, and four at most. The parameters are otherwise only
    /// for whoever reads the definition.
    fn resolve_defgeneric(&mut self, form: Word, items: &[Word], private: bool, top: bool) -> Res {
        let word = self.symbols[items[0].as_imm(SUB_SYM).unwrap() as usize].clone();
        let bad = |vm: &Vm, what: &str| Err(format!("{word} {what}: {}", vm.show(form)));
        if !top {
            return bad(self, "is for the top level");
        }
        let (Some(name), 3) = (items.get(1).and_then(|n| n.as_imm(SUB_SYM)), items.len()) else {
            return bad(self, "expects (name (parameter ...))");
        };
        let parameters = self.names(items[2], form)?;
        let required = parameters.iter().filter(|&&p| !self.symbols[p as usize].starts_with("...")).count();
        if required == 0 {
            return bad(self, "needs a parameter to choose a method by");
        }
        let chosen = Word::int(required.min(crate::records::MAX_CHOSEN) as i32).unwrap();
        let arguments = [self.quoted(Word::sym(name)), chosen];
        let value = self.call(self.special.gen_define, &arguments);
        self.unalias(name);
        Ok(self.definition_of(name, private, value))
    }

    /// `(defmethod name ((p class) q ...) body ...)` as
    /// `(gen/add name '(class any ...) (lambda (next p q ...) body ...))`.
    /// A parameter written as a name alone is of the class `any`. The
    /// first parameter of the lambda is one no program can name; the form
    /// `(next-method ...)` in the body is what uses it.
    fn resolve_defmethod(&mut self, form: Word, items: &[Word], scope: &mut Vec<u32>) -> Res {
        let bad = |vm: &Vm, what: &str| Err(format!("defmethod {what}: {}", vm.show(form)));
        let (Some(name), true) = (items.get(1).and_then(|n| n.as_imm(SUB_SYM)), items.len() >= 4) else {
            return bad(self, "expects (name ((parameter class) ...) body ...)");
        };
        let sp = self.special;
        let mut parameters = vec![Word::sym(sp.next_methods)];
        let mut classes = Vec::new();
        for (place, &parameter) in self.items(items[2])?.iter().enumerate() {
            let choosing = place < crate::records::MAX_CHOSEN;
            if let Some(plain) = parameter.as_imm(SUB_SYM) {
                parameters.push(parameter);
                if choosing && !self.symbols[plain as usize].starts_with("...") {
                    classes.push(Word::sym(sp.any));
                }
                continue;
            }
            let pair = if self.heap.is(parameter, PAIR) { self.items(parameter)? } else { Vec::new() };
            match pair.as_slice() {
                [name, class] if name.as_imm(SUB_SYM).is_some() && class.as_imm(SUB_SYM).is_some() => {
                    if !choosing {
                        return bad(self, "chooses by its first four parameters at most");
                    }
                    parameters.push(*name);
                    classes.push(*class);
                }
                _ => return bad(self, "expects each parameter as a name or (name class)"),
            }
        }
        if classes.is_empty() {
            return bad(self, "needs a parameter to be chosen by");
        }
        let generic = self.variable(name, scope)?;
        let classes = self.code(&classes);
        let classes = self.quoted(classes);
        let function = self.resolve_lambda_of(None, name, &parameters, &items[3..], scope)?;
        Ok(self.call(sp.gen_add, &[generic, classes, function]))
    }

    /// Where a name is in the scope, if a local variable is what it means
    /// here. A function of a group being resolved hides a variable outside
    /// the group that has its name.
    fn local(&self, s: u32, scope: &[u32]) -> Option<usize> {
        let pos = scope.iter().rposition(|&x| x == s)?;
        match self.sibling(s) {
            Some((base, _)) if pos < base => None,
            _ => Some(pos),
        }
    }

    /// The innermost group being resolved that has a function of this name:
    /// how long the scope was where the group began, and the function's
    /// LAMBDA node.
    fn sibling(&self, s: u32) -> Option<(usize, Word)> {
        self.groups.iter().rev().find_map(|(base, members)| {
            members.iter().rev().find(|&&(name, _)| name == s).map(|&(_, node)| (*base, node))
        })
    }

    /// Whether a name means something local here, so that it is not a
    /// special form.
    fn is_local(&self, s: u32, scope: &[u32]) -> bool {
        scope.contains(&s) || self.sibling(s).is_some()
    }

    /// A name as an expression: a local variable, a function of the group
    /// this code is in, or a global.
    ///
    /// A name that a later form of an enclosing body binds, and that is
    /// not a global with a value now, is refused: the code would look for
    /// a global when it ran, and the local it was written for does not
    /// exist yet where this code is.
    fn variable(&mut self, s: u32, scope: &[u32]) -> Res {
        if let Some(pos) = self.local(s, scope) {
            return Ok(Word::var((scope.len() - 1 - pos) as u32));
        }
        if let Some((base, node)) = self.sibling(s) {
            let depth = Word::int((scope.len() - base) as i32).unwrap();
            return Ok(self.code(&[Word::op(OP_IN), depth, node]));
        }
        let defined = self.global_ids.get(&s).is_some_and(|&g| self.globals[g as usize] != Word::UNBOUND);
        if !defined && self.later.contains(&s) {
            let name = &self.symbols[s as usize];
            return Err(format!("{name} is bound later in this body; code before it cannot see it"));
        }
        Ok(Word::global(self.global_id(s)))
    }

    /// A name that is being defined stops being an alias, and gets a slot
    /// of its own. Code resolved earlier keeps meaning what it meant.
    fn unalias(&mut self, name: u32) {
        if self.aliases.remove(&name).is_some() {
            self.global_ids.remove(&name);
        }
    }

    /// Remember where a global's definition is in its source text.
    fn note_definition(&mut self, name: u32) {
        match self.cur_form {
            Some(span) => {
                self.defs.insert(name, span);
                self.def_recorded = true;
            }
            None => {
                self.defs.remove(&name); // made by code/eval: no text to show
            }
        }
    }

    /// `cond` clauses, or `case` clauses when `eq` is given. In a case the
    /// topic is VAR(0) wherever a test is evaluated.
    fn resolve_clauses(&mut self, clauses: &[Word], eq: Option<Word>, scope: &mut Vec<u32>) -> Res {
        let Some((&clause, rest)) = clauses.split_first() else {
            return Ok(Word::NIL);
        };
        if !self.heap.is(clause, PAIR) {
            return Err(format!("clause is not a list: {}", self.show(clause)));
        }
        let items = self.items(clause)?;
        let outer = self.cur_line;
        self.cur_line = self.line_of(clause);
        let r = self.resolve_clause(&items, rest, eq, scope);
        self.cur_line = outer;
        r
    }

    fn resolve_clause(&mut self, items: &[Word], rest: &[Word], eq: Option<Word>, scope: &mut Vec<u32>) -> Res {
        let mut test = self.resolve(items[0], scope, false)?;
        if let Some(eq) = eq {
            // A literal boolean is the test itself: (#true default ...)
            if items[0] != Word::TRUE && items[0] != Word::FALSE {
                test = self.code(&[eq, Word::var(0), test]);
            }
        }
        let body = self.resolve_seq(&items[1..], scope, false)?;
        let otherwise = self.resolve_clauses(rest, eq, scope)?;
        Ok(self.code(&[Word::op(OP_IF), test, body, otherwise]))
    }

    // -- match ------------------------------------------------------------------
    //
    // A pattern is:
    //
    //   _              anything, binding nothing
    //   name           anything, bound to name
    //   a literal      a number, a string, #true, #false or (), by eq?
    //   'x  :x  '(..)  quoted data, by eq?
    //   ^name          the value the variable name has, by eq?
    //   (p ...)        a list of exactly that many items, each fitting its
    //                  pattern
    //   (p ... ...r)   a list of at least that many; r is bound to the rest
    //   (ns/class p ...)  a record of that class, or of one that inherits
    //                  from it, each slot fitting its pattern. ...r works
    //                  here too
    //
    // A list pattern is told from a record pattern by how the first name is
    // spelt: one with a namespace is a class. Whether a class of that name
    // exists yet is not asked, since then the meaning of a pattern would
    // depend on what had been loaded before it.
    //
    // match is the one piece of sugar the machine does see. A clause is
    //
    //   (MATCH depth pattern body otherwise)
    //
    // where depth says which variable is the topic. In one step the machine
    // sets the pattern against the topic; if it fits, the parts the pattern
    // names are added to the environment and body is evaluated there, and
    // if not, otherwise is, which is the next clause. Nothing is pushed, so
    // a body is in tail position.
    //
    // It was first written as IFs on tests and a LET for each name, with no
    // help from the machine. That cost several calls for every clause tried,
    // and a loop over a list written with it took nearly twice the steps of
    // one written with car and cdr.
    //
    // The pattern is stored in the shape of what it fits: a pair for a
    // pair, () for (), a number or a symbol or a string for itself, and
    // PAT_BIND or PAT_ANY where anything will do. Quoted data that is a
    // pair is kept as (QUOTE data), to tell it from a pattern. ^name is the
    // VAR or GLOBAL that name would be as an expression there: a variable
    // outside the match, never a name the same pattern binds, since those
    // are not in the environment until the whole pattern has fitted.
    //
    // A record pattern is a RECORD cell, (class . (count . patterns)), so
    // that list patterns pay nothing for there being such a thing. The
    // class is a VAR or GLOBAL too, where a record has a number. `count` is
    // how many slots there are patterns for, or -1 less that when a rest
    // pattern follows. The patterns end in PAT_ANY and not in (), because a
    // record of an inheriting class has more slots after these.

    /// (recv (pattern body ...) ...) takes the next message and matches it.
    /// A message nothing fits is handed to proc/dead-letter, and the next is
    /// taken; so the whole is a function that calls itself:
    ///
    ///   ((lambda again ()
    ///       (match (proc/recv)
    ///           clause ...
    ///           (message (proc/dead-letter message) (again)))))
    ///
    /// The clause bodies are in tail position still. When the last pattern
    /// fits anything there is nothing to drop, and it is a plain match.
    fn resolve_recv(&mut self, clauses: &[Word], scope: &mut Vec<u32>) -> Res {
        let sp = self.special;
        let receive = Word::global(self.global_id(sp.proc_recv));
        let receive = self.code(&[receive]);
        let last = *clauses.last().unwrap();
        let fits_anything = if self.heap.is(last, PAIR) {
            let pattern = self.pattern(self.heap.get(last, 0), &mut Vec::new(), scope)?;
            pattern.as_imm(SUB_OP).is_some()
        } else {
            false
        };
        if fits_anything {
            scope.push(HIDDEN);
            let at = scope.len() - 1;
            let chain = self.resolve_match(clauses, at, None, scope);
            scope.truncate(at);
            return Ok(self.code(&[Word::op(OP_LET), receive, chain?]));
        }
        let first_cell = self.heap.perm_mark();
        scope.push(HIDDEN); // the function itself
        let again = scope.len() - 1;
        scope.push(HIDDEN); // the message
        let chain = self.resolve_match(clauses, again + 1, Some(again), scope);
        scope.truncate(again);
        let body = self.code(&[Word::op(OP_LET), receive, chain?]);
        let lambda = self.code(&[Word::op(OP_LAMBDA), Word::int(0).unwrap(), Word::int(LAMBDA_SELF).unwrap(), body]);
        self.functions.push((first_cell, self.heap.perm_mark(), sp.recv));
        Ok(self.code(&[lambda]))
    }

    /// The clauses of a match whose topic is the scope entry `at`. A value
    /// nothing fits is an error; or, in a recv, a dead letter, after which
    /// the function at the scope entry `again` is called.
    fn resolve_match(&mut self, clauses: &[Word], at: usize, again: Option<usize>, scope: &mut Vec<u32>) -> Res {
        let Some((&clause, rest)) = clauses.split_first() else {
            // nothing fitted
            let topic = Word::var((scope.len() - 1 - at) as u32);
            return Ok(match again {
                None => self.call(self.special.no_match, &[topic]),
                Some(again) => {
                    let drop = self.call(self.special.dead_letter, &[topic]);
                    let retry = self.code(&[Word::var((scope.len() - 1 - again) as u32)]);
                    self.code(&[Word::op(OP_DO), drop, retry])
                }
            });
        };
        if !self.heap.is(clause, PAIR) {
            return Err(format!("clause is not a list: {}", self.show(clause)));
        }
        let items = self.items(clause)?;
        let outer = self.cur_line;
        self.cur_line = self.line_of(clause);
        let r = self.resolve_match_clause(&items, rest, at, again, scope);
        self.cur_line = outer;
        r
    }

    fn resolve_match_clause(
        &mut self,
        items: &[Word],
        rest: &[Word],
        at: usize,
        again: Option<usize>,
        scope: &mut Vec<u32>,
    ) -> Res {
        let mut names = Vec::new();
        self.pattern_held.clear();
        let pattern = self.pattern(items[0], &mut names, scope)?;
        // ^name is a variable outside the match. With the same name bound
        // in the pattern it would read as that one, which it is not.
        if let Some(&both) = self.pattern_held.iter().find(|held| names.contains(held)) {
            let name = &self.symbols[both as usize];
            return Err(format!("a pattern both binds {name} and asks for ^{name}, which is the {name} outside it"));
        }
        let depth = Word::int((scope.len() - 1 - at) as i32).unwrap();
        let outer = scope.len();
        scope.extend_from_slice(&names);
        let body = self.resolve_seq(&items[1..], scope, false);
        scope.truncate(outer);
        let body = body?;
        // after a pattern that fits anything, no clause can be reached
        let otherwise = if pattern.as_imm(SUB_OP).is_some() { Word::NIL } else { self.resolve_match(rest, at, again, scope)? };
        Ok(self.code(&[Word::op(OP_MATCH), depth, pattern, body, otherwise]))
    }

    /// A call of a global function.
    fn call(&mut self, f: u32, arguments: &[Word]) -> Word {
        let mut form = vec![Word::global(self.global_id(f))];
        form.extend_from_slice(arguments);
        self.code(&form)
    }

    /// A pattern as the machine wants it, and the names it binds, in the
    /// order the machine will bind them: left to right.
    fn pattern(&mut self, p: Word, names: &mut Vec<u32>, scope: &[u32]) -> Res {
        if self.depth == MAX_DEPTH {
            return Err(format!("code is nested more than {MAX_DEPTH} deep"));
        }
        self.depth += 1;
        let r = self.pattern_in(p, names, scope);
        self.depth -= 1;
        r
    }

    fn pattern_in(&mut self, p: Word, names: &mut Vec<u32>, scope: &[u32]) -> Res {
        let sp = self.special;
        let mut name = |vm: &Vm, s: u32| {
            if s == sp.underscore {
                return Ok(Word::op(PAT_ANY));
            }
            if names.contains(&s) {
                return Err(format!("a pattern binds {} twice", vm.symbols[s as usize]));
            }
            names.push(s);
            Ok(Word::op(PAT_BIND))
        };
        if let Some(s) = p.as_imm(SUB_SYM) {
            if self.symbols[s as usize].starts_with("...") {
                return Err(format!("a rest pattern must come last in a list: {}", self.show(p)));
            }
            // ^name: the value a variable has now, as a reference to it
            if let Some(held) = self.symbols[s as usize].strip_prefix('^').map(str::to_string) {
                if held.is_empty() {
                    return Err("^ in a pattern must be followed by a variable's name".to_string());
                }
                let held = self.intern(&held);
                self.pattern_held.push(held);
                return self.variable(held, scope);
            }
            return name(self, s);
        }
        if !self.heap.is(p, PAIR) {
            // (), a number, a string or a boolean
            return self.copy(p);
        }
        let mut items = self.items(p)?;
        if items[0].as_imm(SUB_SYM) == Some(sp.quote) {
            if items.len() != 2 {
                return Err(format!("quote expects one argument: {}", self.show(p)));
            }
            let datum = self.copy(items[1])?;
            return Ok(if self.heap.is(datum, PAIR) { self.code(&[Word::op(OP_QUOTE), datum]) } else { datum });
        }
        let rest = match items.last().and_then(|last| last.as_imm(SUB_SYM)) {
            Some(s) => match self.symbols[s as usize].strip_prefix("...").map(str::to_string) {
                Some(rest) if rest.is_empty() => {
                    return Err(format!("a rest pattern must be named: {}", self.show(p)));
                }
                Some(rest) => {
                    items.pop();
                    Some(self.intern(&rest))
                }
                None => None,
            },
            None => None,
        };
        let class = match items.first().and_then(|first| first.as_imm(SUB_SYM)) {
            Some(s) if names_a_class(&self.symbols[s as usize]) => {
                items.remove(0);
                let class = self.variable(s, scope)?;
                if class.is_cell() {
                    let name = &self.symbols[s as usize];
                    return Err(format!("{name} in a pattern must be a class, and is a function here: {}", self.show(p)));
                }
                Some(class)
            }
            _ => None,
        };
        let mut patterns = Vec::new();
        for &item in &items {
            patterns.push(self.pattern(item, names, scope)?);
        }
        let mut pattern = match rest {
            Some(rest) => {
                let mut name = |vm: &Vm, s: u32| {
                    if s == sp.underscore {
                        return Ok(Word::op(PAT_ANY));
                    }
                    if names.contains(&s) {
                        return Err(format!("a pattern binds {} twice", vm.symbols[s as usize]));
                    }
                    names.push(s);
                    Ok(Word::op(PAT_BIND))
                };
                name(self, rest)?
            }
            None if class.is_some() => Word::op(PAT_ANY),
            None => Word::NIL,
        };
        self.note_line(self.cur_line);
        for &item in patterns.iter().rev() {
            pattern = self.heap.alloc(PAIR, item, pattern);
        }
        let Some(class) = class else { return Ok(pattern) };
        let given = patterns.len() as i32;
        let count = Word::int(if rest.is_some() { -1 - given } else { given }).unwrap();
        let slots = self.heap.alloc(PAIR, count, pattern);
        Ok(self.heap.alloc(RECORD, class, slots))
    }

    /// (and a b c) -> (LET a (IF v (and b c) v)); `or` swaps the branches.
    fn resolve_logic(&mut self, is_and: bool, forms: &[Word], scope: &mut Vec<u32>) -> Res {
        match forms {
            [] => Ok(Word::bool(is_and)),
            [last] => self.resolve(*last, scope, false),
            [first, rest @ ..] => {
                let first = self.resolve(*first, scope, false)?;
                scope.push(HIDDEN);
                let rest = self.resolve_logic(is_and, rest, scope);
                scope.pop();
                let v = Word::var(0);
                let (then, els) = if is_and { (rest?, v) } else { (v, rest?) };
                let choice = self.code(&[Word::op(OP_IF), v, then, els]);
                Ok(self.code(&[Word::op(OP_LET), first, choice]))
            }
        }
    }

    /// Scope inside the body is: captured..., [self], p1 ... pn, [rest].
    /// Arguments are consed on in order at call time, so the last parameter
    /// is VAR(0). A final parameter written `...name` takes the remaining
    /// arguments as a list.
    ///
    /// `label` is the name traces show for it.
    fn resolve_lambda(
        &mut self,
        name: Option<u32>,
        label: u32,
        params: Word,
        body: &[Word],
        scope: &mut Vec<u32>,
    ) -> Res {
        let params = self.items(params)?;
        self.resolve_lambda_of(name, label, &params, body, scope)
    }

    /// As `resolve_lambda`, with the parameters already out of their list.
    fn resolve_lambda_of(
        &mut self,
        name: Option<u32>,
        label: u32,
        params: &[Word],
        body: &[Word],
        scope: &mut Vec<u32>,
    ) -> Res {
        let first_cell = self.heap.perm_mark();
        let outer = scope.len();
        let (nfixed, flags) = self.parameters(name, params, scope)?;
        let body = self.resolve_seq(body, scope, false);
        scope.truncate(outer);
        let node = self.code(&[Word::op(OP_LAMBDA), nfixed, flags, body?]);
        self.functions.push((first_cell, self.heap.perm_mark(), label));
        Ok(node)
    }

    /// Add a function's own name, if it has a self slot, and its parameters
    /// to the scope. Gives the count of fixed parameters and the flags, as
    /// a LAMBDA node holds them. On an error the scope is as it was.
    fn parameters(&mut self, name: Option<u32>, params: &[Word], scope: &mut Vec<u32>) -> Result<(Word, Word), String> {
        let outer = scope.len();
        if let Some(n) = name {
            scope.push(n);
        }
        let mut flags = if name.is_some() { LAMBDA_SELF } else { 0 };
        let mut nfixed = params.len();
        for (i, p) in params.iter().enumerate() {
            let Some(mut s) = p.as_imm(SUB_SYM) else {
                scope.truncate(outer);
                return Err(format!("parameter is not a symbol: {}", self.show(*p)));
            };
            if let Some(rest) = self.symbols[s as usize].strip_prefix("...") {
                if i + 1 != params.len() || rest.is_empty() {
                    scope.truncate(outer);
                    return Err(format!("a rest parameter must be named and come last: {}", self.show(*p)));
                }
                let rest = rest.to_string();
                s = self.intern(&rest);
                flags |= LAMBDA_REST;
                nfixed -= 1;
            }
            scope.push(s);
        }
        Ok((Word::int(nfixed as i32).unwrap(), Word::int(flags).unwrap()))
    }

    /// Local functions defined one after another, each able to refer to
    /// every other. Gives the value each is bound to, in order, for
    /// (LET v1 (LET v2 ... rest)).
    ///
    /// All of them close over one environment, E: the one where the first
    /// is defined. So inside any of them, another is "the closure of its
    /// LAMBDA node over E", and that is what a reference to it makes:
    /// (IN depth node), where depth is how far the environment has grown
    /// from E at the reference. Nothing is ever added to E. A function
    /// refers to itself by its self slot, as any named lambda does.
    ///
    /// The nodes are made first, without bodies, so that each body can hold
    /// the others' nodes; a body is put into its node when it is resolved.
    fn resolve_group(&mut self, members: &[(Word, u32, Word, Vec<Word>)], scope: &mut Vec<u32>) -> Result<Vec<Word>, String> {
        let base = scope.len();
        let mut nodes = Vec::new();
        for &(_, name, params, _) in members {
            let params = self.items(params)?;
            let (nfixed, flags) = self.parameters(Some(name), &params, scope)?;
            scope.truncate(base);
            nodes.push((name, self.code(&[Word::op(OP_LAMBDA), nfixed, flags, Word::NIL])));
        }
        self.groups.push((base, nodes.clone()));
        let mut failed = None;
        for (&(form, name, params, ref body), &(_, node)) in members.iter().zip(&nodes) {
            let outer = self.cur_line;
            self.cur_line = self.line_of(form);
            let first_cell = self.heap.perm_mark();
            let resolved = match self.items(params).and_then(|params| self.parameters(Some(name), &params, scope)) {
                Ok(_) => self.resolve_seq(body, scope, false),
                Err(e) => Err(e),
            };
            scope.truncate(base);
            self.cur_line = outer;
            match resolved {
                Ok(code) => {
                    let slot = self.heap.get(self.heap.get(self.heap.get(node, 1), 1), 1);
                    self.heap.set(slot, 0, code);
                    self.functions.push((first_cell, self.heap.perm_mark(), name));
                }
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        self.groups.pop();
        if let Some(e) = failed {
            return Err(e);
        }
        // The first is made where E is the environment. Each one after it
        // is made with those before it already bound, so E is further down.
        let mut values = Vec::new();
        for (i, &(_, node)) in nodes.iter().enumerate() {
            values.push(match i {
                0 => node,
                _ => self.code(&[Word::op(OP_IN), Word::int(i as i32).unwrap(), node]),
            });
        }
        Ok(values)
    }

    /// `(fork body ...)` as a call of `spawn` on a thunk.
    fn resolve_fork(&mut self, form: Word, spawn: u32, scope: &mut Vec<u32>) -> Res {
        let items = self.items(form)?;
        if items.len() < 2 {
            return Err(format!("fork expects (fork body ...): {}", self.show(form)));
        }
        let fork = self.special.fork;
        let spawn = Word::global(self.global_id(spawn));
        let thunk = self.resolve_lambda(None, fork, Word::NIL, &items[1..], scope)?;
        Ok(self.code(&[spawn, thunk]))
    }

    /// Whether a form is `(fork ...)`, with `fork` not a local name.
    fn is_fork(&self, form: Word, scope: &[u32]) -> bool {
        self.heap.is(form, PAIR)
            && self.heap.get(form, 0).as_imm(SUB_SYM).is_some_and(|s| s == self.special.fork && !self.is_local(s, scope))
    }

    /// A sequence of forms. While it is resolved, the names its binding
    /// forms bind are remembered, so that code which uses one before its
    /// form can be refused: see `variable`.
    fn resolve_seq(&mut self, forms: &[Word], scope: &mut Vec<u32>, top: bool) -> Res {
        let mark = self.later.len();
        for &form in forms {
            if let Ok(Some((name, _))) = self.as_binding(form, scope, top) {
                self.later.push(name);
            }
        }
        let r = self.resolve_forms(forms, scope, top);
        self.later.truncate(mark);
        r
    }

    /// Each form of a sequence keeps its own line, so a frame waiting in
    /// the middle of a body reports the statement it is waiting on.
    fn resolve_forms(&mut self, forms: &[Word], scope: &mut Vec<u32>, top: bool) -> Res {
        let mut out = Vec::new();
        let mut lines = Vec::new();
        for (i, &form) in forms.iter().enumerate() {
            lines.push(self.line_of(form));
            if let Some((name, bound)) = self.as_binding(form, scope, top)? {
                // what is bound: one value, or a group of functions
                let mut bindings = vec![(form, name)];
                let values = match bound {
                    Bound::Value(datum) => vec![self.resolve(datum, scope, false)?],
                    Bound::Function(params, body) => {
                        let mut members = vec![(form, name, params, body)];
                        for &next in &forms[i + 1..] {
                            match self.as_binding(next, scope, top)? {
                                Some((name, Bound::Function(params, body))) => members.push((next, name, params, body)),
                                _ => break,
                            }
                        }
                        bindings = members.iter().map(|&(form, name, _, _)| (form, name)).collect();
                        if let [(_, _, params, body)] = members.as_slice() {
                            // on its own: a named lambda, so that it can call itself
                            let outer = self.cur_line;
                            self.cur_line = self.line_of(form);
                            let lambda = self.resolve_lambda(Some(name), name, *params, body, scope);
                            self.cur_line = outer;
                            vec![lambda?]
                        } else {
                            self.resolve_group(&members, scope)?
                        }
                    }
                };
                let outer_scope = scope.len();
                scope.extend(bindings.iter().map(|&(_, name)| name));
                let rest = &forms[i + bindings.len()..];
                let body = if rest.is_empty() { Ok(Word::var(0)) } else { self.resolve_forms(rest, scope, false) };
                scope.truncate(outer_scope);
                let mut body = body?;
                let outer = self.cur_line;
                for (&(form, _), &value) in bindings.iter().zip(&values).rev() {
                    self.cur_line = self.line_of(form);
                    body = self.code(&[Word::op(OP_LET), value, body]);
                }
                self.cur_line = outer;
                out.push(body);
                break;
            }
            // a fork whose pid nobody takes keeps no result for anyone
            if i + 1 < forms.len() && self.is_fork(form, scope) {
                let outer = self.cur_line;
                self.cur_line = self.line_of(form);
                let call = self.resolve_fork(form, self.special.spawn_detached, scope);
                self.cur_line = outer;
                out.push(call?);
                continue;
            }
            out.push(self.resolve(form, scope, top)?);
        }
        Ok(match out.len() {
            0 => Word::NIL,
            1 => out[0],
            _ => {
                let mut list = Word::NIL;
                for (&item, &line) in out.iter().zip(&lines).rev() {
                    self.note_line(line);
                    list = self.heap.alloc(PAIR, item, list);
                }
                self.note_line(self.cur_line);
                self.heap.alloc(PAIR, Word::op(OP_DO), list)
            }
        })
    }

    /// Is this form a binding for the rest of its sequence? At top level
    /// nothing is: `let`, `define` and `defun` make globals there. Anywhere
    /// else `(let name value)` is, and `(define name value)`, which is the
    /// same thing, and `(defun name (params) body ...)`.
    fn as_binding(&self, form: Word, scope: &[u32], top: bool) -> Result<Option<(u32, Bound)>, String> {
        if top || !self.heap.is(form, PAIR) {
            return Ok(None);
        }
        let head = match self.heap.get(form, 0).as_imm(SUB_SYM) {
            Some(s) if !self.is_local(s, scope) => s,
            _ => return Ok(None),
        };
        let sp = &self.special;
        let is_let = head == sp.let_ || head == sp.define || head == sp.define_private;
        let is_defun = head == sp.defun || head == sp.defun_private;
        if !is_let && !is_defun {
            return Ok(None);
        }
        let items = self.items(form)?;
        let name = items.get(1).and_then(|n| n.as_imm(SUB_SYM));
        let word = &self.symbols[head as usize];
        match (is_let, items.len(), name) {
            (true, 3, Some(name)) => Ok(Some((name, Bound::Value(items[2])))),
            (true, _, _) => Err(format!("{word} expects ({word} name value): {}", self.show(form))),
            (false, n, Some(name)) if n >= 4 => Ok(Some((name, Bound::Function(items[2], items[3..].to_vec())))),
            (false, _, _) => Err(format!("{word} expects ({word} name (params) body ...): {}", self.show(form))),
        }
    }

    /// Deep-copy quoted data and literals into permanent cells. Lists
    /// inside lists are kept in `open` and not in calls of this function:
    /// quoted data may be nested as deeply as a program cares to build it.
    fn copy(&mut self, d: Word) -> Res {
        // each list being copied: its items, and how many are done
        let mut open: Vec<(Vec<Word>, usize)> = Vec::new();
        let mut next = d;
        loop {
            let mut copied = if self.heap.is(next, PAIR) {
                open.push((self.items(next)?, 0));
                None
            } else {
                Some(self.copy_atom(next))
            };
            loop {
                let Some((items, done)) = open.last_mut() else {
                    return Ok(copied.expect("a value that is not a list is copied at once"));
                };
                if let Some(value) = copied.take() {
                    items[*done] = value;
                    *done += 1;
                }
                if *done < items.len() {
                    next = items[*done];
                    break;
                }
                let (items, _) = open.pop().unwrap();
                copied = Some(self.code(&items));
            }
        }
    }

    /// Copy what is not a list.
    fn copy_atom(&mut self, d: Word) -> Word {
        if self.heap.is(d, STR) {
            let text = self.heap.str(d).to_string();
            return self.heap.alloc_str(&text);
        }
        if self.heap.is(d, FLOAT) {
            return self.heap.alloc_float(self.heap.float(d));
        }
        // A dictionary, a closure, a continuation or an address, in
        // data given to code/eval. It has no written form to copy, so
        // the code refers to the value itself. The collector does not
        // look inside code, and would free it: the machine holds it
        // from now on.
        if d.is_cell() && !self.heap.is_perm(d) {
            self.held.insert(d.index() as u32);
        }
        d
    }
}
