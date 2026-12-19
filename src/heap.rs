//! The cell heap: fixed two-word cells, one metadata byte each.
//!
//! Fixed-size cells mean a free list with no fragmentation and no compaction.
//! Collection is mark-sweep. It is only ever started by the machine between
//! steps, so nothing here has to worry about references held in Rust locals.

use crate::word::Word;

// Cell kinds (low 4 bits of the metadata byte).
pub const FREE: u8 = 0;
pub const PAIR: u8 = 1; // (first . rest); also one environment link
pub const CLOSURE: u8 = 2; // (lambda-code . env)
pub const CONT: u8 = 3; // (frames . handler); frames = UNBOUND once resumed
pub const EXT: u8 = 4; // second and later cells of a frame
pub const K_IF: u8 = 5; // fields: branches, env
pub const K_SEQ: u8 = 6; // fields: remaining exprs, env
pub const K_LET: u8 = 7; // fields: body, env
pub const K_DEF: u8 = 8; // fields: global
pub const K_ARGS: u8 = 9; // fields: pending exprs, acc, callee, env

const KIND_MASK: u8 = 0x0f;
const PERM: u8 = 0x40; // resolved code: never collected, never traversed
const MARK: u8 = 0x80;

const NONE: u32 = u32::MAX;

pub struct Heap {
    cells: Vec<[Word; 2]>,
    meta: Vec<u8>,
    free_head: u32,
    free_count: usize,
    work: Vec<u32>,
    /// While set, allocations are permanent (used by the resolver for code).
    pub perm: bool,
    pub collections: u64,
}

impl Heap {
    pub fn new(initial_cells: usize) -> Heap {
        let mut h = Heap {
            cells: Vec::new(),
            meta: Vec::new(),
            free_head: NONE,
            free_count: 0,
            work: Vec::new(),
            perm: false,
            collections: 0,
        };
        h.grow(initial_cells);
        h
    }

    pub fn capacity(&self) -> usize {
        self.cells.len()
    }
    pub fn free_count(&self) -> usize {
        self.free_count
    }
    /// Bytes of cell storage (8 per cell plus 1 of metadata).
    pub fn bytes(&self) -> usize {
        self.cells.len() * 9
    }

    pub fn grow(&mut self, n: usize) {
        let start = self.cells.len();
        let end = start + n;
        assert!(end < (1 << 30), "cell heap exceeds 30-bit index space");
        self.cells.reserve_exact(n);
        self.meta.reserve_exact(n);
        self.cells.resize(end, [Word::NIL, Word::NIL]);
        self.meta.resize(end, FREE);
        for i in (start..end).rev() {
            self.cells[i][1] = Word(self.free_head);
            self.free_head = i as u32;
        }
        self.free_count += n;
    }

    /// Never collects. If the free list is empty the heap grows.
    pub fn alloc(&mut self, kind: u8, a: Word, b: Word) -> Word {
        if self.free_head == NONE {
            self.grow((self.cells.len() / 2).max(256));
        }
        let i = self.free_head as usize;
        self.free_head = self.cells[i][1].0;
        self.free_count -= 1;
        self.cells[i] = [a, b];
        self.meta[i] = kind | if self.perm { PERM } else { 0 };
        Word::cell(i as u32)
    }

    /// Return a cell to the free list at once. Only for cells with a single
    /// owner (frames, meta-stack entries, builtin argument lists).
    pub fn free(&mut self, w: Word) {
        let i = w.index();
        debug_assert!(self.meta[i] & KIND_MASK != FREE, "double free");
        debug_assert!(self.meta[i] & PERM == 0, "freeing permanent cell");
        self.meta[i] = FREE;
        self.cells[i] = [Word::NIL, Word(self.free_head)];
        self.free_head = i as u32;
        self.free_count += 1;
    }

    pub fn kind(&self, w: Word) -> u8 {
        self.meta[w.index()] & KIND_MASK
    }
    pub fn is(&self, w: Word, kind: u8) -> bool {
        w.is_cell() && self.kind(w) == kind
    }
    pub fn get(&self, w: Word, field: usize) -> Word {
        self.cells[w.index()][field]
    }
    pub fn set(&mut self, w: Word, field: usize, v: Word) {
        self.cells[w.index()][field] = v;
    }

    pub fn collect(&mut self, roots: impl Iterator<Item = Word>) {
        self.collections += 1;
        for r in roots {
            self.mark(r);
        }
        while let Some(i) = self.work.pop() {
            self.mark(Word::cell(i));
        }
        self.work.shrink_to(64);

        self.free_head = NONE;
        self.free_count = 0;
        for i in (0..self.cells.len()).rev() {
            let m = self.meta[i];
            if m & PERM != 0 {
                continue;
            }
            if m & MARK != 0 {
                self.meta[i] = m & !MARK;
            } else {
                self.meta[i] = FREE;
                self.cells[i] = [Word::NIL, Word(self.free_head)];
                self.free_head = i as u32;
                self.free_count += 1;
            }
        }
    }

    /// Follows the second word in a loop (lists, environments and frame
    /// chains all link through it) and queues the first, so the worklist
    /// stays small for long chains.
    fn mark(&mut self, mut w: Word) {
        while w.is_cell() {
            let i = w.index();
            let m = self.meta[i];
            if m & (MARK | PERM) != 0 {
                return;
            }
            debug_assert!(m & KIND_MASK != FREE, "live reference to a free cell");
            self.meta[i] = m | MARK;
            let first = self.cells[i][0];
            if first.is_cell() {
                self.work.push(first.index() as u32);
            }
            w = self.cells[i][1];
        }
    }
}
