//! The host side of I/O: a completion queue.
//!
//! The interpreter never waits inside an operation. It submits a request
//! and gets a ticket at once; later it polls and is handed tickets that
//! have finished, with their results. The scheduler (lib/Process.slight)
//! parks the requesting process against its ticket in between.
//!
//!   timers       kept in a heap here and fired by `poll`; no thread
//!   file work    done on a small pool of worker threads, started on first
//!                use, because a file read cannot be polled for readiness
//!
//! Workers deal only in plain Rust data. Results are turned into heap
//! values by the interpreter thread when it polls, so the heap needs no
//! locking.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};
use std::io::BufRead;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_WORKERS: usize = 4;
const TICKET_MASK: u32 = (1 << 30) - 1; // tickets stay small integers

pub enum Request {
    Sleep(Duration),
    Slurp(String),
    Spew(String, String),
    ReadLine,
}

pub enum Done {
    Unit,
    Text(String),
    /// End of input.
    Nothing,
}

type Completion = (u32, Result<Done, String>);
type Job = (u32, Request);

pub struct Io {
    next: u32,
    /// Tickets submitted and neither finished nor cancelled.
    live: HashSet<u32>,
    timers: BinaryHeap<Reverse<(Instant, u32)>>,
    done_tx: Sender<Completion>,
    done_rx: Receiver<Completion>,
    jobs: Option<Sender<Job>>,
    job_rx: Option<Arc<Mutex<Receiver<Job>>>>,
    workers: usize,
    working: usize,
}

impl Default for Io {
    fn default() -> Self {
        Io::new()
    }
}

impl Io {
    pub fn new() -> Io {
        let (done_tx, done_rx) = mpsc::channel();
        Io {
            next: 0,
            live: HashSet::new(),
            timers: BinaryHeap::new(),
            done_tx,
            done_rx,
            jobs: None,
            job_rx: None,
            workers: 0,
            working: 0,
        }
    }

    pub fn pending(&self) -> usize {
        self.live.len()
    }

    pub fn submit(&mut self, request: Request) -> u32 {
        loop {
            self.next = (self.next + 1) & TICKET_MASK;
            if self.next != 0 && !self.live.contains(&self.next) {
                break;
            }
        }
        let ticket = self.next;
        self.live.insert(ticket);
        match request {
            Request::Sleep(length) => self.timers.push(Reverse((Instant::now() + length, ticket))),
            work => {
                self.working += 1;
                self.ensure_worker();
                self.jobs.as_ref().unwrap().send((ticket, work)).expect("a worker is listening");
            }
        }
        ticket
    }

    /// Forget a ticket: its result, if one ever arrives, is discarded.
    pub fn cancel(&mut self, ticket: u32) {
        self.live.remove(&ticket);
    }

    /// The next finished ticket. `timeout` of `None` waits for as long as
    /// anything is pending; `Some(0)` does not wait at all.
    pub fn poll(&mut self, timeout: Option<Duration>) -> Option<Completion> {
        let give_up = timeout.map(|t| Instant::now() + t);
        loop {
            // A timer that is due?
            let mut next_timer = None;
            while let Some(&Reverse((at, ticket))) = self.timers.peek() {
                if !self.live.contains(&ticket) {
                    self.timers.pop(); // cancelled
                } else if at <= Instant::now() {
                    self.timers.pop();
                    self.live.remove(&ticket);
                    return Some((ticket, Ok(Done::Unit)));
                } else {
                    next_timer = Some(at);
                    break;
                }
            }
            // Work that has finished?
            if let Ok(completion) = self.done_rx.try_recv() {
                if let Some(c) = self.accept(completion) {
                    return Some(c);
                }
                continue;
            }
            if self.live.is_empty() {
                return None;
            }
            // Wait for whichever comes first: a worker, a timer, the caller's limit.
            let until = match (next_timer, give_up) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            let arrived = match until {
                None => self.done_rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(at) => {
                    let wait = at.saturating_duration_since(Instant::now());
                    if wait.is_zero() && give_up.is_some_and(|g| g <= Instant::now()) {
                        return None;
                    }
                    self.done_rx.recv_timeout(wait)
                }
            };
            match arrived {
                Ok(completion) => {
                    if let Some(c) = self.accept(completion) {
                        return Some(c);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    if give_up.is_some_and(|g| g <= Instant::now()) && next_timer.is_none_or(|t| t > Instant::now())
                    {
                        return None;
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
    }

    fn accept(&mut self, completion: Completion) -> Option<Completion> {
        self.working -= 1;
        self.live.remove(&completion.0).then_some(completion)
    }

    fn ensure_worker(&mut self) {
        if self.jobs.is_none() {
            let (tx, rx) = mpsc::channel();
            self.jobs = Some(tx);
            self.job_rx = Some(Arc::new(Mutex::new(rx)));
        }
        if self.workers >= MAX_WORKERS || self.working <= self.workers {
            return;
        }
        self.workers += 1;
        let jobs = Arc::clone(self.job_rx.as_ref().unwrap());
        let done = self.done_tx.clone();
        std::thread::Builder::new()
            .name("slight-io".into())
            .stack_size(128 * 1024)
            .spawn(move || loop {
                let job = jobs.lock().unwrap().recv();
                let Ok((ticket, request)) = job else { return };
                if done.send((ticket, perform(request))).is_err() {
                    return;
                }
            })
            .expect("can start an I/O thread");
    }
}

fn perform(request: Request) -> Result<Done, String> {
    match request {
        Request::Sleep(length) => {
            std::thread::sleep(length);
            Ok(Done::Unit)
        }
        Request::Slurp(path) => std::fs::read_to_string(&path).map(Done::Text).map_err(|e| format!("{path}: {e}")),
        Request::Spew(path, data) => std::fs::write(&path, data).map(|_| Done::Unit).map_err(|e| format!("{path}: {e}")),
        Request::ReadLine => {
            let mut line = String::new();
            match std::io::stdin().lock().read_line(&mut line) {
                Ok(0) => Ok(Done::Nothing),
                Ok(_) => {
                    let trimmed = line.trim_end_matches(['\n', '\r']).len();
                    line.truncate(trimmed);
                    Ok(Done::Text(line))
                }
                Err(e) => Err(e.to_string()),
            }
        }
    }
}

/// "Sat, 19 Dec 2026 12:00:00 GMT" for a count of seconds since 1970.
pub fn utc_string(secs: u64) -> String {
    let days = secs / 86400;
    let (h, m, s) = ((secs % 86400) / 3600, (secs % 3600) / 60, secs % 60);
    // Civil date from a day count (Howard Hinnant's algorithm).
    let z = days as i64 + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!(
        "{}, {:02} {} {} {:02}:{:02}:{:02} GMT",
        DAYS[(days % 7) as usize],
        day,
        MONTHS[(month - 1) as usize],
        year,
        h,
        m,
        s
    )
}
