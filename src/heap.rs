//! The cell heap: fixed two-word cells, one metadata byte each.
//!
//! Fixed-size cells mean a free list with no fragmentation and no compaction.
//! Collection is mark-sweep. It is only ever started by the machine between
//! steps, so nothing here has to worry about references held in Rust locals.
//!
//! Strings are the one variable-size value. Their bytes live in a separate
//! arena; a STR cell holds (offset . length) and is the sole owner of its
//! bytes. Each arena entry is a 4-byte owner index followed by the UTF-8
//! text, so the collector can slide live entries down and fix up the one
//! cell that points at each.

use crate::word::Word;

// Cell kinds (low 4 bits of the metadata byte).
pub const FREE: u8 = 0;
pub const PAIR: u8 = 1; // (first . rest); also one environment link
pub const CLOSURE: u8 = 2; // (lambda-code . env)
pub const CONT: u8 = 3; // (frames . handler); frames = UNBOUND once resumed. The second is an EXT
                         // (handler . segments) for one of several segments: see Vm::detach_process
pub const EXT: u8 = 4; // second and later cells of a frame
pub const K_IF: u8 = 5; // fields: branches, env
pub const K_SEQ: u8 = 6; // fields: remaining exprs, env
pub const K_LET: u8 = 7; // fields: body, env
pub const K_DEF: u8 = 8; // fields: global
pub const K_ARGS: u8 = 9; // fields: pending exprs, acc, callee, env
pub const FLOAT: u8 = 10; // the two halves of an f64; not references
pub const STR: u8 = 11; // (arena offset . byte length); not references
pub const K_AT: u8 = 13; // fields: position. Marks where a builtin failed; passes a value through
pub const DICT: u8 = 12; // (value-or-UNBOUND . kids); kids is () or an EXT (zero . one)
pub const ADDR: u8 = 14; // (slot . scheduler serial): an inbox in a scheduler's table; not references
pub const RECORD: u8 = 15; // (class version, a small integer . the values of its slots, a list)

const KIND_MASK: u8 = 0x0f;
const PERM: u8 = 0x40; // resolved code: never collected, never traversed
const MARK: u8 = 0x80;

const NONE: u32 = u32::MAX;

/// Permanent cells are handed out from blocks appended to the heap, so code
/// gets ever-increasing indices in the order it is allocated. The debug
/// tables rely on that to describe code by index ranges.
const PERM_BLOCK: usize = 256;

pub struct Heap {
    cells: Vec<[Word; 2]>,
    meta: Vec<u8>,
    free_head: u32,
    free_count: usize,
    /// Cells added since the last collection because the free list ran out
    /// in the middle of a step.
    overdraft: usize,
    /// A collection is owed at the next step although cells are not short:
    /// the free list ran out, or a burst of text was allocated.
    due: bool,
    work: Vec<u32>,
    text: Vec<u8>,
    text_live: usize,
    text_new: usize,
    perm_next: usize,
    perm_end: usize,
    perm_cells: usize,
    /// Where each block of permanent cells starts, in order. The sweep
    /// steps over them.
    perm_blocks: Vec<usize>,
    /// While set, allocations are permanent (used by the resolver for code).
    pub perm: bool,
    pub collections: u64,
    /// Time spent collecting, and the most cells ever found live.
    pub collect_time: std::time::Duration,
    pub peak_live: usize,
    pub cells_marked: u64,
    /// The ADDR cells the last collection freed, as (slot, scheduler
    /// serial), for the machine to close.
    pub dead_addrs: Vec<(u32, u32)>,
}

impl Heap {
    pub fn new(initial_cells: usize) -> Heap {
        let mut h = Heap {
            cells: Vec::new(),
            meta: Vec::new(),
            free_head: NONE,
            free_count: 0,
            overdraft: 0,
            due: false,
            work: Vec::new(),
            text: Vec::new(),
            text_live: 0,
            text_new: 0,
            perm_next: 0,
            perm_end: 0,
            perm_cells: 0,
            perm_blocks: Vec::new(),
            perm: false,
            collections: 0,
            collect_time: std::time::Duration::ZERO,
            peak_live: 0,
            cells_marked: 0,
            dead_addrs: Vec::new(),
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
    /// Cells added since the last collection because the free list ran out
    /// mid-step.
    pub fn overdraft(&self) -> usize {
        self.overdraft
    }
    /// Cells available to the collector: everything but code.
    pub fn dynamic_capacity(&self) -> usize {
        self.cells.len() - self.perm_cells
    }
    /// Every permanent cell allocated from now on has at least this index.
    pub fn perm_mark(&self) -> u32 {
        self.perm_next as u32
    }
    /// Bytes of cell storage (8 per cell plus 1 of metadata) and text.
    pub fn bytes(&self) -> usize {
        self.cells.len() * 9 + self.text.len()
    }
    pub fn text_bytes(&self) -> usize {
        self.text.len()
    }

    /// True when it is worth collecting even though cells are not short:
    /// the free list ran out in the middle of a step and the heap grew to
    /// let it finish, or more text has been allocated since the last
    /// collection than was live then (and at least 64 KB).
    pub fn collection_due(&self) -> bool {
        self.due
    }

    /// Whether a string of this many bytes can be allocated. The arena is
    /// addressed with 32 bits.
    pub fn text_fits(&self, bytes: usize) -> bool {
        self.text.len().saturating_add(4).saturating_add(bytes) < u32::MAX as usize
    }

    pub fn alloc_str(&mut self, s: &str) -> Word {
        let offset = self.text.len();
        assert!(offset + 4 + s.len() < u32::MAX as usize, "text arena exceeds 4 GB");
        let cell = self.alloc(STR, Word(offset as u32), Word(s.len() as u32));
        self.text.extend_from_slice(&(cell.index() as u32).to_le_bytes());
        self.text.extend_from_slice(s.as_bytes());
        self.text_new += 4 + s.len();
        if self.text_new > self.text_live.max(64 * 1024) {
            self.due = true;
        }
        cell
    }

    pub fn str(&self, w: Word) -> &str {
        let [offset, len] = self.cells[w.index()];
        let start = offset.0 as usize + 4;
        std::str::from_utf8(&self.text[start..start + len.0 as usize]).expect("text arena holds UTF-8")
    }

    pub fn alloc_float(&mut self, f: f64) -> Word {
        let bits = f.to_bits();
        self.alloc(FLOAT, Word(bits as u32), Word((bits >> 32) as u32))
    }

    pub fn float(&self, w: Word) -> f64 {
        let [lo, hi] = self.cells[w.index()];
        f64::from_bits(lo.0 as u64 | (hi.0 as u64) << 32)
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

    /// Never collects. If the free list is empty the heap grows by what the
    /// step turns out to need, not by a share of its size: 256 cells, then
    /// as many again as it has already added, so a step that needs n more
    /// cells adds fewer than 2n + 256. The machine sees the overdraft at the
    /// next step and collects. Growing by a share of the heap here, with no
    /// collection to follow, let a program with a few hundred live cells
    /// reach hundreds of megabytes.
    pub fn alloc(&mut self, kind: u8, a: Word, b: Word) -> Word {
        if self.perm {
            if self.perm_next == self.perm_end {
                let start = self.cells.len();
                let end = start + PERM_BLOCK;
                assert!(end < (1 << 30), "cell heap exceeds 30-bit index space");
                self.cells.reserve_exact(PERM_BLOCK);
                self.meta.reserve_exact(PERM_BLOCK);
                self.cells.resize(end, [Word::NIL, Word::NIL]);
                self.meta.resize(end, PERM | FREE);
                self.perm_cells += PERM_BLOCK;
                self.perm_blocks.push(start);
                self.perm_next = start;
                self.perm_end = end;
            }
            let i = self.perm_next;
            self.perm_next += 1;
            self.cells[i] = [a, b];
            self.meta[i] = kind | PERM;
            return Word::cell(i as u32);
        }
        if self.free_head == NONE {
            let n = self.overdraft.max(256);
            self.grow(n);
            self.overdraft += n;
            self.due = true;
        }
        let i = self.free_head as usize;
        self.free_head = self.cells[i][1].0;
        self.free_count -= 1;
        self.cells[i] = [a, b];
        self.meta[i] = kind;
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
    /// True for a cell of code, which is never collected.
    pub fn is_perm(&self, w: Word) -> bool {
        w.is_cell() && self.meta[w.index()] & PERM != 0
    }
    pub fn get(&self, w: Word, field: usize) -> Word {
        self.cells[w.index()][field]
    }
    pub fn set(&mut self, w: Word, field: usize, v: Word) {
        self.cells[w.index()][field] = v;
    }

    pub fn collect(&mut self, roots: impl Iterator<Item = Word>) {
        self.collections += 1;
        let started = std::time::Instant::now();
        for r in roots {
            self.mark(r);
        }
        while let Some(i) = self.work.pop() {
            self.mark(Word::cell(i));
        }
        self.work.shrink_to(64);
        self.compact_text();

        self.free_head = NONE;
        self.free_count = 0;
        self.overdraft = 0;
        self.due = false;
        // Highest cell first, so that the free list hands out low cells
        // first. Code is never freed, so its blocks are stepped over whole:
        // a sweep costs by the cells that can be collected, not by how much
        // has been loaded.
        let mut i = self.cells.len();
        let mut blocks = self.perm_blocks.len();
        while i > 0 {
            if blocks > 0 && self.perm_blocks[blocks - 1] + PERM_BLOCK == i {
                blocks -= 1;
                i = self.perm_blocks[blocks];
                continue;
            }
            i -= 1;
            let m = self.meta[i];
            debug_assert!(m & PERM == 0, "a permanent cell outside its blocks");
            if m & MARK != 0 {
                self.meta[i] = m & !MARK;
            } else {
                if m & KIND_MASK == ADDR {
                    self.dead_addrs.push((self.cells[i][0].0, self.cells[i][1].0));
                }
                self.meta[i] = FREE;
                self.cells[i] = [Word::NIL, Word(self.free_head)];
                self.free_head = i as u32;
                self.free_count += 1;
            }
        }
        let live = self.cells.len() - self.perm_cells - self.free_count;
        self.peak_live = self.peak_live.max(live);
        self.cells_marked += live as u64;
        self.collect_time += started.elapsed();
    }

    /// Slide live strings to the front of the arena. Runs after marking and
    /// before the sweep, while dead STR cells still hold their lengths.
    fn compact_text(&mut self) {
        let (mut from, mut to) = (0, 0);
        while from < self.text.len() {
            let owner = u32::from_le_bytes(self.text[from..from + 4].try_into().unwrap()) as usize;
            let size = 4 + self.cells[owner][1].0 as usize;
            if self.meta[owner] & (MARK | PERM) != 0 {
                if from != to {
                    self.text.copy_within(from..from + size, to);
                    self.cells[owner][0] = Word(to as u32);
                }
                to += size;
            }
            from += size;
        }
        self.text.truncate(to);
        if self.text.capacity() > to * 2 + 4096 {
            self.text.shrink_to(to + to / 2);
        }
        self.text_live = to;
        self.text_new = 0;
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
            if matches!(m & KIND_MASK, FLOAT | STR | ADDR) {
                return; // leaves: their words are raw bits
            }
            let first = self.cells[i][0];
            if first.is_cell() {
                self.work.push(first.index() as u32);
            }
            w = self.cells[i][1];
        }
    }
}
