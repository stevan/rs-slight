//! The hot path of the process scheduler.
//!
//! lib/Process.slight is still the scheduler: it decides what spawn, join,
//! kill, exit, errors and I/O mean, and it is where a process's parent,
//! joiners and unclaimed children are kept. What lives here is the part
//! that runs for every message: the run queue, the mailboxes, addresses,
//! monitors and timers, and the effects that are performed constantly.
//!
//!   (proc/send to msg)   (proc/recv)   (proc/yield)   (proc/self)
//!   (proc/address)       (proc/read address)
//!   (proc/monitor pid [to])   (proc/demonitor monitor)
//!   (proc/after ms to msg)    (proc/cancel timer)
//!
//! An address is a second inbox, which only the process that made it reads.
//! The value a program holds is an ADDR cell naming a slot in this
//! scheduler's table; the mailbox is in the table. Nothing closes an
//! address: when the collector frees the cell, the machine frees the slot.
//!
//! A monitor asks to be told when a process ends. The Slight loop still
//! decides when that is and with what result, and says so with
//! (sched/kill s pid result); what happens here is only the telling. A
//! monitor names an address by its slot, not by the cell, so it does not
//! keep the address alive.
//!
//! A timer is a sleep in the host's I/O queue and an entry here saying what
//! to send when it is over, and where. (io/poll) asks here about every
//! sleep that ends, and a timer's is dealt with before the Slight loop sees
//! it.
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

/// The smallest share of steps a process can be given. Stopping one costs a
/// step, and so does each scheduler run inside another; a share must leave
/// room to get something done.
const LEAST_SHARE: u64 = 16;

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
    /// Which address this is, of all this scheduler has made. A slot is
    /// used again; a monitor remembers this to know it is the same one.
    made: u32,
}

const NOBODY: u32 = u32::MAX;

/// Where a monitor tells: a process, or an address by slot and `made`.
#[derive(Clone, Copy)]
enum Told {
    Pid(u32),
    Addr { slot: u32, made: u32 },
}

/// Monitor numbers stay small integers, and 0 is never one.
const MONITOR_MASK: u32 = (1 << 30) - 1;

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
    /// How many steps a process may take before others have a turn; or None,
    /// when it runs until it performs an effect.
    pub(crate) share: Option<u64>,
    /// The step at which the current process began its share.
    began: u64,
    /// Which scheduler this is, of all the machine has made.
    pub(crate) serial: u32,
    addrs: Vec<Option<Addr>>,
    free_addrs: Vec<u32>,
    addrs_made: u32,
    /// monitor → (the process watched, where to tell, whether it is joining:
    /// see sched_joined)
    monitors: HashMap<u32, (u32, Told, bool)>,
    /// process → the monitors watching it, some of which may be gone
    watched: HashMap<u32, Vec<u32>>,
    last_monitor: u32,
    /// sleep ticket → (where to send, what to send)
    timers: HashMap<u32, (Told, Word)>,
    /// process → the timers that will send to it or to an address of its,
    /// some of which may be gone
    timed: HashMap<u32, Vec<u32>>,
}

impl Sched {
    /// The step at which the running process has had its share.
    pub(crate) fn share_ends(&self) -> Option<u64> {
        self.share.map(|share| self.began + share + 1)
    }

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
        let timed = self.timers.values().map(|(_, message)| *message);
        queued.chain(parked).chain(addressed).chain(timed)
    }

    /// Before a collection: an address whose owner has ended holds nothing,
    /// and a monitor or a timer that has nobody left to tell is forgotten.
    /// Gives the tickets of the timers forgotten, for the machine to cancel.
    pub(crate) fn prune(&mut self) -> Vec<u32> {
        for addr in self.addrs.iter_mut().flatten() {
            if addr.owner != NOBODY && !self.procs.contains_key(&addr.owner) {
                addr.end();
            }
        }
        let mut dead = Vec::new();
        if self.monitors.is_empty() && self.watched.is_empty() && self.timers.is_empty() && self.timed.is_empty() {
            return dead;
        }
        let (procs, addrs) = (&self.procs, &self.addrs);
        let there = |told: &Told| match *told {
            Told::Pid(pid) => procs.contains_key(&pid),
            Told::Addr { slot, made } => {
                matches!(addrs.get(slot as usize), Some(Some(a)) if a.made == made && a.owner != NOBODY)
            }
        };
        self.monitors.retain(|_, (_, told, _)| there(told));
        self.timers.retain(|ticket, (told, _)| {
            let keep = there(told);
            if !keep {
                dead.push(*ticket);
            }
            keep
        });
        let (monitors, timers) = (&self.monitors, &self.timers);
        self.watched.retain(|_, ids| {
            ids.retain(|id| monitors.contains_key(id));
            !ids.is_empty()
        });
        self.timed.retain(|_, tickets| {
            tickets.retain(|ticket| timers.contains_key(ticket));
            !tickets.is_empty()
        });
        dead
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
        self.live(heap.get(a, 0).0)
    }

    /// The address in a slot, if its owner is still alive.
    fn live(&mut self, slot: u32) -> Option<&mut Addr> {
        let addr = self.addrs.get_mut(slot as usize)?.as_mut()?;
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
        } else if heap.is(to, ADDR) && heap.get(to, 1).0 == self.serial {
            self.deliver_at(heap.get(to, 0).0, message);
        }
    }

    /// The same, to the address in a slot.
    #[cold]
    fn deliver_at(&mut self, slot: u32, message: Word) {
        if let Some(addr) = self.live(slot) {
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

    /// Give a notice to whoever a monitor tells, if they are still there.
    fn tell(&mut self, told: Told, notice: Word) {
        match told {
            Told::Pid(pid) => {
                if let Some(target) = self.procs.get_mut(&pid) {
                    let waiting = std::mem::replace(&mut target.receiver, Word::NIL);
                    if waiting == Word::NIL {
                        target.mailbox.get_or_insert_with(Default::default).push_back(notice);
                    } else {
                        self.queue.push_back((pid, Entry::Resume { k: waiting, value: notice, owned: true }));
                    }
                }
            }
            Told::Addr { slot, made } => {
                if self.live(slot).is_some_and(|addr| addr.made == made) {
                    self.deliver_at(slot, notice);
                }
            }
        }
    }

    /// Where a monitor or a timer may tell: a live process, or a live
    /// address. Also gives the process that will read it.
    fn told(&mut self, heap: &Heap, to: Word) -> Option<(Told, u32)> {
        if to.is_int() {
            let pid = to.as_int() as u32;
            self.procs.contains_key(&pid).then_some((Told::Pid(pid), pid))
        } else {
            let slot = heap.get(to, 0).0;
            self.addr(heap, to).map(|addr| (Told::Addr { slot, made: addr.made }, addr.owner))
        }
    }

    /// Remember that `told` wants to hear of the end of `pid`. Gives the
    /// monitor's number.
    fn watch(&mut self, pid: u32, told: Told, joining: bool) -> u32 {
        loop {
            self.last_monitor = (self.last_monitor + 1) & MONITOR_MASK;
            if self.last_monitor != 0 && !self.monitors.contains_key(&self.last_monitor) {
                break;
            }
        }
        self.monitors.insert(self.last_monitor, (pid, told, joining));
        self.watched.entry(pid).or_default().push(self.last_monitor);
        self.last_monitor
    }

    /// Forget a monitor. Its number stays in the list of the process it
    /// watched, unless it is the newest there, until that list is pruned.
    fn unwatch(&mut self, monitor: u32) -> bool {
        let Some((pid, _, _)) = self.monitors.remove(&monitor) else {
            return false;
        };
        if let Some(ids) = self.watched.get_mut(&pid) {
            if ids.last() == Some(&monitor) {
                ids.pop();
                if ids.is_empty() {
                    self.watched.remove(&pid);
                }
            }
        }
        true
    }
}

impl Vm {
    fn sched(&mut self, s: Word) -> Step<&mut Sched> {
        match s.as_imm(SUB_SCHED).and_then(|i| self.scheds.get(i as usize)) {
            Some(Some(_)) => Ok(self.scheds[s.as_imm(SUB_SCHED).unwrap() as usize].as_mut().unwrap()),
            _ => self.raise("not-a-scheduler", s),
        }
    }

    /// Which scheduler a value is, for the I/O queue to know its tickets by.
    pub(crate) fn sched_serial_of(&mut self, s: Word) -> Step<u32> {
        Ok(self.sched(s)?.serial)
    }

    fn pid(&mut self, w: Word) -> Step<u32> {
        if w.is_int() && w.as_int() >= 0 {
            Ok(w.as_int() as u32)
        } else {
            self.raise("not-a-pid", w)
        }
    }

    /// How many monitors are waiting to tell, over every scheduler.
    pub fn monitors(&self) -> usize {
        self.scheds.iter().flatten().map(|s| s.monitors.len()).sum()
    }

    /// (sched/new share): `share` is a number of steps, or () for none.
    pub(crate) fn sched_new(&mut self, share: Word) -> Step<Word> {
        let share = if share == Word::NIL {
            None
        } else if share.is_int() && share.as_int() > 0 {
            Some((share.as_int() as u64).max(LEAST_SHARE))
        } else {
            return self.raise("not-a-share", share);
        };
        let slot = match self.scheds.iter().position(Option::is_none) {
            Some(i) => i,
            None => {
                self.scheds.push(None);
                self.scheds.len() - 1
            }
        };
        self.sched_serial += 1;
        self.scheds[slot] = Some(Sched { until_poll: POLL_EVERY, share, serial: self.sched_serial, ..Sched::default() });
        Ok(Word::imm(SUB_SCHED, slot as u32))
    }

    /// (sched/free s)
    pub(crate) fn sched_free(&mut self, s: Word) -> Step<Word> {
        self.sched(s)?;
        let slot = s.as_imm(SUB_SCHED).unwrap() as usize;
        self.cancel_timers(Some(slot));
        // and nothing will poll for what its loop was waiting for
        let serial = self.scheds[slot].as_ref().map_or(0, |sched| sched.serial);
        self.io.forget(serial);
        self.scheds[slot] = None;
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

    /// (sched/kill s pid result): forget a process, and tell its monitors
    /// (exit pid result). Anything of its still in the queue is skipped
    /// when its turn comes.
    pub(crate) fn sched_kill(&mut self, s: Word, pid: Word, result: Word) -> Step<Word> {
        let number = self.pid(pid)?;
        let sched = self.sched(s)?;
        let was_alive = sched.procs.remove(&number).is_some();
        // nothing is to be sent to it later
        let timed = sched.timed.remove(&number).unwrap_or_default();
        let cancelled: Vec<u32> = timed.into_iter().filter(|ticket| sched.timers.remove(ticket).is_some()).collect();
        for ticket in cancelled {
            self.io.cancel(ticket);
        }
        let sched = self.sched(s)?;
        if let Some(ids) = sched.watched.remove(&number) {
            let told: Vec<Told> = ids.iter().filter_map(|id| sched.monitors.remove(id)).map(|(_, told, _)| told).collect();
            let index = s.as_imm(SUB_SCHED).unwrap() as usize;
            for told in told {
                let notice = self.exit_notice(pid, result);
                self.scheds[index].as_mut().unwrap().tell(told, notice);
            }
        }
        Ok(Word::bool(was_alive))
    }

    /// (exit pid result)
    fn exit_notice(&mut self, pid: Word, result: Word) -> Word {
        self.list(PAIR, &[Word::sym(self.special.exit), pid, result])
    }

    /// (sched/joined? s pid): whether a monitor set by proc/join-race and
    /// its kind is watching a process. Such a monitor is a joiner: the error
    /// of a process that fails goes to it, so the process need not print it.
    pub(crate) fn sched_joined(&mut self, s: Word, pid: Word) -> Step<Word> {
        let pid = self.pid(pid)?;
        let sched = self.sched(s)?;
        let joined = sched.watched.get(&pid).is_some_and(|ids| {
            ids.iter().any(|id| sched.monitors.get(id).is_some_and(|(_, _, joining)| *joining))
        });
        Ok(Word::bool(joined))
    }

    /// (sched/timers s): how many timers are waiting to send. Those with
    /// nobody left to tell are dropped first, so that they do not keep a
    /// program waiting.
    pub(crate) fn sched_timers(&mut self, s: Word) -> Step<Word> {
        let dead = self.sched(s)?.prune();
        let waiting = self.sched(s)?.timers.len();
        for ticket in dead {
            self.io.cancel(ticket);
        }
        Ok(Word::int(waiting as i32).unwrap())
    }

    /// A sleep is over. If it was a timer's, send what the timer was set to
    /// send and say so.
    pub(crate) fn fire_timer(&mut self, ticket: u32) -> bool {
        for sched in self.scheds.iter_mut().flatten() {
            if let Some((told, message)) = sched.timers.remove(&ticket) {
                sched.tell(told, message);
                return true;
            }
        }
        false
    }

    /// Schedulers are going: nothing is to wait for their timers.
    pub(crate) fn cancel_timers(&mut self, slot: Option<usize>) {
        let tickets: Vec<u32> = self
            .scheds
            .iter()
            .enumerate()
            .filter(|(i, _)| slot.is_none_or(|slot| slot == *i))
            .filter_map(|(_, sched)| sched.as_ref())
            .flat_map(|sched| sched.timers.keys().copied())
            .collect();
        for ticket in tickets {
            self.io.cancel(ticket);
        }
    }

    /// (sched/run s): run processes until one performs an effect this file
    /// does not handle. Gives (pid effect k); or () when nothing is left to
    /// run; or the symbol `poll` when it is time to look at I/O.
    ///
    /// Called with `self.k` the continuation of whoever asked, which is
    /// where the answer goes, however many processes run in between.
    pub(crate) fn sched_run(&mut self, s: Word) -> Step<()> {
        let serial = self.sched(s)?.serial;
        let io_pending = self.io.pending_for(serial) > 0;
        let (steps, mut next_tick) = (self.steps, self.next_tick);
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
            if sched.share.is_some() {
                // A process that goes on by itself, as after (proc/self),
                // goes on with the share it had. One that got a new one
                // each time could keep the others out for ever.
                if sched.current != pid {
                    sched.began = steps;
                }
                next_tick = next_tick.min(sched.share_ends().unwrap());
            }
            sched.current = pid;
            self.next_tick = next_tick;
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
                        let handler = self.heap.get(k, 1);
                        self.heap.free(k);
                        self.reattach_segments(handler);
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

    /// The i-th item of an effect, if it has one. An effect is whatever a
    /// process chose to perform: nothing says it is a list of the right
    /// length, or a list at all.
    fn item(&self, mut list: Word, i: usize) -> Option<Word> {
        for _ in 0..i {
            if !self.heap.is(list, PAIR) {
                return None;
            }
            list = self.heap.get(list, 1);
        }
        self.heap.is(list, PAIR).then(|| self.heap.get(list, 0))
    }

    /// The effect was a mistake of the process that performed it. Hand the
    /// Slight loop (pid error k), as if the process had raised the error:
    /// it ends, and nothing else does.
    fn sched_fail(&mut self, pid: u32, kind: &str, irritant: Word, k: Word) -> Step<()> {
        let crate::machine::Fault::Raise(error) = self.fail(kind, irritant) else { unreachable!() };
        let event = self.list(PAIR, &[Word::int(pid as i32).unwrap(), error, k]);
        self.ret(event);
        Ok(())
    }

    /// Stop the running process where it is, about to be given `value`, and
    /// put it at the back of the queue. The next one runs. With no process
    /// running, just carry on with the value.
    ///
    /// This is what (proc/yield) does, except that nothing is performed: a
    /// process inside handlers of its own stops too, and they see nothing.
    pub(crate) fn preempt(&mut self, value: Word) -> Step<()> {
        match self.nearest_scheduler() {
            Some(cell) => self.preempt_under(cell, value),
            None => {
                self.ret(value);
                Ok(())
            }
        }
    }

    /// The same, for the process of the scheduler in this cell of m.
    pub(crate) fn preempt_under(&mut self, cell: Word, value: Word) -> Step<()> {
        let (s, k) = self.detach_process(cell);
        let sched = self.sched(s)?;
        sched.queue.push_back((sched.current, Entry::Resume { k, value, owned: true }));
        // its next turn is a new share, even if nobody else wants one
        sched.current = NOBODY;
        // Look at I/O now, if there is any. Processes that have to be
        // stopped take long turns, and a timer or a key should not wait for
        // POLL_EVERY of them.
        sched.until_poll = 1;
        self.sched_run(s)
    }

    /// (sched/pid? value): whether a value could be a pid.
    pub(crate) fn sched_is_pid(&self, value: Word) -> Word {
        Word::bool(value.is_int() && value.as_int() >= 0)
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
            let Some(me) = sched.procs.get_mut(&pid) else {
                // the scheduler called as a function, with no process running
                return self.raise("no-process", Word::int(pid as i32).unwrap());
            };
            match me.mailbox.as_mut().and_then(|m| m.pop_front()) {
                Some(message) => sched.queue.push_back(back(k, message)),
                None => me.receiver = k,
            }
        } else if head == Some(sp.proc_address) {
            let sched = self.sched(s)?;
            let serial = sched.serial;
            sched.addrs_made = sched.addrs_made.wrapping_add(1);
            let addr = Some(Addr { owner: pid, receiver: Word::NIL, mailbox: None, made: sched.addrs_made });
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
            let Some(from) = self.item(payload, 1) else {
                return self.sched_fail(pid, "bad-effect", payload, k);
            };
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
                // not an address of this process: an error in it
                None => return self.sched_fail(pid, "not-an-address", from, k),
            }
        } else if head == Some(sp.proc_monitor) {
            // (proc/monitor pid) or (proc/monitor pid to)
            let Some(watched) = self.item(payload, 1) else {
                return self.sched_fail(pid, "bad-effect", payload, k);
            };
            let to = self.item(payload, 2).unwrap_or(Word::int(pid as i32).unwrap());
            // a third item, #true, is set by the join-several functions
            let joining = self.item(payload, 3) == Some(Word::TRUE);
            let bad = if !watched.is_int() || watched.as_int() < 0 {
                Some(watched)
            } else if !to.is_int() && !self.heap.is(to, ADDR) {
                Some(to)
            } else {
                None
            };
            if let Some(bad) = bad {
                return self.sched_fail(pid, "not-a-pid", bad, k);
            }
            let index = s.as_imm(SUB_SCHED).unwrap() as usize;
            let sched = self.scheds[index].as_mut().unwrap();
            let told = sched.told(&self.heap, to);
            let alive = sched.procs.contains_key(&(watched.as_int() as u32));
            let monitor = match told {
                Some((told, _)) if alive => sched.watch(watched.as_int() as u32, told, joining),
                Some((told, _)) => {
                    // it has ended already, and its result is not ours to know
                    let reason = self.fail("no-process", watched);
                    let crate::machine::Fault::Raise(reason) = reason else { unreachable!() };
                    let result = self.list(PAIR, &[Word::sym(sp.error), reason]);
                    let notice = self.exit_notice(watched, result);
                    self.scheds[index].as_mut().unwrap().tell(told, notice);
                    0
                }
                None => 0,
            };
            self.sched(s)?.queue.push_front(back(k, Word::int(monitor as i32).unwrap()));
        } else if head == Some(sp.proc_demonitor) {
            let monitor = self.item(payload, 1).unwrap_or(Word::NIL);
            let sched = self.sched(s)?;
            let was = monitor.is_int() && monitor.as_int() > 0 && sched.unwatch(monitor.as_int() as u32);
            sched.queue.push_front(back(k, Word::bool(was)));
        } else if head == Some(sp.proc_after) {
            // (proc/after ms to message). What is wrong with it is given
            // back as an error for the caller to raise, not raised here.
            let (Some(ms), Some(to), Some(message)) = (self.item(payload, 1), self.item(payload, 2), self.item(payload, 3))
            else {
                return self.sched_fail(pid, "bad-effect", payload, k);
            };
            let length = self.num_of(ms);
            let answer = if !to.is_int() && !self.heap.is(to, ADDR) {
                let crate::machine::Fault::Raise(error) = self.fail("not-a-pid", to) else { unreachable!() };
                error
            } else if let Some(length) = length {
                let index = s.as_imm(SUB_SCHED).unwrap() as usize;
                match self.scheds[index].as_mut().unwrap().told(&self.heap, to) {
                    // nobody will ever read it: no timer
                    None => Word::int(0).unwrap(),
                    Some((told, reader)) => {
                        let length = crate::io::duration_ms(length);
                        let serial = self.scheds[index].as_ref().unwrap().serial;
                        let ticket = self.io.submit_for(serial, crate::io::Request::Sleep(length));
                        let sched = self.scheds[index].as_mut().unwrap();
                        sched.timers.insert(ticket, (told, message));
                        sched.timed.entry(reader).or_default().push(ticket);
                        Word::int(ticket as i32).unwrap()
                    }
                }
            } else {
                let crate::machine::Fault::Raise(error) = self.fail("not-a-number", ms) else { unreachable!() };
                error
            };
            self.sched(s)?.queue.push_front(back(k, answer));
        } else if head == Some(sp.proc_cancel) {
            let timer = self.item(payload, 1).unwrap_or(Word::NIL);
            let sched = self.sched(s)?;
            let ticket = if timer.is_int() && timer.as_int() > 0 { timer.as_int() as u32 } else { 0 };
            let reader = match sched.timers.remove(&ticket) {
                Some((Told::Pid(pid), _)) => Some(pid),
                Some((Told::Addr { slot, .. }, _)) => Some(sched.live(slot).map_or(NOBODY, |addr| addr.owner)),
                None => None,
            };
            if let Some(reader) = reader {
                if let Some(tickets) = sched.timed.get_mut(&reader) {
                    if tickets.last() == Some(&ticket) {
                        tickets.pop();
                        if tickets.is_empty() {
                            sched.timed.remove(&reader);
                        }
                    }
                }
                self.io.cancel(ticket);
            }
            self.sched(s)?.queue.push_front(back(k, Word::bool(reader.is_some())));
        } else if head == Some(sp.proc_send) {
            // (proc/send to message)
            let (Some(to), Some(message)) = (self.item(payload, 1), self.item(payload, 2)) else {
                return self.sched_fail(pid, "bad-effect", payload, k);
            };
            if !to.is_int() && !self.heap.is(to, ADDR) {
                // not ours to judge: the Slight loop sees it as an error
                return self.sched_fail(pid, "not-a-pid", to, k);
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
