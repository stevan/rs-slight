//! slight: a small Lisp built around first-class one-shot continuations.
//!
//! Layers, bottom up:
//!   word      tagged 32-bit values
//!   heap      fixed-size cells, free list, mark-sweep
//!   reader    text -> data
//!   resolver  data -> code (names become positions, forms become opcodes)
//!   machine   the evaluator: two states, five frame kinds, segmented stack
//!   builtins  primitives, including handle / perform / resume
//!   debug     source positions and stack traces
//!   io        the host's completion queue: timers and file work
//!   sched     the run queue, mailboxes and hot effects of the scheduler
//!   records   classes, records and generic functions

pub mod builtins;
pub mod debug;
pub mod heap;
pub mod io;
pub mod machine;
pub mod printer;
pub mod reader;
pub mod records;
pub mod resolver;
pub mod sched;
pub mod word;

pub use machine::Vm;
pub use word::Word;
