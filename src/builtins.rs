//! Primitives. A builtin receives the machine, so it can change machine
//! state and not only return a value: `handle`, `perform` and `resume` are
//! ordinary first-class values, not special forms.

use std::cmp::Ordering;
use std::io::Write;

use crate::heap::{CLOSURE, CONT, DICT, EXT, FLOAT, PAIR, STR};
use crate::io::{Done, Request};
use crate::machine::{Fault, Step, Vm};
use crate::word::*;

/// Arity of a builtin that takes any number of arguments.
const ANY: usize = usize::MAX;

macro_rules! builtins {
    ($( $variant:ident $name:literal $arity:expr; )*) => {
        #[derive(Clone, Copy, PartialEq, Eq)]
        pub enum B { $( $variant ),* }
        /// (name, arity, which). The position is the builtin's id.
        pub const BUILTINS: &[(&str, usize, B)] = &[ $( ($name, $arity, B::$variant) ),* ];
    };
}

builtins! {
    // numbers
    Add "+" 2; Sub "-" 2; Mul "*" 2; Div "/" 2; Rem "%" 2;
    Max "max" 2; Min "min" 2; Pow "pow" 2;
    Abs "abs" 1; Cos "cos" 1; Sin "sin" 1; Tan "tan" 1; Exp "exp" 1; Sqrt "sqrt" 1;
    Ceil "ceil" 1; Floor "floor" 1; Round "round" 1; Trunc "trunc" 1;
    Rand "rand" 1; Hex "hex" 1; FormatNum "format-num" ANY;
    // strings
    Tilde "~" 2; Uc "uc" 1; Lc "lc" 1; Concat "concat" ANY; StrJoin "str-join" 2;
    Substring "substring" 3; StrSpliceAt "str-splice-at" 3; StrSplitAt "str-split-at" 2;
    IndexOf "index-of" 2; LastIndexOf "last-index-of" 2;
    StartsWith "starts-with" 2; EndsWith "ends-with" 2;
    PadEnd "pad-end" 3; PadStart "pad-start" 3; StrRepeat "str-repeat" 2;
    StrSplit "str-split" 2; StrLen "str-len" 1;
    // ordering and equality
    NumEq "==" 2; NumEqAlias "=" 2; NumNe "!=" 2; Le "<=" 2; Lt "<" 2; Ge ">=" 2; Gt ">" 2;
    Eq "eq?" 2; Ne "ne?" 2;
    // predicates
    IsNil "nil?" 1; IsNull "null?" 1; IsAtom "atom?" 1; IsList "list?" 1;
    IsCons "cons?" 1; IsPair "pair?" 1; IsSym "sym?" 1; IsStr "str?" 1; IsNum "num?" 1;
    IsBool "bool?" 1; IsLiteral "literal?" 1; IsLambda "lambda?" 1; IsBuiltin "builtin?" 1;
    IsCallable "callable?" 1; IsContinuation "continuation?" 1; IsTrue "true?" 1; IsFalse "false?" 1; TypeOf "type-of" 1;
    Not "not" 1;
    // pairs and lists
    Cons "cons" 2; Car "car" 1; Cdr "cdr" 1; Head "head" 1; Tail "tail" 1;
    Cadr "cadr" 1; Cddr "cddr" 1; Caddr "caddr" 1; List "list" ANY;
    // dictionaries: immutable maps from integers, symbols or booleans
    DictGet "dict-get" 3; DictPut "dict-put" 3; DictDel "dict-del" 2;
    DictHas "dict-has?" 2; DictKeys "dict-keys" 1;
    // input and output: a completion queue (see io.rs)
    IoSubmit "io-submit" 1; IoPoll "io-poll" 1; IoCancel "io-cancel" 1; IoPending "io-pending" 0;
    Now "now" 0; Localtime "localtime" 0;
    // utilities
    Print "print" ANY; Pprint "pprint" 1; AstToStr "ast->str" 1; Gensym "gensym" 0;
    Apply "apply" 2; Raise "raise" 1; Parse "parse" 1; Eval "eval" 1;
    // the scheduler's hot path (see sched.rs); used by lib/Process.slight
    SchedNew "sched/new" 0; SchedFree "sched/free" 1; SchedRun "sched/run" 1;
    SchedSpawn "sched/spawn" 3; SchedWake "sched/wake" 4; SchedResume "sched/resume" 4;
    SchedKill "sched/kill" 2;
    // control
    Handle "handle" 2; Perform "perform" 1; Resume "resume" 2; Trace "trace" 1;
}

impl Vm {
    /// `rev` is the argument list in reverse. It has a single owner, so its
    /// cells are freed as they are read.
    pub(crate) fn call_builtin(&mut self, id: u32, rev: Word) -> Step<()> {
        if id as usize >= BUILTINS.len() {
            // a host builtin: arguments in order, as a slice
            let (_, arity, f) = self.host_fns[id as usize - BUILTINS.len()];
            let mut args = Vec::new();
            let mut p = rev;
            while p != Word::NIL {
                args.push(self.heap.get(p, 0));
                let next = self.heap.get(p, 1);
                self.heap.free(p);
                p = next;
            }
            args.reverse();
            if arity.is_some_and(|n| n != args.len()) {
                return self.raise("arity", Word::builtin(id));
            }
            let value = f(self, &args)?;
            self.ret(value);
            return Ok(());
        }
        let (_, arity, which) = BUILTINS[id as usize];
        if which == B::List {
            // Reverse in place: each cell is freed and at once reused.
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
        if arity != ANY && n != arity {
            return self.raise("arity", Word::builtin(id));
        }
        let mut fixed = [Word::NIL; 4];
        let mut many = if arity == ANY { vec![Word::NIL; n] } else { Vec::new() };
        let mut p = rev;
        while p != Word::NIL {
            n -= 1;
            let item = self.heap.get(p, 0);
            if arity == ANY {
                many[n] = item;
            } else {
                fixed[n] = item;
            }
            let next = self.heap.get(p, 1);
            self.heap.free(p);
            p = next;
        }
        let [x, y, z, w] = fixed;
        let value = match which {
            B::Add | B::Sub | B::Mul if x.is_int() && y.is_int() => {
                let (i, j) = (x.as_int() as i64, y.as_int() as i64);
                let r = match which {
                    B::Add => i + j,
                    B::Sub => i - j,
                    _ => i * j,
                };
                self.number(r as f64) // a result too big for an integer becomes a float
            }
            B::Add | B::Sub | B::Mul | B::Div | B::Rem | B::Max | B::Min | B::Pow => {
                let (a, b) = (self.want_num(x)?, self.want_num(y)?);
                self.number(match which {
                    B::Add => a + b,
                    B::Sub => a - b,
                    B::Mul => a * b,
                    B::Div => a / b,
                    B::Rem => a % b,
                    B::Max => a.max(b),
                    B::Min => a.min(b),
                    _ => a.powf(b),
                })
            }
            B::Abs | B::Cos | B::Sin | B::Tan | B::Exp | B::Sqrt | B::Ceil | B::Floor | B::Round | B::Trunc => {
                let a = self.want_num(x)?;
                self.number(match which {
                    B::Abs => a.abs(),
                    B::Cos => a.cos(),
                    B::Sin => a.sin(),
                    B::Tan => a.tan(),
                    B::Exp => a.exp(),
                    B::Sqrt => a.sqrt(),
                    B::Ceil => a.ceil(),
                    B::Floor => a.floor(),
                    B::Round => (a + 0.5).floor(),
                    _ => a.trunc(),
                })
            }
            B::Rand => {
                let a = self.want_num(x)?;
                // xorshift64
                self.rng ^= self.rng << 13;
                self.rng ^= self.rng >> 7;
                self.rng ^= self.rng << 17;
                let unit = (self.rng >> 11) as f64 / (1u64 << 53) as f64;
                self.number((unit * a).floor())
            }
            B::Hex => {
                let s = self.want_str(x)?;
                match i64::from_str_radix(&s, 16) {
                    Ok(n) => self.number(n as f64),
                    Err(_) => return self.raise("not-hex", x),
                }
            }
            B::FormatNum => {
                // (format-num n width [fill])
                if many.len() < 2 || many.len() > 3 {
                    return self.raise("arity", Word::builtin(id));
                }
                self.want_num(many[0])?;
                let width = self.want_index(many[1])?;
                let fill = if many.len() == 3 { self.want_str(many[2])? } else { " ".into() };
                let text = pad(&self.display(many[0]), width, &fill, true);
                self.heap.alloc_str(&text)
            }

            B::Tilde => {
                let text = self.want_str(x)? + &self.want_str(y)?;
                self.heap.alloc_str(&text)
            }
            B::Uc | B::Lc => {
                let s = self.want_str(x)?;
                self.heap.alloc_str(&if which == B::Uc { s.to_uppercase() } else { s.to_lowercase() })
            }
            B::Concat => {
                let text: String = many.iter().map(|&w| self.display(w)).collect();
                self.heap.alloc_str(&text)
            }
            B::StrJoin => {
                let sep = self.want_str(x)?;
                let parts: Vec<String> = self.want_list(y)?.iter().map(|&w| self.display(w)).collect();
                self.heap.alloc_str(&parts.join(&sep))
            }
            B::Substring => {
                let chars: Vec<char> = self.want_str(x)?.chars().collect();
                let a = self.want_index(y)?.min(chars.len());
                let b = self.want_index(z)?.min(chars.len());
                let text: String = chars[a.min(b)..a.max(b)].iter().collect();
                self.heap.alloc_str(&text)
            }
            B::StrSpliceAt => {
                // Insert a string at an index, or with () delete the
                // character before it.
                let chars: Vec<char> = self.want_str(x)?.chars().collect();
                let at = self.want_index(y)?;
                let mut text: String;
                if z == Word::NIL {
                    text = chars.iter().enumerate().filter(|(i, _)| i + 1 != at).map(|(_, c)| c).collect();
                } else {
                    let insert = self.want_str(z)?;
                    text = chars.iter().take(at).collect();
                    text.extend(std::iter::repeat_n(' ', at.saturating_sub(chars.len())));
                    text.push_str(&insert);
                    text.extend(chars.iter().skip(at));
                }
                self.heap.alloc_str(&text)
            }
            B::StrSplitAt => {
                let s = self.want_str(x)?;
                let at = self.want_index(y)?;
                if s.is_empty() {
                    Word::NIL
                } else {
                    let cut = s.char_indices().nth(at).map_or(s.len(), |(i, _)| i);
                    let left = self.heap.alloc_str(&s[..cut]);
                    let right = self.heap.alloc_str(&s[cut..]);
                    self.list(PAIR, &[left, right])
                }
            }
            B::IndexOf | B::LastIndexOf => {
                let (s, needle) = (self.want_str(x)?, self.want_str(y)?);
                let found = if which == B::IndexOf { s.find(&needle) } else { s.rfind(&needle) };
                match found {
                    Some(byte) => Word::int(s[..byte].chars().count() as i32).unwrap(),
                    None => Word::int(-1).unwrap(),
                }
            }
            B::StartsWith | B::EndsWith => {
                let (s, t) = (self.want_str(x)?, self.want_str(y)?);
                Word::bool(if which == B::StartsWith { s.starts_with(&t) } else { s.ends_with(&t) })
            }
            B::PadEnd | B::PadStart => {
                let (s, width, fill) = (self.want_str(x)?, self.want_index(y)?, self.want_str(z)?);
                self.heap.alloc_str(&pad(&s, width, &fill, which == B::PadStart))
            }
            B::StrRepeat => {
                let (s, times) = (self.want_str(x)?, self.want_index(y)?);
                self.heap.alloc_str(&s.repeat(times))
            }
            B::StrSplit => {
                let (s, sep) = (self.want_str(x)?, self.want_str(y)?);
                let parts: Vec<String> = if s.is_empty() {
                    Vec::new()
                } else if sep.is_empty() {
                    s.chars().map(String::from).collect()
                } else {
                    s.split(&sep).map(String::from).collect()
                };
                let items: Vec<Word> = parts.iter().map(|p| self.heap.alloc_str(p)).collect();
                self.list(PAIR, &items)
            }
            B::StrLen => {
                let n = self.want_str(x)?.chars().count();
                Word::int(n as i32).unwrap()
            }

            B::NumEq | B::NumEqAlias | B::NumNe | B::Le | B::Lt | B::Ge | B::Gt => {
                let Some(order) = self.compare(x, y) else {
                    let pair = self.list(PAIR, &[x, y]);
                    return self.raise("not-comparable", pair);
                };
                Word::bool(match which {
                    B::NumEq | B::NumEqAlias => order == Some(Ordering::Equal),
                    B::NumNe => order != Some(Ordering::Equal),
                    B::Le => matches!(order, Some(Ordering::Less | Ordering::Equal)),
                    B::Lt => order == Some(Ordering::Less),
                    B::Ge => matches!(order, Some(Ordering::Greater | Ordering::Equal)),
                    _ => order == Some(Ordering::Greater),
                })
            }
            B::Eq => Word::bool(self.equal(x, y)),
            B::Ne => Word::bool(!self.equal(x, y)),

            B::IsNil | B::IsNull => Word::bool(x == Word::NIL),
            B::IsAtom => Word::bool(x != Word::NIL && !self.heap.is(x, PAIR)),
            B::IsList => Word::bool(x == Word::NIL || self.heap.is(x, PAIR)),
            B::IsCons | B::IsPair => Word::bool(self.heap.is(x, PAIR)),
            B::IsSym => Word::bool(x.as_imm(SUB_SYM).is_some()),
            B::IsStr => Word::bool(self.heap.is(x, STR)),
            B::IsNum => Word::bool(self.is_num(x)),
            B::IsBool => Word::bool(x == Word::TRUE || x == Word::FALSE),
            B::IsLiteral => {
                Word::bool(self.is_num(x) || self.heap.is(x, STR) || x == Word::TRUE || x == Word::FALSE)
            }
            B::IsLambda => Word::bool(self.heap.is(x, CLOSURE)),
            B::IsBuiltin => Word::bool(x.as_imm(SUB_BUILTIN).is_some()),
            B::IsCallable => Word::bool(self.heap.is(x, CLOSURE) || x.as_imm(SUB_BUILTIN).is_some()),
            B::IsContinuation => Word::bool(self.heap.is(x, CONT)),
            B::IsTrue => Word::bool(x == Word::TRUE),
            B::IsFalse => Word::bool(x == Word::FALSE),
            B::TypeOf => {
                let name = if self.is_num(x) {
                    "num"
                } else if x == Word::NIL {
                    "nil"
                } else if x == Word::TRUE || x == Word::FALSE {
                    "bool"
                } else if x.as_imm(SUB_SYM).is_some() {
                    "sym"
                } else if x.as_imm(SUB_BUILTIN).is_some() {
                    "builtin"
                } else if x.as_imm(SUB_SCHED).is_some() {
                    "scheduler"
                } else if !x.is_cell() {
                    "unknown"
                } else {
                    match self.heap.kind(x) {
                        PAIR => "cons",
                        STR => "str",
                        CLOSURE => "lambda",
                        CONT => "continuation",
                        DICT => "dict",
                        _ => "unknown",
                    }
                };
                Word::sym(self.intern(name))
            }
            B::Not => Word::bool(!x.truthy()),

            B::Cons => self.cons(x, y),
            B::Car | B::Head => self.want_pair(x, 0)?,
            B::Cdr | B::Tail => self.want_pair(x, 1)?,
            B::Cadr => {
                let rest = self.want_pair(x, 1)?;
                self.want_pair(rest, 0)?
            }
            B::Cddr => {
                let rest = self.want_pair(x, 1)?;
                self.want_pair(rest, 1)?
            }
            B::Caddr => {
                let rest = self.want_pair(x, 1)?;
                let rest = self.want_pair(rest, 1)?;
                self.want_pair(rest, 0)?
            }
            B::List => unreachable!(),

            B::DictGet => {
                let key = self.want_key(x, y)?;
                match self.dict_find(x, key) {
                    Word::UNBOUND => z,
                    found => found,
                }
            }
            B::DictHas => {
                let key = self.want_key(x, y)?;
                Word::bool(self.dict_find(x, key) != Word::UNBOUND)
            }
            B::DictPut => {
                let key = self.want_key(x, y)?;
                self.dict_put(x, key, z)
            }
            B::DictDel => {
                let key = self.want_key(x, y)?;
                self.dict_del(x, key)
            }
            B::DictKeys => {
                self.want_key(x, Word::NIL)?;
                let mut keys = Vec::new();
                self.dict_keys(x, 0, 0, &mut keys);
                keys.sort_by_key(|w| w.0);
                self.list(PAIR, &keys)
            }

            B::IoSubmit => match self.io_request(x) {
                // A ticket, or (error payload) if the request makes no
                // sense. It does not raise: the caller is a scheduler, and
                // the mistake belongs to one of its processes.
                Some(request) => Word::int(self.io.submit(request) as i32).unwrap(),
                None => {
                    let kind = Word::sym(self.intern("bad-io-request"));
                    let payload = self.list(PAIR, &[Word::sym(self.special.error), kind, x]);
                    let tag = Word::sym(self.special.error);
                    self.list(PAIR, &[tag, payload])
                }
            },
            B::IoPoll => {
                // (io-poll ms) waits at most ms; (io-poll ()) waits for as
                // long as anything is pending. Gives (ticket result) or ().
                let timeout = if x == Word::NIL {
                    None
                } else {
                    Some(std::time::Duration::from_secs_f64(self.want_num(x)?.max(0.0) / 1000.0))
                };
                let polled = self.io.poll(timeout);
                if self.io.interrupted() {
                    // woken to stop, not because something finished
                    self.io.clear_interrupt();
                    let trace = self.trace(Word::NIL, self.k, self.m);
                    return Err(Fault::Fatal(format!("interrupted{}", trace.join(""))));
                }
                match polled {
                    None => Word::NIL,
                    Some((ticket, outcome)) => {
                        let result = match outcome {
                            Ok(done) => {
                                let value = self.done_value(done);
                                let ok = Word::sym(self.intern("ok"));
                                self.list(PAIR, &[ok, value])
                            }
                            Err(message) => {
                                let kind = Word::sym(self.intern("io"));
                                let message = self.heap.alloc_str(&message);
                                let payload = self.list(PAIR, &[Word::sym(self.special.error), kind, message]);
                                self.list(PAIR, &[Word::sym(self.special.error), payload])
                            }
                        };
                        self.list(PAIR, &[Word::int(ticket as i32).unwrap(), result])
                    }
                }
            }
            B::IoCancel => {
                let ticket = self.want_index(x)?;
                self.io.cancel(ticket as u32);
                x
            }
            B::IoPending => Word::int(self.io.pending() as i32).unwrap(),
            B::Now => {
                // milliseconds since 1970
                let ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0.0, |d| d.as_millis() as f64);
                self.number(ms)
            }
            B::Localtime => {
                let secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                self.heap.alloc_str(&crate::io::utc_string(secs))
            }

            B::Print => {
                let text: String = many.iter().map(|&w| self.display(w)).collect();
                let _ = writeln!(self.out, "{text}");
                Word::NIL
            }
            B::Pprint => {
                let text = self.show(x);
                let _ = writeln!(self.out, "{text}");
                Word::NIL
            }
            B::AstToStr => {
                let text = self.show(x);
                self.heap.alloc_str(&text)
            }
            B::Gensym => {
                self.gensyms += 1;
                Word::sym(self.intern(&format!("#:{}", self.gensyms)))
            }
            B::Apply => {
                let args = self.want_list(y)?;
                return self.apply_values(x, &args);
            }
            B::Parse => {
                // The first form in a string, as data; () if there is none.
                let text = self.want_str(x)?;
                let datum = crate::reader::Reader::new(&text).next(self);
                self.datum_lines.clear();
                match datum {
                    Ok(datum) => datum.unwrap_or(Word::NIL),
                    Err(message) => {
                        let message = self.heap.alloc_str(&message);
                        return self.raise("syntax", message);
                    }
                }
            }
            B::Eval => {
                // Evaluate data as a top-level form, so it may define things.
                // The code this makes is permanent: it is never reclaimed.
                let current = self.sources.last().map(|(_, name)| name.clone());
                self.begin_source("<eval>");
                let code = self.resolve_top(x);
                if let Some(name) = current {
                    self.begin_source(&name);
                }
                match code {
                    Ok(code) => {
                        self.eval_code(code);
                        return Ok(());
                    }
                    Err(message) => {
                        let message = self.heap.alloc_str(&message);
                        return self.raise("syntax", message);
                    }
                }
            }
            B::Raise => {
                let kind = Word::sym(self.intern("raised"));
                let payload = self.list(PAIR, &[Word::sym(self.special.error), kind, x]);
                return Err(Fault::Raise(payload));
            }

            B::SchedNew => self.sched_new(),
            B::SchedFree => self.sched_free(x)?,
            B::SchedRun => return self.sched_run(x),
            B::SchedSpawn => self.sched_spawn(x, y, z)?,
            B::SchedWake => self.sched_enqueue(x, y, z, w, false)?,
            B::SchedResume => self.sched_enqueue(x, y, z, w, true)?,
            B::SchedKill => self.sched_kill(x, y)?,

            B::Handle => return self.handle(x, y),
            B::Perform => return self.perform(x),
            B::Resume => return self.resume(x, y),
            B::Trace => {
                // The frames of a continuation that has not been resumed,
                // innermost first, as a list of strings.
                if !self.heap.is(x, CONT) {
                    return self.raise("not-a-continuation", x);
                }
                let frames = self.heap.get(x, 0);
                if frames == Word::UNBOUND {
                    return self.raise("dead-continuation", x);
                }
                let lines = self.trace_lines(Word::NIL, frames, Word::NIL);
                let items: Vec<Word> = lines.iter().map(|l| self.heap.alloc_str(l)).collect();
                self.list(PAIR, &items)
            }
        };
        self.ret(value);
        Ok(())
    }

    // -- argument checks ------------------------------------------------------

    fn is_num(&self, w: Word) -> bool {
        w.is_int() || self.heap.is(w, FLOAT)
    }

    fn num_of(&self, w: Word) -> Option<f64> {
        if w.is_int() {
            Some(w.as_int() as f64)
        } else if self.heap.is(w, FLOAT) {
            Some(self.heap.float(w))
        } else {
            None
        }
    }

    fn want_num(&mut self, w: Word) -> Step<f64> {
        match self.num_of(w) {
            Some(n) => Ok(n),
            None => self.raise("not-a-number", w),
        }
    }

    /// A whole, non-negative number.
    fn want_index(&mut self, w: Word) -> Step<usize> {
        if w.is_int() && w.as_int() >= 0 {
            Ok(w.as_int() as usize)
        } else {
            self.raise("not-an-index", w)
        }
    }

    fn want_str(&mut self, w: Word) -> Step<String> {
        if self.heap.is(w, STR) {
            Ok(self.heap.str(w).to_string())
        } else {
            self.raise("not-a-string", w)
        }
    }

    fn want_pair(&mut self, w: Word, field: usize) -> Step<Word> {
        if self.heap.is(w, PAIR) {
            Ok(self.heap.get(w, field))
        } else {
            self.raise("not-a-pair", w)
        }
    }

    fn want_list(&mut self, list: Word) -> Step<Vec<Word>> {
        let mut out = Vec::new();
        let mut p = list;
        while p != Word::NIL {
            if !self.heap.is(p, PAIR) {
                return self.raise("not-a-list", list);
            }
            out.push(self.heap.get(p, 0));
            p = self.heap.get(p, 1);
        }
        Ok(out)
    }

    // -- input and output ----------------------------------------------------

    fn done_value(&mut self, done: Done) -> Word {
        match done {
            Done::Unit => Word::TRUE,
            Done::Nothing => Word::NIL,
            Done::Text(text) => self.heap.alloc_str(&text),
            Done::Symbol(name) => Word::sym(self.intern(&name)),
            Done::Number(n) => self.number(n),
            Done::List(items) => {
                let items: Vec<Word> = items.into_iter().map(|d| self.done_value(d)).collect();
                self.list(PAIR, &items)
            }
        }
    }

    /// Read a request such as (sleep 100) or (slurp "path") into plain data
    /// that can be handed to another thread.
    fn io_request(&self, request: Word) -> Option<Request> {
        let mut items = Vec::new();
        let mut p = request;
        while self.heap.is(p, PAIR) {
            items.push(self.heap.get(p, 0));
            p = self.heap.get(p, 1);
        }
        let name = &self.symbols[items.first()?.as_imm(SUB_SYM)? as usize];
        let text = |w: &Word| self.heap.is(*w, STR).then(|| self.heap.str(*w).to_string());
        match (name.as_str(), &items[1..]) {
            ("sleep", [ms]) => {
                let ms = self.num_of(*ms)?;
                (ms >= 0.0).then(|| Request::Sleep(std::time::Duration::from_secs_f64(ms / 1000.0)))
            }
            ("slurp", [path]) => Some(Request::Slurp(text(path)?)),
            ("spew", [path, data]) => {
                // a string, or a list written one item per line
                let data = text(data).or_else(|| {
                    let mut lines = Vec::new();
                    let mut p = *data;
                    while self.heap.is(p, PAIR) {
                        lines.push(self.display(self.heap.get(p, 0)));
                        p = self.heap.get(p, 1);
                    }
                    (p == Word::NIL).then(|| lines.join("\n"))
                })?;
                Some(Request::Spew(text(path)?, data))
            }
            ("read-line", []) => Some(Request::ReadLine),
            ("next", [stream]) => {
                let stream = &self.symbols[stream.as_imm(SUB_SYM)? as usize];
                self.io.stream_id(stream).map(Request::Next)
            }
            _ => None,
        }
    }

    // -- dictionaries --------------------------------------------------------
    //
    // A persistent binary trie over the bits of the key word, low bit first.
    // The empty dictionary is (). A node is a DICT cell (value . kids), where
    // value is UNBOUND if no key ends here and kids is () or an EXT cell
    // (zero-branch . one-branch). An update copies the path to the key, at
    // most 32 nodes, and shares everything else with the old dictionary.

    /// Check the dictionary and key arguments; return the key's bits.
    fn want_key(&mut self, dict: Word, key: Word) -> Step<u32> {
        if dict != Word::NIL && !self.heap.is(dict, DICT) {
            return self.raise("not-a-dict", dict);
        }
        if key.is_cell() {
            return self.raise("not-a-key", key);
        }
        Ok(key.0)
    }

    fn dict_find(&self, mut node: Word, mut key: u32) -> Word {
        while node != Word::NIL {
            if key == 0 {
                return self.heap.get(node, 0);
            }
            let kids = self.heap.get(node, 1);
            if kids == Word::NIL {
                break;
            }
            node = self.heap.get(kids, (key & 1) as usize);
            key >>= 1;
        }
        Word::UNBOUND
    }

    fn dict_parts(&self, node: Word) -> (Word, Word, Word) {
        if node == Word::NIL {
            return (Word::UNBOUND, Word::NIL, Word::NIL);
        }
        let kids = self.heap.get(node, 1);
        if kids == Word::NIL {
            return (self.heap.get(node, 0), Word::NIL, Word::NIL);
        }
        (self.heap.get(node, 0), self.heap.get(kids, 0), self.heap.get(kids, 1))
    }

    fn dict_node(&mut self, value: Word, zero: Word, one: Word) -> Word {
        if zero == Word::NIL && one == Word::NIL {
            if value == Word::UNBOUND {
                return Word::NIL; // nothing left below here
            }
            return self.heap.alloc(DICT, value, Word::NIL);
        }
        let kids = self.heap.alloc(EXT, zero, one);
        self.heap.alloc(DICT, value, kids)
    }

    fn dict_put(&mut self, node: Word, key: u32, value: Word) -> Word {
        let (here, zero, one) = self.dict_parts(node);
        if key == 0 {
            self.dict_node(value, zero, one)
        } else if key & 1 == 0 {
            let zero = self.dict_put(zero, key >> 1, value);
            self.dict_node(here, zero, one)
        } else {
            let one = self.dict_put(one, key >> 1, value);
            self.dict_node(here, zero, one)
        }
    }

    fn dict_del(&mut self, node: Word, key: u32) -> Word {
        if self.dict_find(node, key) == Word::UNBOUND {
            return node; // absent: share the whole thing
        }
        let (here, zero, one) = self.dict_parts(node);
        if key == 0 {
            self.dict_node(Word::UNBOUND, zero, one)
        } else if key & 1 == 0 {
            let zero = self.dict_del(zero, key >> 1);
            self.dict_node(here, zero, one)
        } else {
            let one = self.dict_del(one, key >> 1);
            self.dict_node(here, zero, one)
        }
    }

    fn dict_keys(&self, node: Word, bits: u32, depth: u32, out: &mut Vec<Word>) {
        if node == Word::NIL {
            return;
        }
        let (here, zero, one) = self.dict_parts(node);
        if here != Word::UNBOUND {
            out.push(Word(bits));
        }
        if depth < 32 {
            self.dict_keys(zero, bits, depth + 1, out);
            self.dict_keys(one, bits | 1 << depth, depth + 1, out);
        }
    }

    // -- comparison -----------------------------------------------------------

    /// Order two numbers, two strings or two booleans. The outer `None`
    /// means the pair cannot be compared; the inner one is NaN.
    fn compare(&self, a: Word, b: Word) -> Option<Option<Ordering>> {
        if let (Some(m), Some(n)) = (self.num_of(a), self.num_of(b)) {
            return Some(m.partial_cmp(&n));
        }
        if self.heap.is(a, STR) && self.heap.is(b, STR) {
            return Some(Some(self.heap.str(a).cmp(self.heap.str(b))));
        }
        let boolean = |w: Word| (w == Word::TRUE || w == Word::FALSE).then_some(w == Word::TRUE);
        match (boolean(a), boolean(b)) {
            (Some(p), Some(q)) => Some(Some(p.cmp(&q))),
            _ => None,
        }
    }

    /// Structural equality: pairs by content, strings and numbers by value,
    /// everything else by identity.
    pub fn equal(&self, mut a: Word, mut b: Word) -> bool {
        loop {
            if a == b {
                return true;
            }
            if !a.is_cell() || !b.is_cell() {
                return false;
            }
            match (self.heap.kind(a), self.heap.kind(b)) {
                (PAIR, PAIR) => {
                    if !self.equal(self.heap.get(a, 0), self.heap.get(b, 0)) {
                        return false;
                    }
                    a = self.heap.get(a, 1);
                    b = self.heap.get(b, 1);
                }
                (STR, STR) => return self.heap.str(a) == self.heap.str(b),
                (FLOAT, FLOAT) => return self.heap.float(a) == self.heap.float(b),
                _ => return false,
            }
        }
    }
}

/// Pad to `width` characters by repeating `fill`, as JavaScript's
/// padStart and padEnd do.
fn pad(s: &str, width: usize, fill: &str, at_start: bool) -> String {
    let have = s.chars().count();
    if have >= width || fill.is_empty() {
        return s.to_string();
    }
    let padding: String = fill.chars().cycle().take(width - have).collect();
    if at_start {
        padding + s
    } else {
        s.to_string() + &padding
    }
}
