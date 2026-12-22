//! Records and generic functions.
//!
//! A record is a value of a class: a name, and a value for each of the
//! class's slots. It is never changed; `rec/with` gives another. On the
//! heap it is one cell, (class . values), and the values are an ordinary
//! list, so a record of n slots is n + 1 cells and everything that already
//! walks lists (the collector, equality, the printer) walks it too.
//!
//! A class has at most one parent, and its slots come after its parent's.
//! So a slot is at the same place in a class and in everything that
//! inherits from it, and what a class inherits from is a chain, nearest
//! first, with no order to compute. Every value has a class: those that
//! are not records have one of the built-in ones below.
//!
//! A generic function has methods, each for arguments of certain classes.
//! Calling it finds the classes of its first few arguments, looks them up
//! in a cache, and calls the method found there. That happens inside the
//! call itself, so a call of a generic function is no more machine steps
//! than a call of an ordinary one. On a miss the applicable methods are
//! found and put in order here, in Rust: with single inheritance that is
//! a comparison of places in two chains.
//!
//! The cache holds the applicable methods as a list, most specific first.
//! A method is called with the rest of that list as its first argument,
//! and `(gen/next next args ...)` calls the head of it. So "the next
//! method" is the tail of a list that already exists, and nothing is
//! allocated to make it.
//!
//! Classes are kept by version. Defining a class again with other slots
//! makes a new version under the same name; a record made before then
//! belongs to the old one, and its slots are still read by name
//! correctly. Methods are for a class by name, so they apply to both.
//! Nothing here can form a cycle: a class names its ancestors, and a
//! record holds the number of its class's version.

use std::collections::HashMap;

use crate::heap::{ADDR, CLOSURE, CONT, DICT, FLOAT, PAIR, RECORD, STR};
use crate::machine::{Step, Vm};
use crate::word::*;

/// How many arguments a generic function can choose its method by.
pub const MAX_CHOSEN: usize = 4;

/// The classes of values that are not records, each with its parent. Their
/// places here are their numbers. The names are the ones `type/of` gives,
/// with `any` over everything, `list` over pairs and (), and `function`
/// over what can be called.
const BUILT_IN: &[(&str, &str)] = &[
    ("any", ""),
    ("num", "any"),
    ("str", "any"),
    ("sym", "any"),
    ("bool", "any"),
    ("list", "any"),
    ("cons", "list"),
    ("nil", "list"),
    ("dict", "any"),
    ("function", "any"),
    ("lambda", "function"),
    ("builtin", "function"),
    ("generic", "function"),
    ("class", "function"),
    ("continuation", "any"),
    ("address", "any"),
    ("scheduler", "any"),
    ("record", "any"),
];
const C_ANY: u32 = 0;
const C_NUM: u32 = 1;
const C_STR: u32 = 2;
const C_SYM: u32 = 3;
const C_BOOL: u32 = 4;
const C_CONS: u32 = 6;
const C_NIL: u32 = 7;
const C_DICT: u32 = 8;
const C_LAMBDA: u32 = 10;
const C_BUILTIN: u32 = 11;
const C_GENERIC: u32 = 12;
const C_CLASS: u32 = 13;
const C_CONTINUATION: u32 = 14;
const C_ADDRESS: u32 = 15;
const C_SCHEDULER: u32 = 16;
const C_RECORD: u32 = 17;

pub(crate) struct Class {
    pub(crate) name: u32,
    /// Every slot, the parent's first.
    slots: Vec<u32>,
    /// This class and what it inherits from, nearest first, by name.
    ancestors: Vec<u32>,
}

struct Method {
    /// A class name for each argument the generic function chooses by.
    specializers: Vec<u32>,
    function: Word,
}

pub(crate) struct Generic {
    pub(crate) name: u32,
    /// How many arguments it chooses by.
    chosen: usize,
    methods: Vec<Method>,
    /// The classes of those arguments, by version, to the applicable
    /// methods as a list, most specific first. Emptied when a method is
    /// added. A new version of a class is a new number, which is simply
    /// not here yet.
    cache: HashMap<[u32; MAX_CHOSEN], Word>,
    /// The entry of the cache used last. Most calls from one place are
    /// with arguments of the same classes as the call before.
    last: ([u32; MAX_CHOSEN], Word),
}

/// What the collector must keep for the generic functions: their methods,
/// and the lists in their caches.
pub(crate) fn roots(generics: &[Generic]) -> impl Iterator<Item = Word> + '_ {
    generics.iter().flat_map(|g| g.methods.iter().map(|m| m.function).chain(g.cache.values().copied()))
}

impl Vm {
    /// The built-in classes, at their numbers.
    pub(crate) fn init_classes(&mut self) {
        for (name, parent) in BUILT_IN {
            let name = self.intern(name);
            let mut ancestors = vec![name];
            if !parent.is_empty() {
                let parent = self.intern(parent);
                let parent = self.class_ids[&parent];
                ancestors.extend_from_slice(&self.classes[parent as usize].ancestors);
            }
            self.class_ids.insert(name, self.classes.len() as u32);
            self.classes.push(Class { name, slots: Vec::new(), ancestors });
        }
    }

    /// The class of any value, as the number of its version.
    pub(crate) fn class_of(&self, w: Word) -> u32 {
        if w.is_int() {
            C_NUM
        } else if w.is_cell() {
            match self.heap.kind(w) {
                RECORD => self.heap.get(w, 0).as_int() as u32,
                PAIR => C_CONS,
                STR => C_STR,
                FLOAT => C_NUM,
                CLOSURE => C_LAMBDA,
                DICT => C_DICT,
                CONT => C_CONTINUATION,
                ADDR => C_ADDRESS,
                _ => C_ANY,
            }
        } else if w == Word::NIL {
            C_NIL
        } else if w == Word::TRUE || w == Word::FALSE {
            C_BOOL
        } else if w.as_imm(SUB_SYM).is_some() {
            C_SYM
        } else if w.as_imm(SUB_BUILTIN).is_some() {
            C_BUILTIN
        } else if w.as_imm(SUB_GENERIC).is_some() {
            C_GENERIC
        } else if w.as_imm(SUB_CLASS).is_some() {
            C_CLASS
        } else if w.as_imm(SUB_SCHED).is_some() {
            C_SCHEDULER
        } else {
            C_ANY
        }
    }

    /// The name of a value's class.
    pub(crate) fn class_name_of(&self, w: Word) -> u32 {
        self.classes[self.class_of(w) as usize].name
    }

    /// A class from its name, or from itself: the number of its latest
    /// version.
    fn class_named(&mut self, w: Word) -> Step<u32> {
        if let Some(version) = w.as_imm(SUB_CLASS) {
            return Ok(version);
        }
        match w.as_imm(SUB_SYM).map(|name| self.class_ids.get(&name).copied()) {
            Some(Some(version)) => Ok(version),
            Some(None) => self.raise("no-class", w),
            None => self.raise("not-a-class", w),
        }
    }

    /// A class from its name or itself, or the class of a record.
    fn class_named_or_of(&mut self, w: Word) -> Step<u32> {
        if self.heap.is(w, RECORD) {
            Ok(self.class_of(w))
        } else {
            self.class_named(w)
        }
    }

    fn symbols_of(&mut self, list: Word) -> Step<Vec<u32>> {
        let mut out = Vec::new();
        let mut p = list;
        while p != Word::NIL {
            if !self.heap.is(p, PAIR) {
                return self.raise("not-a-list", list);
            }
            match self.heap.get(p, 0).as_imm(SUB_SYM) {
                Some(name) => out.push(name),
                None => return self.raise("not-a-symbol", self.heap.get(p, 0)),
            }
            p = self.heap.get(p, 1);
        }
        Ok(out)
    }

    fn list_of_symbols(&mut self, names: &[u32]) -> Word {
        let words: Vec<Word> = names.iter().map(|&name| Word::sym(name)).collect();
        self.list(PAIR, &words)
    }

    // -- records --------------------------------------------------------------

    /// (rec/define name parent slots): a class, as a value that makes
    /// records when it is called.
    pub(crate) fn rec_define(&mut self, name: Word, parent: Word, slots: Word) -> Step<Word> {
        let Some(name_sym) = name.as_imm(SUB_SYM) else {
            return self.raise("not-a-symbol", name);
        };
        let record = self.classes[C_RECORD as usize].name;
        let old = self.class_ids.get(&name_sym).copied();
        if old.is_some_and(|old| (old as usize) < BUILT_IN.len()) {
            return self.raise("built-in-class", name);
        }
        let parent_version = if parent == Word::NIL { C_RECORD } else { self.class_named(parent)? };
        if !self.classes[parent_version as usize].ancestors.contains(&record) {
            // a record cannot be a kind of number
            return self.raise("not-a-record-class", parent);
        }
        let mut all = self.classes[parent_version as usize].slots.clone();
        for slot in self.symbols_of(slots)? {
            if all.contains(&slot) {
                return self.raise("duplicate-slot", Word::sym(slot));
            }
            all.push(slot);
        }
        let mut ancestors = vec![name_sym];
        ancestors.extend_from_slice(&self.classes[parent_version as usize].ancestors);
        // The same definition again, as when a file is loaded twice, is
        // the class there already is.
        if let Some(old) = old {
            let class = &self.classes[old as usize];
            if class.slots == all && class.ancestors == ancestors {
                return Ok(Word::imm(SUB_CLASS, old));
            }
        }
        let version = self.classes.len() as u32;
        self.classes.push(Class { name: name_sym, slots: all, ancestors });
        self.class_ids.insert(name_sym, version);
        Ok(Word::imm(SUB_CLASS, version))
    }

    /// A class called: a record of it, with the arguments as its slots.
    /// `rev` is the argument list in reverse, and is used up.
    pub(crate) fn construct(&mut self, class: Word, rev: Word) -> Step<Word> {
        let version = class.as_imm(SUB_CLASS).unwrap();
        if (version as usize) < BUILT_IN.len() {
            return self.raise("not-callable", class);
        }
        if self.list_len(rev) != self.classes[version as usize].slots.len() {
            return self.raise("arity", class);
        }
        // Reverse in place: each cell is freed and at once reused.
        let (mut values, mut p) = (Word::NIL, rev);
        while p != Word::NIL {
            let (item, next) = (self.heap.get(p, 0), self.heap.get(p, 1));
            self.heap.free(p);
            values = self.cons(item, values);
            p = next;
        }
        Ok(self.heap.alloc(RECORD, Word::int(version as i32).unwrap(), values))
    }

    pub(crate) fn slot_count(&self, version: u32) -> usize {
        self.classes[version as usize].slots.len()
    }

    /// Whether a record of the class version `have` begins with the slots
    /// of the version `want`: it is of that class or inherits from it, and
    /// neither has been defined again since with other slots there.
    pub(crate) fn has_slots_of(&self, have: u32, want: u32) -> bool {
        if have == want {
            return true;
        }
        let (have, want) = (&self.classes[have as usize], &self.classes[want as usize]);
        have.ancestors.contains(&want.name) && have.slots.starts_with(&want.slots)
    }

    /// Where a slot is in a record.
    fn slot_index(&mut self, record: Word, slot: Word) -> Step<usize> {
        if !self.heap.is(record, RECORD) {
            return self.raise("not-a-record", record);
        }
        let class = &self.classes[self.class_of(record) as usize];
        match slot.as_imm(SUB_SYM).and_then(|name| class.slots.iter().position(|s| *s == name)) {
            Some(index) => Ok(index),
            None => self.raise("no-slot", slot),
        }
    }

    /// (rec/get record slot)
    pub(crate) fn rec_get(&mut self, record: Word, slot: Word) -> Step<Word> {
        let index = self.slot_index(record, slot)?;
        Ok(self.nth(self.heap.get(record, 1), index))
    }

    /// (rec/with record slot value ...): another record of the same class.
    /// It shares the values after the last slot that differs.
    pub(crate) fn rec_with(&mut self, args: &[Word]) -> Step<Word> {
        let Some(&record) = args.first() else {
            return self.raise("arity", Word::NIL);
        };
        if !self.heap.is(record, RECORD) {
            return self.raise("not-a-record", record);
        }
        if args.len().is_multiple_of(2) {
            return self.raise("arity", record);
        }
        let mut changes: Vec<(usize, Word)> = Vec::new();
        for pair in args[1..].chunks(2) {
            changes.push((self.slot_index(record, pair[0])?, pair[1]));
        }
        let Some(last) = changes.iter().map(|(index, _)| *index).max() else {
            return Ok(record);
        };
        let mut values = Vec::with_capacity(last + 1);
        let mut rest = self.heap.get(record, 1);
        for _ in 0..=last {
            values.push(self.heap.get(rest, 0));
            rest = self.heap.get(rest, 1);
        }
        for (index, value) in changes {
            values[index] = value; // the later of two for one slot
        }
        for &value in values.iter().rev() {
            rest = self.cons(value, rest);
        }
        Ok(self.heap.alloc(RECORD, self.heap.get(record, 0), rest))
    }

    /// (rec/values record): its values, in the order of its slots.
    pub(crate) fn rec_values(&mut self, record: Word) -> Step<Word> {
        if !self.heap.is(record, RECORD) {
            return self.raise("not-a-record", record);
        }
        Ok(self.heap.get(record, 1))
    }

    /// (rec/slots class): the names of its slots, in order.
    pub(crate) fn rec_slots(&mut self, class: Word) -> Step<Word> {
        let version = self.class_named_or_of(class)?;
        let slots = self.classes[version as usize].slots.clone();
        Ok(self.list_of_symbols(&slots))
    }

    /// (rec/ancestors class): its name and those of what it inherits from,
    /// nearest first.
    pub(crate) fn rec_ancestors(&mut self, class: Word) -> Step<Word> {
        let version = self.class_named_or_of(class)?;
        let ancestors = self.classes[version as usize].ancestors.clone();
        Ok(self.list_of_symbols(&ancestors))
    }

    /// (type/is? value class): whether the value's class is that class or
    /// inherits from it.
    pub(crate) fn type_is(&mut self, value: Word, class: Word) -> Step<Word> {
        let wanted = self.class_named(class)?;
        let name = self.classes[wanted as usize].name;
        Ok(Word::bool(self.classes[self.class_of(value) as usize].ancestors.contains(&name)))
    }

    // -- generic functions ----------------------------------------------------

    fn generic_named(&mut self, w: Word) -> Step<usize> {
        if let Some(index) = w.as_imm(SUB_GENERIC) {
            return Ok(index as usize);
        }
        match w.as_imm(SUB_SYM).and_then(|name| self.generic_ids.get(&name).copied()) {
            Some(index) => Ok(index as usize),
            None => self.raise("not-a-generic", w),
        }
    }

    /// (gen/define name chosen): the generic function of that name, which
    /// chooses its method by its first `chosen` arguments.
    pub(crate) fn gen_define(&mut self, name: Word, chosen: Word) -> Step<Word> {
        let Some(name_sym) = name.as_imm(SUB_SYM) else {
            return self.raise("not-a-symbol", name);
        };
        if !chosen.is_int() || chosen.as_int() < 1 || chosen.as_int() as usize > MAX_CHOSEN {
            return self.raise("not-a-number-of-arguments", chosen);
        }
        let chosen = chosen.as_int() as usize;
        let index = match self.generic_ids.get(&name_sym) {
            // The same again keeps its methods, which may be in other
            // files. Choosing by another number of arguments is another
            // function: its methods would not fit.
            Some(&index) => {
                let generic = &mut self.generics[index as usize];
                if generic.chosen != chosen {
                    generic.chosen = chosen;
                    generic.methods.clear();
                    generic.cache.clear();
                    generic.last.1 = Word::NIL;
                }
                index
            }
            None => {
                let index = self.generics.len() as u32;
                self.generics.push(Generic {
                    name: name_sym,
                    chosen,
                    methods: Vec::new(),
                    cache: HashMap::new(),
                    last: ([0; MAX_CHOSEN], Word::NIL),
                });
                self.generic_ids.insert(name_sym, index);
                index
            }
        };
        Ok(Word::imm(SUB_GENERIC, index))
    }

    /// (gen/add generic classes function): a method for arguments of those
    /// classes, in place of any there was for exactly those.
    pub(crate) fn gen_add(&mut self, generic: Word, classes: Word, function: Word) -> Step<Word> {
        let index = self.generic_named(generic)?;
        if !self.heap.is(function, CLOSURE) && function.as_imm(SUB_BUILTIN).is_none() {
            return self.raise("not-callable", function);
        }
        let mut specializers = Vec::new();
        let mut p = classes;
        while p != Word::NIL {
            if !self.heap.is(p, PAIR) {
                return self.raise("not-a-list", classes);
            }
            // a class there is, so that a name spelt wrongly is not a
            // method that is never chosen
            let version = self.class_named(self.heap.get(p, 0))?;
            specializers.push(self.classes[version as usize].name);
            p = self.heap.get(p, 1);
        }
        let g = &mut self.generics[index];
        if specializers.len() != g.chosen {
            return self.raise("wrong-number-of-classes", classes);
        }
        match g.methods.iter_mut().find(|m| m.specializers == specializers) {
            Some(method) => method.function = function,
            None => g.methods.push(Method { specializers, function }),
        }
        g.cache.clear();
        g.last.1 = Word::NIL;
        Ok(Word::imm(SUB_GENERIC, index as u32))
    }

    /// (gen/methods generic): the classes each of its methods is for.
    pub(crate) fn gen_methods(&mut self, generic: Word) -> Step<Word> {
        let index = self.generic_named(generic)?;
        let all: Vec<Vec<u32>> = self.generics[index].methods.iter().map(|m| m.specializers.clone()).collect();
        let lists: Vec<Word> = all.iter().map(|names| self.list_of_symbols(names)).collect();
        Ok(self.list(PAIR, &lists))
    }

    /// A generic function called. `rev` is the argument list in reverse,
    /// and is used up. The method is called with the methods after it as
    /// its first argument, then these.
    pub(crate) fn generic_call(&mut self, callee: Word, rev: Word) -> Step<()> {
        let index = callee.as_imm(SUB_GENERIC).unwrap() as usize;
        let n = self.list_len(rev);
        let mut few = [Word::NIL; 9];
        let mut many = Vec::new();
        let call: &mut [Word] = if n < few.len() {
            &mut few[..n + 1]
        } else {
            many.resize(n + 1, Word::NIL);
            &mut many
        };
        let (mut p, mut at) = (rev, n);
        while p != Word::NIL {
            call[at] = self.heap.get(p, 0);
            at -= 1;
            let next = self.heap.get(p, 1);
            self.heap.free(p);
            p = next;
        }
        let chosen = self.generics[index].chosen;
        if n < chosen {
            return self.raise("arity", callee);
        }
        let mut key = [0; MAX_CHOSEN];
        for (place, argument) in key.iter_mut().zip(&call[1..=chosen]) {
            *place = self.class_of(*argument);
        }
        let generic = &mut self.generics[index];
        let methods = if generic.last.1 != Word::NIL && generic.last.0 == key {
            generic.last.1
        } else {
            let methods = match generic.cache.get(&key) {
                Some(&methods) => methods,
                None => self.applicable(index, key)?,
            };
            self.generics[index].last = (key, methods);
            methods
        };
        call[0] = self.heap.get(methods, 1);
        self.apply_values(self.heap.get(methods, 0), call)
    }

    /// The methods that apply to arguments of these classes, most specific
    /// first, as a list, which is remembered. A method applies if each of
    /// its classes is the argument's or one it inherits from. One is more
    /// specific than another if its class for the first argument is
    /// nearer the argument's own; if those are the same class, the second
    /// argument decides, and so on. No two can tie: methods for the same
    /// classes are one method.
    fn applicable(&mut self, index: usize, key: [u32; MAX_CHOSEN]) -> Step<Word> {
        let generic = &self.generics[index];
        let mut found: Vec<([usize; MAX_CHOSEN], Word)> = Vec::new();
        for method in &generic.methods {
            let mut distance = [0; MAX_CHOSEN];
            let applies = method.specializers.iter().enumerate().all(|(argument, class)| {
                let ancestors = &self.classes[key[argument] as usize].ancestors;
                ancestors.iter().position(|a| a == class).map(|d| distance[argument] = d).is_some()
            });
            if applies {
                found.push((distance, method.function));
            }
        }
        if found.is_empty() {
            let mut call = vec![Word::sym(generic.name)];
            call.extend(key[..generic.chosen].iter().map(|&version| Word::sym(self.classes[version as usize].name)));
            let call = self.list(PAIR, &call);
            return self.raise("no-method", call);
        }
        found.sort_by_key(|(distance, _)| *distance);
        let functions: Vec<Word> = found.into_iter().map(|(_, function)| function).collect();
        let list = self.list(PAIR, &functions);
        self.generics[index].cache.insert(key, list);
        Ok(list)
    }

    /// (gen/next next argument ...): call the next method, with the
    /// methods after it as its first argument.
    pub(crate) fn gen_next(&mut self, args: &[Word]) -> Step<()> {
        let next = args.first().copied().unwrap_or(Word::NIL);
        if !self.heap.is(next, PAIR) {
            return self.raise("no-next-method", next);
        }
        let mut call = args.to_vec();
        call[0] = self.heap.get(next, 1);
        self.apply_values(self.heap.get(next, 0), &call)
    }
}
