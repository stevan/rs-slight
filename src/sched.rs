//! The hot path of the process scheduler.
//!
//! lib/Process.slight is still the scheduler: it decides what spawn, join,
//! kill, exit, errors and I/O mean, and it is where a process's parent,
//! joiners and unclaimed children are kept. What lives here is the part
//! that runs for every message: the run queue, the mailboxes, and the four
//! effects that are performed constantly.
//!
//!   (proc/send to msg)   (proc/recv)   (proc/yield)   (proc/self)
//!   (proc/address)       (proc/read address)
//!
//! An address is a second inbox, which only the process that made it reads.
//! The value a program holds is an ADDR cell naming a slot in this
//! scheduler's table; the mailbox is in the table. Nothing closes an
//! address: when the collector frees the cell, the machine frees the slot.
//!
//! A scheduler value is callable, and is installed as the handler of every
//! process it runs. When a process performs one of the effects above, the
//! handler updates the queue and mailboxes and resumes the next runnable
//! process directly; no Slight code runs. Any other effect is handed back
//! to the Slight loop as (pid effect k), the value of its (sched/run s)
//! call, exactly as if a handler written in Slight had returned it.
//!
//! Unlike everything else in the language, this state is mutable. It is
//! held outside the heap and is invisible to programs except through the
//! sched/ builtins; the collector treats what it holds as roots.

use std::collections::{HashMap, VecDeque};

use crate::heap::*;
use crate::machine::{Step, Vm};
use crate::word::*;

/// While I/O is outstanding, control goes back to the Slight loop this
/// often (counted in process switches) so that it can poll.
const POLL_EVERY: u32 = 64;

enum Entry {
    /// A new process: call the thunk.
    Start(Word),
    /// A parked one: resume continuation `k` with `value`. `owned` means no
    /// Slight code has ever seen `k`, so its cell can be freed on resume.
    Resume { k: Word, value: Word, owned: bool },
}

/// Kept small, since there is one per live process: most processes have
/// an empty mailbox most of the time, so the queue is only made on demand.
struct Proc {
    // Boxed on purpose: an inline VecDeque is 32 bytes in every process,
    // and this is 8.
    #[allow(clippy::box_collection)]
    mailbox: Option<Box<VecDeque<Word>>>,
    /// The continuation, while the process is waiting in (recv); else ().
    receiver: Word,
}

/// An inbox of its owner's making. `owner` is NOBODY once that process has
/// ended; what is sent to it then is dropped.
struct Addr {
    owner: u32,
    /// The owner's continuation, while it waits in (proc/read); else ().
    receiver: Word,
    #[allow(clippy::box_collection)]
    mailbox: Option<Box<VecDeque<Word>>>,
}

const NOBODY: u32 = u32::MAX;

impl Addr {
    fn end(&mut self) {
        self.owner = NOBODY;
        self.receiver = Word::NIL;
        self.mailbox = None;
    }
}

impl Default for Proc {
    fn default() -> Self {
        Proc { mailbox: None, receiver: Word::NIL }
    }
}

#[derive(Default)]
pub struct Sched {
    queue: VecDeque<(u32, Entry)>,
    procs: HashMap<u32, Proc>,
    current: u32,
    until_poll: u32,
    /// Which scheduler this is, of all the machine has made.
    pub(crate) serial: u32,
    addrs: Vec<Option<Addr>>,
    free_addrs: Vec<u32>,
}

impl Sched {
    /// Everything the collector must keep alive.
    pub(crate) fn roots(&self) -> impl Iterator<Item = Word> + '_ {
        let queued = self.queue.iter().flat_map(|(_, entry)| match entry {
            Entry::Start(thunk) => [*thunk, Word::NIL],
            Entry::Resume { k, value, .. } => [*k, *value],
        });
        let parked = self
            .procs
            .values()
            .flat_map(|p| p.mailbox.iter().flat_map(|m| m.iter().copied()).chain([p.receiver]));
        let addressed = self
            .addrs
            .iter()
            .flatten()
            .flat_map(|a| a.mailbox.iter().flat_map(|m| m.iter().copied()).chain([a.receiver]));
        queued.chain(parked).chain(addressed)
    }

    /// Before a collection: an address whose owner has ended holds nothing.
    pub(crate) fn prune(&mut self) {
        for addr in self.addrs.iter_mut().flatten() {
            if addr.owner != NOBODY && !self.procs.contains_key(&addr.owner) {
                addr.end();
            }
        }
    }

    /// After a collection: nothing refers to the address in this slot.
    pub(crate) fn close(&mut self, slot: u32) {
        if let Some(entry) = self.addrs.get_mut(slot as usize) {
            if entry.take().is_some() {
                self.free_addrs.push(slot);
            }
        }
    }

    /// The live address a value names here.
    #[cold]
    fn addr(&mut self, heap: &Heap, a: Word) -> Option<&mut Addr> {
        if !heap.is(a, ADDR) || heap.get(a, 1).0 != self.serial {
            return None;
        }
        let addr = self.addrs.get_mut(heap.get(a, 0).0 as usize)?.as_mut()?;
        if addr.owner == NOBODY {
            return None;
        }
        if !self.procs.contains_key(&addr.owner) {
            addr.end();
            return None;
        }
        Some(addr)
    }

    /// Put a message in the inbox of a pid or an address, or hand it to
    /// whoever waits there. What is sent to nobody is dropped.
    #[inline]
    fn deliver(&mut self, heap: &Heap, to: Word, message: Word) {
        if to.is_int() {
            if let Some(target) = self.procs.get_mut(&(to.as_int() as u32)) {
                let waiting = std::mem::replace(&mut target.receiver, Word::NIL);
                if waiting == Word::NIL {
                    target.mailbox.get_or_insert_with(Default::default).push_back(message);
                } else {
                    // it is waiting in recv: hand the message straight over
                    let entry = Entry::Resume { k: waiting, value: message, owned: true };
                    self.queue.push_back((to.as_int() as u32, entry));
                }
            }
        } else if let Some(addr) = self.addr(heap, to) {
            let waiting = std::mem::replace(&mut addr.receiver, Word::NIL);
            if waiting == Word::NIL {
                addr.mailbox.get_or_insert_with(Default::default).push_back(message);
            } else {
                let owner = addr.owner;
                let entry = Entry::Resume { k: waiting, value: message, owned: true };
                self.queue.push_back((owner, entry));
            }
        }
    }
}

impl Vm {
    fn sched(&mut self, s: Word) -> Step<&mut Sched> {
        match s.as_imm(SUB_SCHED).and_then(|i| self.scheds.get(i as usize)) {
            Some(Some(_)) => Ok(self.scheds[s.as_imm(SUB_SCHED).unwrap() as usize].as_mut().unwrap()),
            _ => self.raise("not-a-scheduler", s),
        }
    }

    fn pid(&mut self, w: Word) -> Step<u32> {
        if w.is_int() && w.as_int() >= 0 {
            Ok(w.as_int() as u32)
        } else {
            self.raise("not-a-pid", w)
        }
    }

    /// (sched/new)
    pub(crate) fn sched_new(&mut self) -> Word {
        let slot = match self.scheds.iter().position(Option::is_none) {
            Some(i) => i,
            None => {
                self.scheds.push(None);
                self.scheds.len() - 1
            }
        };
        self.sched_serial += 1;
        self.scheds[slot] = Some(Sched { until_poll: POLL_EVERY, serial: self.sched_serial, ..Sched::default() });
        Word::imm(SUB_SCHED, slot as u32)
    }

    /// (sched/free s)
    pub(crate) fn sched_free(&mut self, s: Word) -> Step<Word> {
        self.sched(s)?;
        self.scheds[s.as_imm(SUB_SCHED).unwrap() as usize] = None;
        Ok(Word::NIL)
    }

    /// (sched/spawn s pid thunk): a new process, at the back of the queue.
    pub(crate) fn sched_spawn(&mut self, s: Word, pid: Word, thunk: Word) -> Step<Word> {
        let pid = self.pid(pid)?;
        let sched = self.sched(s)?;
        sched.procs.insert(pid, Proc::default());
        sched.queue.push_back((pid, Entry::Start(thunk)));
        Ok(Word::NIL)
    }

    /// (sched/wake s pid k value) puts a parked process at the back of the
    /// queue; (sched/resume s pid k value) at the front, so it goes next.
    pub(crate) fn sched_enqueue(&mut self, s: Word, pid: Word, k: Word, value: Word, front: bool) -> Step<Word> {
        let pid = self.pid(pid)?;
        if !self.heap.is(k, CONT) {
            return self.raise("not-a-continuation", k);
        }
        let sched = self.sched(s)?;
        let entry = (pid, Entry::Resume { k, value, owned: false });
        if front {
            sched.queue.push_front(entry);
        } else {
            sched.queue.push_back(entry);
        }
        Ok(Word::NIL)
    }

    /// (sched/kill s pid): forget a process. Anything of its still in the
    /// queue is skipped when its turn comes.
    pub(crate) fn sched_kill(&mut self, s: Word, pid: Word) -> Step<Word> {
        let pid = self.pid(pid)?;
        let was_alive = self.sched(s)?.procs.remove(&pid).is_some();
        Ok(Word::bool(was_alive))
    }

    /// (sched/send s to message): what (proc/send to message) does, from
    /// nobody. Timers send with it.
    pub(crate) fn sched_send(&mut self, s: Word, to: Word, message: Word) -> Step<Word> {
        if !to.is_int() && !self.heap.is(to, ADDR) {
            return self.raise("not-a-pid", to);
        }
        self.sched(s)?;
        let index = s.as_imm(SUB_SCHED).unwrap() as usize;
        self.scheds[index].as_mut().unwrap().deliver(&self.heap, to, message);
        Ok(message)
    }

    /// (sched/owner s to): the pid of the live process that reads what is
    /// sent to a pid or an address, or () if there is none.
    pub(crate) fn sched_owner(&mut self, s: Word, to: Word) -> Step<Word> {
        self.sched(s)?;
        let index = s.as_imm(SUB_SCHED).unwrap() as usize;
        let sched = self.scheds[index].as_mut().unwrap();
        let owner = if to.is_int() {
            Some(to.as_int() as u32).filter(|pid| sched.procs.contains_key(pid))
        } else {
            sched.addr(&self.heap, to).map(|addr| addr.owner)
        };
        Ok(owner.and_then(|pid| Word::int(pid as i32)).unwrap_or(Word::NIL))
    }

    /// (sched/run s): run processes until one performs an effect this file
    /// does not handle. Gives (pid effect k); or () when nothing is left to
    /// run; or the symbol `poll` when it is time to look at I/O.
    ///
    /// Called with `self.k` the continuation of whoever asked, which is
    /// where the answer goes, however many processes run in between.
    pub(crate) fn sched_run(&mut self, s: Word) -> Step<()> {
        let io_pending = self.io.pending() > 0;
        loop {
            let sched = self.sched(s)?;
            if io_pending {
                sched.until_poll -= 1;
                if sched.until_poll == 0 {
                    sched.until_poll = POLL_EVERY;
                    self.ret(Word::sym(self.special.poll));
                    return Ok(());
                }
            }
            let Some((pid, entry)) = sched.queue.pop_front() else {
                self.ret(Word::NIL);
                return Ok(());
            };
            if !sched.procs.contains_key(&pid) {
                continue; // killed while it waited its turn
            }
            sched.current = pid;
            // As `handle` and `resume` do: the process runs in a segment of
            // its own, with this scheduler as its handler.
            let below = self.cons(s, self.k);
            self.m = self.cons(below, self.m);
            match entry {
                Entry::Start(thunk) => {
                    self.k = Word::NIL;
                    return self.apply_values(thunk, &[]);
                }
                Entry::Resume { k, value, owned } => {
                    let frames = self.heap.get(k, 0);
                    if frames == Word::UNBOUND {
                        // undo the segment, then complain
                        let entry = self.heap.get(self.m, 0);
                        let rest = self.heap.get(self.m, 1);
                        self.heap.free(entry);
                        self.heap.free(self.m);
                        self.m = rest;
                        return self.raise("dead-continuation", k);
                    }
                    if owned {
                        self.heap.free(k);
                    } else {
                        self.heap.set(k, 0, Word::UNBOUND);
                    }
                    self.k = frames;
                    self.ret(value);
                    return Ok(());
                }
            }
        }
    }

    /// The scheduler as a handler: called by `perform` with the effect and
    /// the performing process's continuation.
    pub(crate) fn sched_dispatch(&mut self, s: Word, payload: Word, k: Word) -> Step<()> {
        let sp = self.special;
        let head = if self.heap.is(payload, PAIR) { self.heap.get(payload, 0).as_imm(SUB_SYM) } else { None };
        let pid = self.sched(s)?.current;
        let back = |k: Word, value: Word| (pid, Entry::Resume { k, value, owned: true });

        if head == Some(sp.proc_self) {
            let sched = self.sched(s)?;
            sched.queue.push_front(back(k, Word::int(pid as i32).unwrap()));
        } else if head == Some(sp.proc_yield) {
            self.sched(s)?.queue.push_back(back(k, Word::NIL));
        } else if head == Some(sp.proc_recv) {
            let sched = self.sched(s)?;
            let me = sched.procs.get_mut(&pid).expect("the running process is alive");
            match me.mailbox.as_mut().and_then(|m| m.pop_front()) {
                Some(message) => sched.queue.push_back(back(k, message)),
                None => me.receiver = k,
            }
        } else if head == Some(sp.proc_address) {
            let sched = self.sched(s)?;
            let serial = sched.serial;
            let addr = Some(Addr { owner: pid, receiver: Word::NIL, mailbox: None });
            let slot = match sched.free_addrs.pop() {
                Some(slot) => {
                    sched.addrs[slot as usize] = addr;
                    slot
                }
                None => {
                    sched.addrs.push(addr);
                    sched.addrs.len() as u32 - 1
                }
            };
            let cell = self.heap.alloc(ADDR, Word(slot), Word(serial));
            self.sched(s)?.queue.push_front(back(k, cell));
        } else if head == Some(sp.proc_read) {
            // (proc/read address)
            let from = self.nth(payload, 1);
            let index = s.as_imm(SUB_SCHED).unwrap() as usize;
            let sched = self.scheds[index].as_mut().unwrap();
            let taken = match sched.addr(&self.heap, from) {
                Some(addr) if addr.owner == pid => match addr.mailbox.as_mut().and_then(|m| m.pop_front()) {
                    Some(message) => Some(Some(message)),
                    None => {
                        addr.receiver = k;
                        Some(None)
                    }
                },
                _ => None,
            };
            match taken {
                Some(Some(message)) => sched.queue.push_back(back(k, message)),
                Some(None) => {}
                None => {
                    // not an address of this process: an error in it
                    let error = self.fail("not-an-address", from);
                    let crate::machine::Fault::Raise(error) = error else { unreachable!() };
                    let event = self.list(PAIR, &[Word::int(pid as i32).unwrap(), error, k]);
                    self.ret(event);
                    return Ok(());
                }
            }
        } else if head == Some(sp.proc_send) {
            // (proc/send to message)
            let rest = self.heap.get(payload, 1);
            let to = self.heap.get(rest, 0);
            let message = self.nth(rest, 1);
            if !to.is_int() && !self.heap.is(to, ADDR) {
                // not ours to judge: the Slight loop sees it as an error
                let error = self.fail("not-a-pid", to);
                let crate::machine::Fault::Raise(error) = error else { unreachable!() };
                let event = self.list(PAIR, &[Word::int(pid as i32).unwrap(), error, k]);
                self.ret(event);
                return Ok(());
            }
            self.sched(s)?;
            let index = s.as_imm(SUB_SCHED).unwrap() as usize;
            let sched = self.scheds[index].as_mut().unwrap();
            sched.queue.push_back(back(k, message));
            // Sending to a process that is gone is not an error.
            sched.deliver(&self.heap, to, message);
        } else {
            // Everything else is the Slight loop's business.
            let event = self.list(PAIR, &[Word::int(pid as i32).unwrap(), payload, k]);
            self.ret(event);
            return Ok(());
        }
        self.sched_run(s)
    }
}
