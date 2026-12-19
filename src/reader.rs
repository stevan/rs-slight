//! Text to data. Reads one form at a time so the caller can run each form
//! before the next is read; the machine never holds unrooted source data.

use crate::heap::PAIR;
use crate::machine::Vm;
use crate::word::Word;

pub struct Reader<'a> {
    src: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(src: &'a str) -> Reader<'a> {
        Reader { src: src.as_bytes(), pos: 0 }
    }

    fn skip_space(&mut self) {
        while self.pos < self.src.len() {
            match self.src[self.pos] {
                b';' => {
                    while self.pos < self.src.len() && self.src[self.pos] != b'\n' {
                        self.pos += 1;
                    }
                }
                c if c.is_ascii_whitespace() => self.pos += 1,
                _ => break,
            }
        }
    }

    /// The next form, or `None` at end of input.
    pub fn next(&mut self, vm: &mut Vm) -> Result<Option<Word>, String> {
        self.skip_space();
        if self.pos >= self.src.len() {
            return Ok(None);
        }
        self.form(vm).map(Some)
    }

    fn form(&mut self, vm: &mut Vm) -> Result<Word, String> {
        self.skip_space();
        let Some(&c) = self.src.get(self.pos) else {
            return Err("unexpected end of input".into());
        };
        match c {
            b'(' => {
                self.pos += 1;
                let mut items = Vec::new();
                loop {
                    self.skip_space();
                    match self.src.get(self.pos) {
                        None => return Err("unclosed '('".into()),
                        Some(b')') => {
                            self.pos += 1;
                            break;
                        }
                        Some(_) => items.push(self.form(vm)?),
                    }
                }
                Ok(vm.list(PAIR, &items))
            }
            b')' => Err(format!("unexpected ')' at byte {}", self.pos)),
            b'\'' => {
                self.pos += 1;
                let quoted = self.form(vm)?;
                let quote = Word::sym(vm.special.quote);
                Ok(vm.list(PAIR, &[quote, quoted]))
            }
            _ => self.atom(vm),
        }
    }

    fn atom(&mut self, vm: &mut Vm) -> Result<Word, String> {
        let start = self.pos;
        while self.pos < self.src.len() {
            let c = self.src[self.pos];
            if c.is_ascii_whitespace() || matches!(c, b'(' | b')' | b';' | b'\'') {
                break;
            }
            self.pos += 1;
        }
        let text = std::str::from_utf8(&self.src[start..self.pos]).map_err(|e| e.to_string())?;
        match text {
            "#t" | "#true" => return Ok(Word::TRUE),
            "#f" | "#false" => return Ok(Word::FALSE),
            _ => {}
        }
        let digits = text.strip_prefix('-').unwrap_or(text);
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            let n: i32 = text.parse().map_err(|_| format!("integer out of range: {text}"))?;
            return Word::int(n).ok_or_else(|| format!("integer out of range: {text}"));
        }
        Ok(Word::sym(vm.intern(text)))
    }
}
