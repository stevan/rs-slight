//! A value is one tagged 32-bit word.
//!
//!   ...............................1   small integer (31 bits, signed)
//!   ..............................00   reference to a heap cell (index << 2)
//!   pppppppppppppppppppppppppp ssss 10   immediate: 4-bit subtag, 26-bit payload

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Word(pub u32);

pub const SUB_NIL: u32 = 0;
pub const SUB_FALSE: u32 = 1;
pub const SUB_TRUE: u32 = 2;
pub const SUB_SYM: u32 = 3;
pub const SUB_BUILTIN: u32 = 4;
// The next three only ever appear inside resolved code.
pub const SUB_VAR: u32 = 5; // local variable: skip N environment cells
pub const SUB_GLOBAL: u32 = 6; // index into the global table
pub const SUB_OP: u32 = 7; // special-form opcode
pub const SUB_UNBOUND: u32 = 8; // internal marker, never a user value
pub const SUB_SCHED: u32 = 9; // a process scheduler: callable, as a handler
pub const SUB_GENERIC: u32 = 10; // a generic function: callable; chooses a method
pub const SUB_CLASS: u32 = 11; // a version of a class: callable; makes a record

impl Word {
    pub const NIL: Word = Word::imm(SUB_NIL, 0);
    pub const FALSE: Word = Word::imm(SUB_FALSE, 0);
    pub const TRUE: Word = Word::imm(SUB_TRUE, 0);
    pub const UNBOUND: Word = Word::imm(SUB_UNBOUND, 0);

    pub const INT_MIN: i32 = -(1 << 30);
    pub const INT_MAX: i32 = (1 << 30) - 1;

    pub const fn imm(sub: u32, payload: u32) -> Word {
        Word((payload << 6) | (sub << 2) | 0b10)
    }

    pub fn int(i: i32) -> Option<Word> {
        if (Word::INT_MIN..=Word::INT_MAX).contains(&i) {
            Some(Word(((i as u32) << 1) | 1))
        } else {
            None
        }
    }
    pub fn is_int(self) -> bool {
        self.0 & 1 == 1
    }
    pub fn as_int(self) -> i32 {
        (self.0 as i32) >> 1
    }

    pub fn cell(index: u32) -> Word {
        Word(index << 2)
    }
    pub fn is_cell(self) -> bool {
        self.0 & 0b11 == 0
    }
    pub fn index(self) -> usize {
        (self.0 >> 2) as usize
    }

    /// The payload, if this is an immediate with the given subtag.
    pub fn as_imm(self, sub: u32) -> Option<u32> {
        if self.0 & 0b11 == 0b10 && (self.0 >> 2) & 0xf == sub {
            Some(self.0 >> 6)
        } else {
            None
        }
    }

    pub fn sym(id: u32) -> Word {
        Word::imm(SUB_SYM, id)
    }
    pub fn builtin(id: u32) -> Word {
        Word::imm(SUB_BUILTIN, id)
    }
    pub fn var(depth: u32) -> Word {
        Word::imm(SUB_VAR, depth)
    }
    pub fn global(id: u32) -> Word {
        Word::imm(SUB_GLOBAL, id)
    }
    pub fn op(id: u32) -> Word {
        Word::imm(SUB_OP, id)
    }
    pub fn bool(b: bool) -> Word {
        if b {
            Word::TRUE
        } else {
            Word::FALSE
        }
    }
    /// Only `#f` and `()` are false.
    pub fn truthy(self) -> bool {
        self != Word::FALSE && self != Word::NIL
    }
}
