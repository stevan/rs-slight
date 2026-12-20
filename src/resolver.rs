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
//!
//! `(let x v)` binds x for the rest of the enclosing sequence, so
//! `(do a (let x v) b c)` becomes `(DO a (LET v (DO b c)))`. Environments
//! are never mutated. A `defun` that is not at top level is the same thing
//! with a named lambda as the value: a local function that can call itself
//! and sees the bindings before it.
//!
//! Sugar is rewritten here and never reaches the machine:
//!
//!   (when c body ...)             -> (IF c (DO body ...) ())
//!   (cond (test body ...) ...)    -> nested IFs
//!   (case topic (value body ...)) -> LET topic, then IFs on (eq? topic value)
//!   (match topic (pattern body ...)) -> LET topic, then for each clause an IF
//!                                    on the pattern's tests, and a LET for
//!                                    each name it binds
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

use crate::heap::{FLOAT, PAIR, STR};
use crate::machine::Vm;
use crate::word::*;

pub const OP_QUOTE: u32 = 0;
pub const OP_IF: u32 = 1;
pub const OP_LAMBDA: u32 = 2;
pub const OP_DO: u32 = 3;
pub const OP_LET: u32 = 4;
pub const OP_DEFINE: u32 = 5;

pub const LAMBDA_SELF: i32 = 1;
pub const LAMBDA_REST: i32 = 2;

/// A scope entry no source symbol can match: a temporary made by sugar.
const HIDDEN: u32 = u32::MAX;

/// What a binding form binds its name to.
enum Bound {
    Value(Word),
    Function(Word, Vec<Word>),
}

/// What a pattern asks of a part of the topic.
enum PatternTest {
    /// a list of exactly this many items, the first eq? to a literal if
    /// one is given
    Exactly(u32, Option<Word>),
    /// at least this many items, likewise
    AtLeast(u32, Option<Word>),
    Equal(Word),
}

/// One step from a part of a match's topic to a part of that.
#[derive(Clone, Copy)]
enum Step {
    /// the item at this position
    Item(u32),
    /// what is left after this many items
    Tail(u32),
}

/// The trace label of a lambda with no name.
pub const ANONYMOUS: u32 = u32::MAX;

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
        let outer = self.cur_line;
        self.cur_line = self.line_of(d);
        let r = self.resolve_form(d, scope, top);
        self.cur_line = outer;
        r
    }

    fn resolve_form(&mut self, d: Word, scope: &mut Vec<u32>, top: bool) -> Res {
        if let Some(s) = d.as_imm(SUB_SYM) {
            return Ok(match scope.iter().rposition(|&x| x == s) {
                Some(pos) => Word::var((scope.len() - 1 - pos) as u32),
                None => Word::global(self.global_id(s)),
            });
        }
        if !self.heap.is(d, PAIR) {
            return self.copy(d); // literals, including strings and floats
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
                if s == sp.let_ {
                    return self.resolve_seq(&[d], scope, false);
                }
                if (s == sp.defun || s == sp.defun_private) && !top {
                    // a local function: bound like a let, for the rest of the sequence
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
                let private = s == sp.define_private || s == sp.defun_private;
                let is_define = s == sp.define || s == sp.define_private;
                let is_defun = s == sp.defun || s == sp.defun_private;
                if is_define || is_defun {
                    if !top {
                        return bad(self, "define is only allowed at top level");
                    }
                    let name = items.get(1).and_then(|n| n.as_imm(SUB_SYM));
                    let (Some(name), true) = (name, items.len() >= 3) else {
                        return bad(self, "malformed definition");
                    };
                    let value = if is_define {
                        if items.len() != 3 {
                            return bad(self, "define expects (define name value)");
                        }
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
                    if private {
                        self.private.insert(name);
                    } else {
                        self.private.remove(&name);
                    }
                    self.note_definition(name);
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
    //   (p ...)        a list of exactly that many items, each fitting its
    //                  pattern
    //   (p ... ...r)   a list of at least that many; r is bound to the rest
    //
    // A clause becomes a test and a body:
    //
    //   ((:add n) body ...)
    //
    //   (IF (match/tagged? x 2 'add)
    //       (LET (match/item x 1) body ...)
    //       the clauses after it)
    //
    // A pattern with more to ask is nested IFs giving #true or #false, so
    // the test is one value and the clauses after are written once. A list
    // pattern asks first for the list's length, in one call, along with its
    // first item if that is a literal, and only then looks at the other
    // items, so no test can fail on a value of the wrong shape. The names are bound round the body alone: nothing of a pattern
    // is seen by the clauses after it or by the code after the match.
    //
    // The functions are called as globals, by number, so a local of the
    // same name does not change what a pattern means.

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
            let mut tests = Vec::new();
            self.lower_pattern(self.heap.get(last, 0), &mut Vec::new(), &mut tests, &mut Vec::new())?;
            tests.is_empty()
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
        let mut tests = Vec::new();
        let mut binds = Vec::new();
        self.lower_pattern(items[0], &mut Vec::new(), &mut tests, &mut binds)?;

        let sp = self.special;
        let mut test = Word::TRUE;
        for (what, path) in tests.iter().rev() {
            let part = self.part_code(path, at, scope.len());
            let count = |n: u32| Word::int(n as i32).unwrap();
            let one = match *what {
                PatternTest::Exactly(n, None) => self.call(sp.match_exactly, &[part, count(n)]),
                PatternTest::AtLeast(n, None) => self.call(sp.match_at_least, &[part, count(n)]),
                PatternTest::Exactly(n, Some(first)) => self.call(sp.match_tagged, &[part, count(n), first]),
                PatternTest::AtLeast(n, Some(first)) => self.call(sp.match_tagged_at_least, &[part, count(n), first]),
                PatternTest::Equal(literal) => self.call(sp.eq, &[part, literal]),
            };
            test = if test == Word::TRUE { one } else { self.code(&[Word::op(OP_IF), one, test, Word::FALSE]) };
        }

        let body = self.resolve_match_body(&binds, &items[1..], at, scope)?;
        if tests.is_empty() {
            // fits anything: the clauses after it can never be reached
            return Ok(body);
        }
        let otherwise = self.resolve_match(rest, at, again, scope)?;
        Ok(self.code(&[Word::op(OP_IF), test, body, otherwise]))
    }

    /// A LET for each name, innermost last, round the body.
    fn resolve_match_body(&mut self, binds: &[(u32, Vec<Step>)], body: &[Word], at: usize, scope: &mut Vec<u32>) -> Res {
        let Some(((name, path), more)) = binds.split_first() else {
            return self.resolve_seq(body, scope, false);
        };
        let value = self.part_code(path, at, scope.len());
        scope.push(*name);
        let inner = self.resolve_match_body(more, body, at, scope);
        scope.pop();
        Ok(self.code(&[Word::op(OP_LET), value, inner?]))
    }

    /// A call of a global function.
    fn call(&mut self, f: u32, arguments: &[Word]) -> Word {
        let mut form = vec![Word::global(self.global_id(f))];
        form.extend_from_slice(arguments);
        self.code(&form)
    }

    /// A pattern that is a literal, as the code for its value.
    fn pattern_literal(&mut self, p: Word) -> Result<Option<Word>, String> {
        if p.as_imm(SUB_SYM).is_some() {
            return Ok(None);
        }
        if !self.heap.is(p, PAIR) {
            // (), a number, a string or a boolean
            return Ok(Some(self.copy(p)?));
        }
        if self.heap.get(p, 0).as_imm(SUB_SYM) != Some(self.special.quote) {
            return Ok(None);
        }
        let items = self.items(p)?;
        if items.len() != 2 {
            return Err(format!("quote expects one argument: {}", self.show(p)));
        }
        let datum = self.copy(items[1])?;
        Ok(Some(self.code(&[Word::op(OP_QUOTE), datum])))
    }

    /// The code for a part of the topic, where the scope has `depth` entries.
    fn part_code(&mut self, path: &[Step], at: usize, depth: usize) -> Word {
        let item = Word::global(self.global_id(self.special.match_item));
        let tail = Word::global(self.global_id(self.special.match_tail));
        let mut code = Word::var((depth - 1 - at) as u32);
        for step in path {
            code = match *step {
                Step::Item(i) => self.code(&[item, code, Word::int(i as i32).unwrap()]),
                Step::Tail(i) => self.code(&[tail, code, Word::int(i as i32).unwrap()]),
            };
        }
        code
    }

    /// The tests and bindings for the part of the topic at `path` to fit
    /// pattern `p`.
    fn lower_pattern(
        &mut self,
        p: Word,
        path: &mut Vec<Step>,
        tests: &mut Vec<(PatternTest, Vec<Step>)>,
        binds: &mut Vec<(u32, Vec<Step>)>,
    ) -> Result<(), String> {
        let sp = self.special;
        let mut bind = |vm: &Vm, name: u32, path: &[Step]| {
            if name != sp.underscore {
                if binds.iter().any(|(bound, _)| *bound == name) {
                    return Err(format!("a pattern binds {} twice", vm.symbols[name as usize]));
                }
                binds.push((name, path.to_vec()));
            }
            Ok(())
        };
        if let Some(s) = p.as_imm(SUB_SYM) {
            if self.symbols[s as usize].starts_with("...") {
                return Err(format!("a rest pattern must come last in a list: {}", self.show(p)));
            }
            return bind(self, s, path);
        }
        if let Some(literal) = self.pattern_literal(p)? {
            tests.push((PatternTest::Equal(literal), path.clone()));
            return Ok(());
        }
        let mut items = self.items(p)?;
        // a list: its length first, then each item
        let rest = match items.last().and_then(|last| last.as_imm(SUB_SYM)) {
            Some(s) => match self.symbols[s as usize].strip_prefix("...").map(str::to_string) {
                Some(name) if name.is_empty() => {
                    return Err(format!("a rest pattern must be named: {}", self.show(p)));
                }
                Some(name) => {
                    items.pop();
                    Some(self.intern(&name))
                }
                None => None,
            },
            None => None,
        };
        let count = items.len() as u32;
        // a literal first item, the usual way to say what a list is, is
        // asked for along with the length
        let first = match items.first() {
            Some(&item) => self.pattern_literal(item)?,
            None => None,
        };
        match rest {
            None => tests.push((PatternTest::Exactly(count, first), path.clone())),
            // (...rest) alone fits anything
            Some(_) if count == 0 => {}
            Some(_) => tests.push((PatternTest::AtLeast(count, first), path.clone())),
        }
        if let Some(name) = rest {
            path.push(Step::Tail(count));
            bind(self, name, path)?;
            path.pop();
        }
        for (i, &item) in items.iter().enumerate().skip(first.is_some() as usize) {
            path.push(Step::Item(i as u32));
            self.lower_pattern(item, path, tests, binds)?;
            path.pop();
        }
        Ok(())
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
        let first_cell = self.heap.perm_mark();
        let params = self.items(params)?;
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
        let body = self.resolve_seq(body, scope, false);
        scope.truncate(outer);
        let nfixed = Word::int(nfixed as i32).unwrap();
        let node = self.code(&[Word::op(OP_LAMBDA), nfixed, Word::int(flags).unwrap(), body?]);
        self.functions.push((first_cell, self.heap.perm_mark(), label));
        Ok(node)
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
            && self.heap.get(form, 0).as_imm(SUB_SYM).is_some_and(|s| s == self.special.fork && !scope.contains(&s))
    }

    /// Each form of a sequence keeps its own line, so a frame waiting in
    /// the middle of a body reports the statement it is waiting on.
    fn resolve_seq(&mut self, forms: &[Word], scope: &mut Vec<u32>, top: bool) -> Res {
        let mut out = Vec::new();
        let mut lines = Vec::new();
        for (i, &form) in forms.iter().enumerate() {
            lines.push(self.line_of(form));
            if let Some((name, value)) = self.as_binding(form, scope, top)? {
                let value = match value {
                    Bound::Value(datum) => self.resolve(datum, scope, false)?,
                    // named, so that it can call itself
                    Bound::Function(params, body) => {
                        let outer = self.cur_line;
                        self.cur_line = self.line_of(form);
                        let lambda = self.resolve_lambda(Some(name), name, params, &body, scope);
                        self.cur_line = outer;
                        lambda?
                    }
                };
                scope.push(name);
                let body = if i + 1 == forms.len() {
                    Ok(Word::var(0))
                } else {
                    self.resolve_seq(&forms[i + 1..], scope, false)
                };
                scope.pop();
                let outer = self.cur_line;
                self.cur_line = self.line_of(form);
                out.push(self.code(&[Word::op(OP_LET), value, body?]));
                self.cur_line = outer;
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

    /// Is this form a binding for the rest of its sequence? That is
    /// `(let name value)` anywhere, or `(defun name (params) body ...)`
    /// anywhere but top level, where defun makes a global instead.
    fn as_binding(&self, form: Word, scope: &[u32], top: bool) -> Result<Option<(u32, Bound)>, String> {
        if !self.heap.is(form, PAIR) {
            return Ok(None);
        }
        let head = match self.heap.get(form, 0).as_imm(SUB_SYM) {
            Some(s) if !scope.contains(&s) => s,
            _ => return Ok(None),
        };
        let is_let = head == self.special.let_;
        let is_defun = head == self.special.defun || head == self.special.defun_private;
        if !is_let && !(is_defun && !top) {
            return Ok(None);
        }
        let items = self.items(form)?;
        let name = items.get(1).and_then(|n| n.as_imm(SUB_SYM));
        match (is_let, items.len(), name) {
            (true, 3, Some(name)) => Ok(Some((name, Bound::Value(items[2])))),
            (true, _, _) => Err(format!("let expects (let name value): {}", self.show(form))),
            (false, n, Some(name)) if n >= 4 => Ok(Some((name, Bound::Function(items[2], items[3..].to_vec())))),
            (false, _, _) => Err(format!("defun expects (defun name (params) body ...): {}", self.show(form))),
        }
    }

    /// Deep-copy quoted data and literals into permanent cells.
    fn copy(&mut self, d: Word) -> Res {
        if self.heap.is(d, STR) {
            let text = self.heap.str(d).to_string();
            return Ok(self.heap.alloc_str(&text));
        }
        if self.heap.is(d, FLOAT) {
            return Ok(self.heap.alloc_float(self.heap.float(d)));
        }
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
