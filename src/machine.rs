//! The evaluator.
//!
//! Two states:
//!   Eval    c = expression, e = environment
//!   Return  c = value
//!
//! plus two control registers:
//!   k   the current segment: a chain of frames, each waiting for one value
//!   m   the meta-stack: suspended segments, as a list of (handler . k)
//!
//! A frame of n fields is a chain of n cells: [f0 . ->] [f1 . ->] ... [fn . next].
//! Frames have exactly one owner (continuations are one-shot), so a popped
//! frame goes straight back on the free list.
//!
//! An environment is an immutable list of values. Calling a closure conses
//! each argument onto the closure's captured environment as it is evaluated;
//! when the last one arrives that list is the callee's environment.

use std::collections::HashMap;
use std::io::Write;

use crate::builtins::BUILTINS;
use crate::heap::*;
use crate::reader::Reader;
use crate::resolver::*;
use crate::word::*;

/// Free cells kept in hand at the start of every step, to begin with. A
/// step that needs more grows the heap, and the reserve is raised to what
/// that step needed: see `Vm::reserve`.
const RESERVE: usize = 32;

pub const PRELUDE: &str = include_str!("../lib/Prelude.slight");
pub const PROCESS: &str = include_str!("../lib/Process.slight");

pub enum Fault {
    /// An error raised by the machine: delivered as a `perform`.
    Raise(Word),
    /// Nothing can handle it: the run ends.
    Fatal(String),
}
pub type Step<T> = Result<T, Fault>;

/// A builtin supplied by the program embedding the machine. It receives its
/// arguments in order and gives a value, or `Err(vm.fail(kind, irritant))`.
pub type HostFn = fn(&mut Vm, &[Word]) -> Step<Word>;
/// Reads the arguments of an I/O request the host program has added into
/// work for another thread, or gives `None` if they make no sense.
pub type RequestFn = fn(&Vm, &[Word]) -> Option<crate::io::Request>;

#[derive(Clone, Copy)]
pub struct Special {
    pub quote: u32,
    pub if_: u32,
    pub lambda: u32,
    pub do_: u32,
    pub let_: u32,
    pub define: u32,
    pub defun: u32,
    pub when: u32,
    pub cond: u32,
    pub case: u32,
    pub match_: u32,
    pub recv: u32,
    pub dead_letter: u32,
    pub underscore: u32,
    pub no_match: u32,
    pub and: u32,
    pub or: u32,
    pub fork: u32,
    pub spawn: u32,
    pub spawn_detached: u32,
    pub alias: u32,
    pub define_private: u32,
    pub defun_private: u32,
    pub defrecord: u32,
    pub defrecord_private: u32,
    pub defgeneric: u32,
    pub defgeneric_private: u32,
    pub defmethod: u32,
    pub next_method: u32,
    /// The parameter a method has before its own: the methods after it.
    /// Not a name that can be written.
    pub next_methods: u32,
    pub rec_define: u32,
    pub gen_define: u32,
    pub gen_add: u32,
    pub gen_next: u32,
    pub any: u32,
    pub proc_send: u32,
    pub proc_recv: u32,
    pub proc_yield: u32,
    pub proc_self: u32,
    pub proc_address: u32,
    pub proc_read: u32,
    pub proc_monitor: u32,
    pub proc_demonitor: u32,
    pub proc_after: u32,
    pub proc_cancel: u32,
    pub exit: u32,
    pub poll: u32,
    pub eq: u32,
    pub error: u32,
}

/// How often, in steps, the run loop looks for an interrupt.
const TICK: u64 = 4096;

pub struct Vm {
    pub heap: Heap,
    pub(crate) symbols: Vec<String>,
    symbol_ids: HashMap<String, u32>,
    pub(crate) globals: Vec<Word>,
    pub(crate) global_syms: Vec<u32>,
    pub(crate) global_ids: HashMap<u32, u32>,
    /// alias name -> the name it stands for
    pub(crate) aliases: HashMap<u32, u32>,
    pub(crate) private: std::collections::HashSet<u32>,
    /// Every version of every class, the built-in ones first; and the
    /// latest version of each, by name. See records.rs.
    pub(crate) classes: Vec<crate::records::Class>,
    pub(crate) class_ids: HashMap<u32, u32>,
    /// The generic functions; and each by name.
    pub(crate) generics: Vec<crate::records::Generic>,
    pub(crate) generic_ids: HashMap<u32, u32>,
    /// Cells that are not code but which code refers to: a dictionary or a
    /// closure, say, in data given to code/eval. Code is never reclaimed
    /// and the collector does not look inside it, so these are roots, and
    /// like the code they are kept for good.
    pub(crate) held: std::collections::HashSet<u32>,
    /// The texts that definitions came from, and where in them each global
    /// was defined: name -> (file, start, end), in bytes.
    pub(crate) files: Vec<(String, String)>,
    /// Which of `files` were read from disk, and so can be written back.
    /// A library built into the program has a name and no file, whatever
    /// happens to be called that in the working directory.
    pub(crate) on_disk: std::collections::HashSet<u32>,
    pub(crate) edit_undo: Option<crate::debug::EditUndo>,
    pub(crate) defs: HashMap<u32, (u32, u32, u32)>,
    pub(crate) cur_form: Option<(u32, u32, u32)>,
    pub(crate) def_recorded: bool,
    pub(crate) special: Special,

    returning: bool,
    c: Word,
    e: Word,
    pub(crate) k: Word,
    pub(crate) m: Word,

    /// Collect before every step. Slow; flushes out rooting mistakes.
    pub gc_stress: bool,
    /// Free cells kept in hand at the start of every step: the most any one
    /// step has been seen to need. A step that needs more than is free
    /// makes the heap grow, and cells once added are never given back, so
    /// each size of step may do that only once.
    pub reserve: usize,
    pub steps: u64,
    /// The step at which to look up from the program: to see whether it has
    /// been interrupted, and whether a process has had its share. Never
    /// more than TICK away.
    pub(crate) next_tick: u64,
    /// When set, counts machine steps by the function whose code is being
    /// evaluated. Slow; for finding out where a program spends its steps.
    pub profile: Option<HashMap<String, u64>>,
    pub out: Box<dyn Write>,
    pub(crate) rng: u64,
    pub(crate) gensyms: u32,

    // Debug tables, filled by the reader and resolver; see debug.rs.
    /// The resolver's: how many forms deep it is.
    pub(crate) depth: u32,
    pub(crate) datum_lines: HashMap<u32, u32>,
    pub(crate) cur_line: u32,
    pub(crate) noted_line: u32,
    pub(crate) lines: Vec<(u32, u32)>,
    pub(crate) functions: Vec<(u32, u32, u32)>,
    /// (first code cell, name, file): which text each stretch of code is
    /// from. `file` indexes `files`, or is NO_FILE for code made from data.
    pub(crate) sources: Vec<(u32, String, u32)>,
    /// The call being applied, while a builtin runs.
    pub(crate) fault_site: Word,

    pub io: crate::io::Io,
    pub(crate) host_fns: Vec<(String, Option<usize>, HostFn, String, String)>,
    pub(crate) host_requests: Vec<(String, RequestFn)>,
    pub(crate) scheds: Vec<Option<crate::sched::Sched>>,
    /// The parts a pattern names, while a MATCH is deciding. Kept so that a
    /// match allocates nothing but the environment it makes.
    match_parts: Vec<Word>,
    /// The variables the pattern being resolved asks for with ^name.
    pub(crate) pattern_held: Vec<u32>,
    /// The resolver's: the groups of local functions it is inside, innermost
    /// last. Each is the length of the scope where the group began, and
    /// its functions' names and LAMBDA nodes.
    pub(crate) groups: Vec<(usize, Vec<(u32, Word)>)>,
    /// The resolver's: names that forms of the bodies it is inside bind.
    pub(crate) later: Vec<u32>,
    /// Schedulers made so far. An address names its scheduler by this, since
    /// a slot in `scheds` is used again.
    pub(crate) sched_serial: u32,
    /// State belonging to the host's builtins.
    pub host: Option<Box<dyn std::any::Any>>,
}

impl Vm {
    pub fn new() -> Vm {
        let mut vm = Vm {
            heap: Heap::new(6144),
            symbols: Vec::new(),
            symbol_ids: HashMap::new(),
            globals: Vec::new(),
            global_syms: Vec::new(),
            global_ids: HashMap::new(),
            aliases: HashMap::new(),
            private: Default::default(),
            classes: Vec::new(),
            class_ids: HashMap::new(),
            generics: Vec::new(),
            generic_ids: HashMap::new(),
            held: Default::default(),
            files: Vec::new(),
            on_disk: Default::default(),
            edit_undo: None,
            defs: HashMap::new(),
            cur_form: None,
            def_recorded: false,
            special: Special {
                quote: 0,
                if_: 0,
                lambda: 0,
                do_: 0,
                let_: 0,
                define: 0,
                defun: 0,
                when: 0,
                cond: 0,
                case: 0,
                match_: 0,
                recv: 0,
                dead_letter: 0,
                underscore: 0,
                no_match: 0,
                and: 0,
                or: 0,
                fork: 0,
                spawn: 0,
                spawn_detached: 0,
                alias: 0,
                define_private: 0,
                defun_private: 0,
                defrecord: 0,
                defrecord_private: 0,
                defgeneric: 0,
                defgeneric_private: 0,
                defmethod: 0,
                next_method: 0,
                next_methods: 0,
                rec_define: 0,
                gen_define: 0,
                gen_add: 0,
                gen_next: 0,
                any: 0,
                proc_send: 0,
                proc_recv: 0,
                proc_yield: 0,
                proc_self: 0,
                proc_address: 0,
                proc_read: 0,
                proc_monitor: 0,
                proc_demonitor: 0,
                proc_after: 0,
                proc_cancel: 0,
                exit: 0,
                poll: 0,
                eq: 0,
                error: 0,
            },
            returning: true,
            c: Word::NIL,
            e: Word::NIL,
            k: Word::NIL,
            m: Word::NIL,
            gc_stress: false,
            reserve: RESERVE,
            steps: 0,
            next_tick: 0,
            profile: None,
            out: Box::new(std::io::stdout()),
            rng: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0x9e3779b97f4a7c15, |d| d.as_nanos() as u64 | 1),
            gensyms: 0,
            depth: 0,
            datum_lines: HashMap::new(),
            cur_line: 0,
            noted_line: u32::MAX,
            lines: Vec::new(),
            functions: Vec::new(),
            sources: Vec::new(),
            fault_site: Word::NIL,
            io: crate::io::Io::new(),
            host_fns: Vec::new(),
            host_requests: Vec::new(),
            scheds: Vec::new(),
            match_parts: Vec::new(),
            pattern_held: Vec::new(),
            groups: Vec::new(),
            later: Vec::new(),
            sched_serial: 0,
            host: None,
        };
        vm.special = Special {
            quote: vm.intern("quote"),
            if_: vm.intern("if"),
            lambda: vm.intern("lambda"),
            do_: vm.intern("do"),
            let_: vm.intern("let"),
            define: vm.intern("define"),
            defun: vm.intern("defun"),
            when: vm.intern("when"),
            cond: vm.intern("cond"),
            case: vm.intern("case"),
            match_: vm.intern("match"),
            recv: vm.intern("recv"),
            dead_letter: vm.intern("proc/dead-letter"),
            underscore: vm.intern("_"),
            no_match: vm.intern("match/fail"),
            and: vm.intern("and"),
            or: vm.intern("or"),
            fork: vm.intern("fork"),
            spawn: vm.intern("proc/spawn"),
            spawn_detached: vm.intern("proc/spawn-detached"),
            alias: vm.intern("alias"),
            define_private: vm.intern("define-"),
            defun_private: vm.intern("defun-"),
            defrecord: vm.intern("defrecord"),
            defrecord_private: vm.intern("defrecord-"),
            defgeneric: vm.intern("defgeneric"),
            defgeneric_private: vm.intern("defgeneric-"),
            defmethod: vm.intern("defmethod"),
            next_method: vm.intern("next-method"),
            next_methods: vm.intern("the next methods"),
            rec_define: vm.intern("rec/define"),
            gen_define: vm.intern("gen/define"),
            gen_add: vm.intern("gen/add"),
            gen_next: vm.intern("gen/next"),
            any: vm.intern("any"),
            proc_send: vm.intern("proc/send"),
            proc_recv: vm.intern("proc/recv"),
            proc_yield: vm.intern("proc/yield"),
            proc_self: vm.intern("proc/self"),
            proc_address: vm.intern("proc/address"),
            proc_read: vm.intern("proc/read"),
            proc_monitor: vm.intern("proc/monitor"),
            proc_demonitor: vm.intern("proc/demonitor"),
            proc_after: vm.intern("proc/after"),
            proc_cancel: vm.intern("proc/cancel"),
            exit: vm.intern("exit"),
            poll: vm.intern("poll"),
            eq: vm.intern("cmp/eq?"),
            error: vm.intern("error"),
        };
        for (i, (name, ..)) in BUILTINS.iter().enumerate() {
            vm.define_global(name, Word::builtin(i as u32));
            // plumbing for the process library, not for programs
            if name.starts_with("sched/") || matches!(*name, "io/submit" | "io/poll" | "io/cancel" | "io/pending") {
                let s = vm.intern(name);
                vm.private.insert(s);
            }
        }
        vm.init_classes();
        let pi = vm.heap.alloc_float(std::f64::consts::PI);
        vm.define_global("math/PI", pi);
        vm.define_global("sys/argv", Word::NIL);
        vm
    }

    /// A machine with the standard library loaded.
    pub fn with_prelude() -> Vm {
        let mut vm = Vm::new();
        vm.eval_named("Prelude", PRELUDE).expect("the prelude loads");
        vm.eval_named("Process", PROCESS).expect("the process library loads");
        vm
    }

    // -- for hosts ------------------------------------------------------------

    /// Add a builtin. `arity` of `None` accepts any number of arguments.
    /// `usage` and `doc` are what the documentation browser shows for it.
    pub fn add_builtin(&mut self, name: &str, arity: Option<usize>, f: HostFn, usage: &str, doc: &str) {
        let id = (BUILTINS.len() + self.host_fns.len()) as u32;
        self.host_fns.push((name.to_string(), arity, f, usage.to_string(), doc.to_string()));
        self.define_global(name, Word::builtin(id));
    }

    /// Add a kind of I/O request: `(name argument ...)` given to proc/io
    /// or io/submit is read by `f`, on the interpreter's thread, into a
    /// `Request::Host` whose work is done on an I/O thread. The work sees
    /// only what `f` copied out of the heap, and its result comes back as
    /// plain data.
    pub fn add_request(&mut self, name: &str, f: RequestFn) {
        self.host_requests.push((name.to_string(), f));
    }

    /// An error to return from a host builtin: (error kind irritant).
    pub fn fail(&mut self, kind: &str, irritant: Word) -> Fault {
        let kind = Word::sym(self.intern(kind));
        Fault::Raise(self.list(PAIR, &[Word::sym(self.special.error), kind, irritant]))
    }

    pub fn make_list(&mut self, items: &[Word]) -> Word {
        self.list(PAIR, items)
    }
    pub fn make_str(&mut self, text: &str) -> Word {
        self.heap.alloc_str(text)
    }
    pub fn make_sym(&mut self, name: &str) -> Word {
        Word::sym(self.intern(name))
    }
    pub fn as_str(&self, w: Word) -> Option<&str> {
        self.heap.is(w, STR).then(|| self.heap.str(w))
    }
    pub fn as_sym(&self, w: Word) -> Option<&str> {
        w.as_imm(SUB_SYM).map(|id| self.symbols[id as usize].as_str())
    }
    pub fn as_num(&self, w: Word) -> Option<f64> {
        if w.is_int() {
            Some(w.as_int() as f64)
        } else {
            self.heap.is(w, FLOAT).then(|| self.heap.float(w))
        }
    }
    /// The items of a proper list.
    pub fn as_list(&self, mut w: Word) -> Option<Vec<Word>> {
        let mut items = Vec::new();
        while w != Word::NIL {
            if !self.heap.is(w, PAIR) {
                return None;
            }
            items.push(self.heap.get(w, 0));
            w = self.heap.get(w, 1);
        }
        Some(items)
    }

    /// Bind `@ARGV` to the arguments, numbers where they look like numbers.
    pub fn set_argv(&mut self, args: &[String]) {
        let items: Vec<Word> = args
            .iter()
            .map(|a| match a.parse::<f64>() {
                Ok(n) => self.number(n),
                Err(_) => self.heap.alloc_str(a),
            })
            .collect();
        let list = self.list(PAIR, &items);
        self.define_global("sys/argv", list);
    }

    pub fn define_global(&mut self, name: &str, value: Word) {
        let s = self.intern(name);
        let g = self.global_id(s);
        self.globals[g as usize] = value;
    }

    // -- symbols and globals --------------------------------------------------

    pub fn intern(&mut self, name: &str) -> u32 {
        if let Some(&id) = self.symbol_ids.get(name) {
            return id;
        }
        let id = self.symbols.len() as u32;
        self.symbols.push(name.to_string());
        self.symbol_ids.insert(name.to_string(), id);
        id
    }

    /// The id of a symbol that already exists.
    pub(crate) fn symbol_id(&self, name: &str) -> Option<u32> {
        self.symbol_ids.get(name).copied()
    }

    pub(crate) fn global_id(&mut self, sym: u32) -> u32 {
        if let Some(&g) = self.global_ids.get(&sym) {
            return g;
        }
        let g = self.globals.len() as u32;
        self.globals.push(Word::UNBOUND);
        self.global_syms.push(sym);
        self.global_ids.insert(sym, g);
        g
    }

    // -- small helpers --------------------------------------------------------

    pub(crate) fn cons(&mut self, a: Word, b: Word) -> Word {
        self.heap.alloc(PAIR, a, b)
    }

    pub(crate) fn list(&mut self, kind: u8, items: &[Word]) -> Word {
        let mut out = Word::NIL;
        for &it in items.iter().rev() {
            out = self.heap.alloc(kind, it, out);
        }
        out
    }

    pub(crate) fn list_len(&self, mut p: Word) -> usize {
        let mut n = 0;
        while p != Word::NIL {
            n += 1;
            p = self.heap.get(p, 1);
        }
        n
    }

    /// The i-th element of a list.
    pub(crate) fn nth(&self, mut p: Word, i: usize) -> Word {
        for _ in 0..i {
            p = self.heap.get(p, 1);
        }
        self.heap.get(p, 0)
    }

    pub(crate) fn ret(&mut self, v: Word) {
        self.returning = true;
        self.c = v;
        self.e = Word::NIL;
    }

    pub(crate) fn returning_now(&self) -> bool {
        self.returning
    }
    pub(crate) fn current(&self) -> Word {
        self.c
    }

    /// Continue by evaluating resolved code at top level.
    pub(crate) fn eval_code(&mut self, code: Word) {
        self.eval(code, Word::NIL);
    }

    fn eval(&mut self, expr: Word, env: Word) {
        self.returning = false;
        self.c = expr;
        self.e = env;
    }

    /// Any number that is a whole value in range is stored as an immediate
    /// integer; everything else is a boxed float. Programs see one type.
    pub fn number(&mut self, f: f64) -> Word {
        if f.fract() == 0.0 && f >= Word::INT_MIN as f64 && f <= Word::INT_MAX as f64 {
            Word::int(f as i32).unwrap()
        } else {
            self.heap.alloc_float(f)
        }
    }

    /// Build `(error kind irritant)` and raise it.
    pub(crate) fn raise<T>(&mut self, kind: &str, irritant: Word) -> Step<T> {
        let kind = Word::sym(self.intern(kind));
        let payload = self.list(PAIR, &[Word::sym(self.special.error), kind, irritant]);
        Err(Fault::Raise(payload))
    }

    // -- frames ---------------------------------------------------------------

    fn push_frame(&mut self, kind: u8, fields: &[Word]) {
        let mut link = self.k;
        for (i, &f) in fields.iter().enumerate().rev() {
            link = self.heap.alloc(if i == 0 { kind } else { EXT }, f, link);
        }
        self.k = link;
    }

    /// The cell holding field i of the top frame.
    fn field(&self, i: usize) -> Word {
        let mut cell = self.k;
        for _ in 0..i {
            cell = self.heap.get(cell, 1);
        }
        cell
    }

    fn pop_frame(&mut self, cells: usize) {
        let mut cell = self.k;
        for _ in 0..cells {
            let next = self.heap.get(cell, 1);
            self.heap.free(cell);
            cell = next;
        }
        self.k = cell;
    }

    // -- running --------------------------------------------------------------

    pub fn eval_str(&mut self, src: &str) -> Result<Word, String> {
        self.eval_named("<input>", src)
    }

    /// As `eval_named`, for text read from the file at `path`. What it
    /// defines can be written back there: see `sys/source-file`.
    pub fn eval_file(&mut self, path: &str, src: &str) -> Result<Word, String> {
        self.on_disk.insert(self.files.len() as u32);
        self.eval_named(path, src)
    }

    /// Read, resolve and run each form in turn. Returns the last value, which
    /// stays rooted until the next run. `name` is what traces call this text.
    ///
    /// On failure the error's first line is the message; any further lines
    /// are a stack trace.
    pub fn eval_named(&mut self, name: &str, src: &str) -> Result<Word, String> {
        // Every text gets an entry of its own; the text itself is kept only
        // if something in it defines a global.
        let file = self.files.len() as u32;
        self.files.push((name.to_string(), String::new()));
        self.begin_source(name, file);
        let mut reader = Reader::new(src);
        let mut last = Word::NIL;
        self.def_recorded = false;
        loop {
            let start = reader.next_start();
            let datum = reader.next(self);
            self.cur_form = Some((file, start as u32, reader.offset() as u32));
            let code = datum.and_then(|d| d.map(|d| self.resolve_top(d)).transpose());
            self.cur_form = None;
            self.datum_lines.clear();
            if self.def_recorded && self.files[file as usize].1.is_empty() {
                self.files[file as usize].1 = src.to_string();
            }
            match code? {
                Some(code) => last = self.run(code)?,
                None => return Ok(last),
            }
        }
    }

    pub fn run(&mut self, code: Word) -> Result<Word, String> {
        self.k = Word::NIL;
        self.m = Word::NIL;
        self.cancel_timers(None);
        self.scheds.clear(); // none outlives the form that made it
        self.io.forget_owned(); // nor does what their loops were waiting for
        self.eval(code, Word::NIL);
        // If the free list ran out while this form was being read, that
        // was the reader and not a step: collect, and leave the reserve.
        if self.heap.overdraft() > 0 {
            self.collect();
        }
        let mut free_before = self.heap.free_count();
        loop {
            // The only place collection happens: between steps, when every
            // live reference is in a register or the global table.
            if self.gc_stress || self.heap.free_count() < self.reserve || self.heap.collection_due() {
                // If the last step ran the free list out, the heap grew to
                // let it finish. Keep in hand from now on what that step
                // had and what it was given, so that a step of its size
                // never grows the heap again.
                let overdraft = self.heap.overdraft();
                if overdraft > 0 {
                    self.reserve = self.reserve.max(free_before + overdraft);
                }
                self.collect();
            }
            free_before = self.heap.free_count();
            self.steps += 1;
            let mut overrun = None;
            if self.steps >= self.next_tick {
                if self.io.interrupted() {
                    self.fault_site = Word::NIL;
                    let trace = self.trace(Word::NIL, self.k, self.m);
                    self.io.clear_interrupt();
                    self.k = Word::NIL;
                    self.m = Word::NIL;
                    self.ret(Word::NIL);
                    return Err(format!("interrupted{}", trace.join("")));
                }
                self.next_tick = self.steps + TICK;
                overrun = self.overrun();
            }
            if self.profile.is_some() {
                self.profile_step();
            }
            let result = if let Some(scheduler) = overrun {
                // This step goes on stopping the process, and not on what
                // it was about to do.
                self.preempt_under(scheduler, self.c).map(|()| None)
            } else if self.returning {
                self.step_return()
            } else {
                self.step_eval()
            };
            match result {
                Ok(None) => {}
                Ok(Some(value)) => return Ok(value),
                Err(mut fault) => loop {
                    // A builtin's call frame is gone by the time it fails.
                    // Leave a marker in its place, so that the handler's
                    // continuation, and any trace of it, says where.
                    if matches!(fault, Fault::Raise(_)) && self.fault_site != Word::NIL {
                        let site = std::mem::replace(&mut self.fault_site, Word::NIL);
                        self.push_frame(K_AT, &[site]);
                    }
                    match fault {
                        Fault::Raise(payload) => match self.perform(payload) {
                            Ok(()) => break,
                            Err(next) => fault = next,
                        },
                        Fault::Fatal(message) => {
                            self.k = Word::NIL;
                            self.m = Word::NIL;
                            self.ret(Word::NIL);
                            return Err(message);
                        }
                    }
                },
            }
        }
    }

    pub fn collect(&mut self) {
        let registers = [self.c, self.e, self.k, self.m];
        let dead: Vec<u32> = self.scheds.iter_mut().flatten().flat_map(|sched| sched.prune()).collect();
        for ticket in dead {
            self.io.cancel(ticket);
        }
        let scheduled = self.scheds.iter().flatten().flat_map(|s| s.roots());
        let held = self.held.iter().map(|&cell| Word::cell(cell));
        let methods = crate::records::roots(&self.generics);
        self.heap.collect(
            registers.into_iter().chain(self.globals.iter().copied()).chain(held).chain(methods).chain(scheduled),
        );
        // An address nothing refers to any more is closed, and its slot
        // can be given out again.
        for (slot, serial) in std::mem::take(&mut self.heap.dead_addrs) {
            if let Some(sched) = self.scheds.iter_mut().flatten().find(|s| s.serial == serial) {
                sched.close(slot);
            }
        }
        // If a collection frees little, the next one is close behind. Grow
        // so the collector's work stays proportional to allocation, and so
        // that there is always more free than the reserve: otherwise every
        // step would collect.
        let capacity = self.heap.dynamic_capacity();
        let (free, wanted) = (self.heap.free_count(), (capacity / 4).max(self.reserve * 2));
        if !self.gc_stress && free < wanted {
            self.heap.grow((capacity / 2).max(wanted - free));
        }
    }

    fn step_eval(&mut self) -> Step<Option<Word>> {
        let (expr, env) = (self.c, self.e);
        if !expr.is_cell() {
            if let Some(depth) = expr.as_imm(SUB_VAR) {
                let mut cell = env;
                for _ in 0..depth {
                    cell = self.heap.get(cell, 1);
                }
                self.ret(self.heap.get(cell, 0));
            } else if let Some(g) = expr.as_imm(SUB_GLOBAL) {
                let value = self.globals[g as usize];
                if value == Word::UNBOUND {
                    return self.raise("unbound", Word::sym(self.global_syms[g as usize]));
                }
                self.ret(value);
            } else {
                self.ret(expr);
            }
            return Ok(None);
        }
        if self.heap.kind(expr) != PAIR {
            self.ret(expr); // a string or float literal
            return Ok(None);
        }
        let head = self.heap.get(expr, 0);
        let rest = self.heap.get(expr, 1);
        match head.as_imm(SUB_OP) {
            Some(OP_QUOTE) => self.ret(self.heap.get(rest, 0)),
            // Each frame's first field is the code cell of the expression
            // it is waiting on. Besides driving evaluation, that is what a
            // stack trace reads to say where the frame is.
            Some(OP_IF) | Some(OP_DO) | Some(OP_LET) => {
                // DO always has at least two forms: the resolver unwraps
                // shorter ones.
                let kind = match head.as_imm(SUB_OP) {
                    Some(OP_IF) => K_IF,
                    Some(OP_DO) => K_SEQ,
                    _ => K_LET,
                };
                self.push_frame(kind, &[rest, env]);
                self.eval(self.heap.get(rest, 0), env);
            }
            Some(OP_MATCH) => {
                // (MATCH depth pattern body otherwise): no frame, so body
                // and otherwise are evaluated in place of this expression.
                let depth = self.heap.get(rest, 0).as_int();
                let rest = self.heap.get(rest, 1);
                let pattern = self.heap.get(rest, 0);
                let rest = self.heap.get(rest, 1);
                let mut cell = env;
                for _ in 0..depth {
                    cell = self.heap.get(cell, 1);
                }
                let topic = self.heap.get(cell, 0);
                let mut parts = std::mem::take(&mut self.match_parts);
                parts.clear();
                let fitted = self.fits(pattern, topic, env, &mut parts);
                if fitted == Ok(true) {
                    let mut inner = env;
                    for &part in &parts {
                        inner = self.cons(part, inner);
                    }
                    self.eval(self.heap.get(rest, 0), inner);
                } else {
                    self.eval(self.nth(rest, 1), env);
                }
                self.match_parts = parts;
                if let Err(wrong) = fitted {
                    return match wrong.as_imm(SUB_GLOBAL) {
                        Some(global) => self.raise("unbound", Word::sym(self.global_syms[global as usize])),
                        None if wrong.as_imm(SUB_CLASS).is_some() => self.raise("arity", wrong),
                        None => self.raise("not-a-class", wrong),
                    };
                }
            }
            Some(OP_LAMBDA) => {
                let closure = self.heap.alloc(CLOSURE, expr, env);
                self.ret(closure);
            }
            Some(OP_IN) => {
                // (IN depth expr): expr in the environment that many cells
                // down. No frame. The resolver puts a LAMBDA here, for a
                // local function named by one defined beside it, and the
                // closure is made at once.
                let depth = self.heap.get(rest, 0).as_int();
                let inner = self.nth(rest, 1);
                let mut cell = env;
                for _ in 0..depth {
                    cell = self.heap.get(cell, 1);
                }
                if self.heap.is(inner, PAIR) && self.heap.get(inner, 0) == Word::op(OP_LAMBDA) {
                    let closure = self.heap.alloc(CLOSURE, inner, cell);
                    self.ret(closure);
                } else {
                    self.eval(inner, cell);
                }
            }
            Some(OP_DEFINE) => {
                self.push_frame(K_DEF, &[self.heap.get(rest, 0)]);
                self.eval(self.nth(rest, 1), env);
            }
            Some(_) => return Err(Fault::Fatal("corrupt code: unknown opcode".into())),
            None => {
                // A call. The callee is evaluated first; UNBOUND marks that
                // it has not arrived yet.
                self.push_frame(K_ARGS, &[expr, Word::NIL, Word::UNBOUND, env]);
                self.eval(head, env);
            }
        }
        Ok(None)
    }

    /// Whether a value fits a pattern, as the resolver stores one; and the
    /// parts of the value the pattern names, in order.
    ///
    /// `env` is where the match is: a pattern can hold a variable, to be
    /// compared with the value, or that holds the class of a record. What
    /// is wrong with one is given back as a word: the GLOBAL that is
    /// unbound, the class that has another number of slots than the pattern,
    /// or the value that should have been a class and is not.
    fn fits(&self, mut pattern: Word, mut value: Word, env: Word, parts: &mut Vec<Word>) -> Result<bool, Word> {
        loop {
            if let Some(op) = pattern.as_imm(SUB_OP) {
                if op == PAT_BIND {
                    parts.push(value);
                }
                return Ok(true);
            }
            if !pattern.is_cell() {
                if let Some(depth) = pattern.as_imm(SUB_VAR) {
                    let mut cell = env;
                    for _ in 0..depth {
                        cell = self.heap.get(cell, 1);
                    }
                    return Ok(self.equal(self.heap.get(cell, 0), value));
                }
                if let Some(global) = pattern.as_imm(SUB_GLOBAL) {
                    let held = self.globals[global as usize];
                    return if held == Word::UNBOUND { Err(pattern) } else { Ok(self.equal(held, value)) };
                }
                return Ok(pattern == value); // (), a number, a symbol, a boolean
            }
            if self.heap.kind(pattern) != PAIR {
                // A record's class is a number. In a pattern for a record
                // it is a variable.
                if self.heap.kind(pattern) != RECORD || self.heap.get(pattern, 0).is_int() {
                    return Ok(self.equal(pattern, value)); // a string or a float
                }
                let slots = self.heap.get(pattern, 1);
                let count = self.heap.get(slots, 0).as_int();
                if !self.fits_class(self.heap.get(pattern, 0), count, value, env)? {
                    return Ok(false);
                }
                pattern = self.heap.get(slots, 1);
                value = self.heap.get(value, 1);
                continue;
            }
            let first = self.heap.get(pattern, 0);
            if first == Word::op(OP_QUOTE) {
                return Ok(self.equal(self.nth(pattern, 1), value));
            }
            if !self.heap.is(value, PAIR) || !self.fits(first, self.heap.get(value, 0), env, parts)? {
                return Ok(false);
            }
            pattern = self.heap.get(pattern, 1);
            value = self.heap.get(value, 1);
        }
    }

    /// Whether a value is a record that a pattern for the class in the
    /// variable `class` can take apart. The pattern is checked against the
    /// class whatever the value is, so that a mistake in a clause is found
    /// the first time it is tried.
    fn fits_class(&self, class: Word, count: i32, value: Word, env: Word) -> Result<bool, Word> {
        let held = if let Some(global) = class.as_imm(SUB_GLOBAL) {
            match self.globals[global as usize] {
                Word::UNBOUND => return Err(class),
                held => held,
            }
        } else {
            self.nth(env, class.as_imm(SUB_VAR).unwrap() as usize)
        };
        let version = held.as_imm(SUB_CLASS).ok_or(held)?;
        let slots = self.slot_count(version) as i32;
        let right_number = if count < 0 { -1 - count <= slots } else { count == slots };
        if !right_number {
            return Err(held);
        }
        Ok(self.heap.is(value, RECORD) && self.has_slots_of(self.class_of(value), version))
    }

    fn step_return(&mut self) -> Step<Option<Word>> {
        let value = self.c;
        if self.k == Word::NIL {
            // End of segment: fall through to the one below, or finish.
            if self.m == Word::NIL {
                return Ok(Some(value));
            }
            let entry = self.heap.get(self.m, 0);
            let below = self.heap.get(self.m, 1);
            self.k = self.heap.get(entry, 1);
            self.heap.free(entry);
            self.heap.free(self.m);
            self.m = below;
            return Ok(None);
        }
        match self.heap.kind(self.k) {
            K_IF => {
                let test = self.heap.get(self.field(0), 0);
                let env = self.heap.get(self.field(1), 0);
                self.pop_frame(2);
                let branch = self.nth(test, if value.truthy() { 1 } else { 2 });
                self.eval(branch, env);
            }
            K_SEQ => {
                let finished = self.heap.get(self.field(0), 0);
                let env = self.heap.get(self.field(1), 0);
                let next = self.heap.get(finished, 1);
                if self.heap.get(next, 1) == Word::NIL {
                    self.pop_frame(2); // the last form is in tail position
                } else {
                    self.heap.set(self.field(0), 0, next);
                }
                self.eval(self.heap.get(next, 0), env);
            }
            K_LET => {
                let body = self.nth(self.heap.get(self.field(0), 0), 1);
                let env = self.heap.get(self.field(1), 0);
                self.pop_frame(2);
                let env = self.cons(value, env);
                self.eval(body, env);
            }
            K_AT => {
                // resumed with a value to use in place of the failed call
                self.pop_frame(1);
            }
            K_DEF => {
                let g = self.heap.get(self.field(0), 0).as_imm(SUB_GLOBAL).unwrap() as usize;
                self.pop_frame(1);
                self.globals[g] = value;
                self.ret(Word::sym(self.global_syms[g]));
            }
            K_ARGS => {
                let (at_c, acc_c, callee_c, env_c) = (self.field(0), self.field(1), self.field(2), self.field(3));
                let at = self.heap.get(at_c, 0);
                let next = self.heap.get(at, 1);
                if self.heap.get(callee_c, 0) == Word::UNBOUND {
                    // The value is the callee. A closure's arguments build
                    // its environment in place; a builtin's build a list.
                    let acc = if self.heap.is(value, CLOSURE) {
                        self.closure_env(value, self.list_len(next))?
                    } else if Self::takes_a_list(value) {
                        Word::NIL
                    } else {
                        return self.raise("not-callable", value);
                    };
                    self.heap.set(callee_c, 0, value);
                    self.heap.set(acc_c, 0, acc);
                } else {
                    let acc = self.cons(value, self.heap.get(acc_c, 0));
                    self.heap.set(acc_c, 0, acc);
                }
                if next == Word::NIL {
                    let callee = self.heap.get(callee_c, 0);
                    let acc = self.heap.get(acc_c, 0);
                    self.pop_frame(4); // so every call is a tail call
                    // The frame is gone, so if a builtin fails this is the
                    // only record of where it was called from.
                    self.fault_site = at;
                    self.apply(callee, acc)?;
                    self.fault_site = Word::NIL;
                } else {
                    self.heap.set(at_c, 0, next);
                    self.eval(self.heap.get(next, 0), self.heap.get(env_c, 0));
                }
            }
            _ => return Err(Fault::Fatal("corrupt continuation".into())),
        }
        Ok(None)
    }

    /// Check arity and return the environment the arguments are consed onto.
    fn closure_env(&mut self, closure: Word, nargs: usize) -> Step<Word> {
        let code = self.heap.get(closure, 0);
        let env = self.heap.get(closure, 1);
        let nfixed = self.nth(code, 1).as_int() as usize;
        let flags = self.nth(code, 2).as_int();
        if nargs < nfixed || (nargs > nfixed && flags & LAMBDA_REST == 0) {
            return self.raise("arity", closure);
        }
        Ok(if flags & LAMBDA_SELF != 0 { self.cons(closure, env) } else { env })
    }

    /// `acc` is the finished environment (closure) or the reversed argument
    /// list (builtin).
    fn apply(&mut self, callee: Word, mut acc: Word) -> Step<()> {
        if let Some(id) = callee.as_imm(SUB_BUILTIN) {
            return self.call_builtin(id, acc);
        }
        if callee.as_imm(SUB_GENERIC).is_some() {
            return self.generic_call(callee, acc);
        }
        if callee.as_imm(SUB_CLASS).is_some() {
            let record = self.construct(callee, acc)?;
            self.ret(record);
            return Ok(());
        }
        if callee.as_imm(SUB_SCHED).is_some() {
            // a scheduler called as a handler: (payload k), reversed
            if self.list_len(acc) != 2 {
                return self.raise("arity", callee);
            }
            let rest = self.heap.get(acc, 1);
            let (k, payload) = (self.heap.get(acc, 0), self.heap.get(rest, 0));
            self.heap.free(acc);
            self.heap.free(rest);
            return self.sched_dispatch(callee, payload, k);
        }
        let code = self.heap.get(callee, 0);
        let flags = self.nth(code, 2).as_int();
        if flags & LAMBDA_REST != 0 {
            acc = self.gather_rest(callee, acc, self.nth(code, 1).as_int() as usize, flags);
        }
        self.eval(self.nth(code, 3), acc);
        Ok(())
    }

    /// Move the arguments beyond the fixed ones off the environment and
    /// into a list, which becomes the last binding.
    fn gather_rest(&mut self, closure: Word, acc: Word, nfixed: usize, flags: i32) -> Word {
        // Count the argument cells: they sit above the closure's own
        // environment (or above the self cell that points at it).
        let base = self.heap.get(closure, 1);
        let is_base = |vm: &Vm, cell: Word| {
            if flags & LAMBDA_SELF != 0 {
                vm.heap.get(cell, 1) == base && vm.heap.get(cell, 0) == closure
            } else {
                cell == base
            }
        };
        let (mut nargs, mut cell) = (0, acc);
        while !is_base(self, cell) {
            nargs += 1;
            cell = self.heap.get(cell, 1);
        }
        let (mut rest, mut cell) = (Word::NIL, acc);
        for _ in nfixed..nargs {
            let (item, next) = (self.heap.get(cell, 0), self.heap.get(cell, 1));
            self.heap.free(cell); // not yet visible to anyone else
            rest = self.cons(item, rest);
            cell = next;
        }
        self.cons(rest, cell)
    }

    /// Whether something that is not a closure can be called. Its
    /// arguments are gathered into a list, last first: a builtin, a
    /// scheduler (as a handler), a generic function, or a class. This is
    /// on the path of every call of a builtin. Counted in instructions,
    /// `fib` came out 2% worse with these in another order, and with the
    /// rarer kinds moved into a function of their own.
    pub(crate) fn takes_a_list(callee: Word) -> bool {
        callee.as_imm(SUB_BUILTIN).is_some()
            || callee.as_imm(SUB_SCHED).is_some()
            || callee.as_imm(SUB_GENERIC).is_some()
            || callee.as_imm(SUB_CLASS).is_some()
    }

    /// Call something with values already in hand.
    pub(crate) fn apply_values(&mut self, callee: Word, args: &[Word]) -> Step<()> {
        let mut acc = if self.heap.is(callee, CLOSURE) {
            self.closure_env(callee, args.len())?
        } else if Self::takes_a_list(callee) {
            Word::NIL
        } else {
            return self.raise("not-callable", callee);
        };
        for &a in args {
            acc = self.cons(a, acc);
        }
        self.apply(callee, acc)
    }

    // -- control --------------------------------------------------------------

    /// (handle thunk handler): run thunk in a new segment.
    pub(crate) fn handle(&mut self, thunk: Word, handler: Word) -> Step<()> {
        let entry = self.cons(handler, self.k);
        self.m = self.cons(entry, self.m);
        self.k = Word::NIL;
        self.apply_values(thunk, &[])
    }

    /// (perform payload): detach the current segment as a continuation and
    /// call the nearest handler with it, in the segment below.
    pub(crate) fn perform(&mut self, payload: Word) -> Step<()> {
        let site = std::mem::replace(&mut self.fault_site, Word::NIL);
        if self.m == Word::NIL {
            let trace = self.trace(site, self.k, Word::NIL);
            return Err(Fault::Fatal(format!("unhandled: {}{}", self.show(payload), trace.join(""))));
        }
        let entry = self.heap.get(self.m, 0);
        let below = self.heap.get(self.m, 1);
        let handler = self.heap.get(entry, 0);
        let continuation = self.heap.alloc(CONT, self.k, handler);
        self.k = self.heap.get(entry, 1);
        self.heap.free(entry);
        self.heap.free(self.m);
        self.m = below;
        self.apply_values(handler, &[payload, continuation])
    }

    /// (resume k value): put the segment back, under its handler, and hand
    /// it the value. A continuation can be resumed once.
    pub(crate) fn resume(&mut self, continuation: Word, value: Word) -> Step<()> {
        if !self.heap.is(continuation, CONT) {
            return self.raise("not-a-continuation", continuation);
        }
        let frames = self.heap.get(continuation, 0);
        if frames == Word::UNBOUND {
            return self.raise("dead-continuation", continuation);
        }
        self.heap.set(continuation, 0, Word::UNBOUND);
        let entry = self.cons(self.heap.get(continuation, 1), self.k);
        self.m = self.cons(entry, self.m);
        self.k = frames;
        self.ret(value);
        Ok(())
    }

    /// The scheduler whose process is running, if a handler is one that is
    /// still there.
    pub(crate) fn live_scheduler(&self, handler: Word) -> Option<&crate::sched::Sched> {
        self.scheds.get(handler.as_imm(SUB_SCHED)? as usize)?.as_ref()
    }

    /// The nearest scheduler running this, as the cell of m it is in.
    pub(crate) fn nearest_scheduler(&self) -> Option<Word> {
        let mut cell = self.m;
        while cell != Word::NIL {
            if self.live_scheduler(self.heap.get(self.heap.get(cell, 0), 0)).is_some() {
                return Some(cell);
            }
            cell = self.heap.get(cell, 1);
        }
        None
    }

    /// A tick: whether some scheduler running this gives its processes a
    /// share of steps, and this one has had more. Gives the cell of m it is
    /// in: the outermost, when one runs inside another, since stopping that
    /// one's process stops everything inside it.
    ///
    /// A process is only stopped as it returns a value, when its frames are
    /// all there is to keep. That is never many steps off, so if this is
    /// not such a moment the next step is looked at instead. Otherwise the
    /// next tick is moved up to when the first share runs out.
    #[cold]
    fn overrun(&mut self) -> Option<Word> {
        if !self.scheds.iter().flatten().any(|sched| sched.share.is_some()) {
            return None;
        }
        if !self.returning {
            self.next_tick = self.steps + 1;
            return None;
        }
        let (mut found, mut cell, mut next) = (None, self.m, self.next_tick);
        while cell != Word::NIL {
            let handler = self.heap.get(self.heap.get(cell, 0), 0);
            if let Some(end) = self.live_scheduler(handler).and_then(|sched| sched.share_ends()) {
                if self.steps >= end {
                    found = Some(cell);
                } else {
                    next = next.min(end);
                }
            }
            cell = self.heap.get(cell, 1);
        }
        self.next_tick = next;
        found
    }

    /// Take the running process off a scheduler, given as the cell of m it
    /// is in: detach everything above that as one continuation, however
    /// many handlers the process is inside, and be left where the scheduler
    /// was called from. Gives the scheduler and the continuation.
    ///
    /// Nothing is performed, so the handlers in between do not hear of it.
    ///
    ///   m:  (h1 . k1) → (h2 . k2) → (scheduler . k3) → below
    ///       └───── segments ─────┘
    ///
    /// becomes CONT (k . EXT (scheduler . segments)), with k3 and `below`
    /// for the registers. The cells of m have one owner, so they are cut
    /// off and joined on again as they are. With no segments in between it
    /// is the continuation `perform` would have made.
    ///
    /// Only sched.rs holds a continuation of several segments. None is
    /// given to a program, so `resume` and ctl/trace do not know of them.
    pub(crate) fn detach_process(&mut self, cell: Word) -> (Word, Word) {
        let entry = self.heap.get(cell, 0);
        let scheduler = self.heap.get(entry, 0);
        let handler = if cell == self.m {
            scheduler
        } else {
            let mut last = self.m;
            while self.heap.get(last, 1) != cell {
                last = self.heap.get(last, 1);
            }
            self.heap.set(last, 1, Word::NIL);
            self.heap.alloc(EXT, scheduler, self.m)
        };
        let continuation = self.heap.alloc(CONT, self.k, handler);
        self.k = self.heap.get(entry, 1);
        self.m = self.heap.get(cell, 1);
        self.heap.free(entry);
        self.heap.free(cell);
        (scheduler, continuation)
    }

    /// Put back what `detach_process` cut off, if there is any, on top of
    /// the scheduler's own segment, which is the top of m. `handler` is the
    /// second half of the continuation, and is used up.
    pub(crate) fn reattach_segments(&mut self, handler: Word) {
        if !self.heap.is(handler, EXT) {
            return;
        }
        let segments = self.heap.get(handler, 1);
        self.heap.free(handler);
        let mut last = segments;
        while self.heap.get(last, 1) != Word::NIL {
            last = self.heap.get(last, 1);
        }
        self.heap.set(last, 1, self.m);
        self.m = segments;
        // One of the segments may be a scheduler inside this one, whose
        // process had also had its share. Look at the next step. Left until
        // this scheduler's own share ended, the outer would be stopped
        // again then, and the inner one never.
        self.next_tick = self.steps + 1;
    }
}

impl Default for Vm {
    fn default() -> Self {
        Vm::new()
    }
}
