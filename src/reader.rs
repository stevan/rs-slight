//! Text to data. Reads one form at a time so the caller can run each form
//! before the next is read; the machine never holds unrooted source data.

use crate::heap::PAIR;
use crate::machine::Vm;
use crate::word::Word;

/// What the reader is in the middle of: a list, with the line it began on
/// and its items so far, or a ' waiting for the form it quotes.
enum Open {
    List(u32, Vec<Word>),
    Quote(u32),
}

pub struct Reader<'a> {
    src: &'a [u8],
    pos: usize,
    // line number of `counted`, kept so each lookup only scans forward
    counted: usize,
    line: u32,
    /// How many ' the form being read is inside.
    quoted: u32,
}

impl<'a> Reader<'a> {
    pub fn new(src: &'a str) -> Reader<'a> {
        Reader { src: src.as_bytes(), pos: 0, counted: 0, line: 1, quoted: 0 }
    }

    fn line_here(&mut self) -> u32 {
        self.line += self.src[self.counted..self.pos].iter().filter(|&&b| b == b'\n').count() as u32;
        self.counted = self.pos;
        self.line
    }

    /// Build a list and remember the line it started on, for the resolver.
    fn located(&mut self, vm: &mut Vm, line: u32, items: &[Word]) -> Word {
        let list = vm.list(PAIR, items);
        if list != Word::NIL {
            vm.datum_lines.insert(list.index() as u32, line);
        }
        list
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

    /// Count lines from `line`, for text that is part of a larger file.
    pub fn from_line(mut self, line: u32) -> Self {
        self.line = line;
        self
    }

    /// Where reading has got to, in bytes.
    pub fn offset(&self) -> usize {
        self.pos
    }

    /// Skip to where the next form begins, and say where that is.
    pub fn next_start(&mut self) -> usize {
        self.skip_space();
        self.pos
    }

    /// The next form, or `None` at end of input.
    pub fn next(&mut self, vm: &mut Vm) -> Result<Option<Word>, String> {
        self.skip_space();
        if self.pos >= self.src.len() {
            return Ok(None);
        }
        self.form(vm).map(Some)
    }

    /// One form. Lists inside lists are kept in `open`, innermost last,
    /// and not in calls of this function, so that text nested a hundred
    /// thousand deep is read, or refused, and does not run off the end of
    /// the stack of the machine this runs on.
    fn form(&mut self, vm: &mut Vm) -> Result<Word, String> {
        let mut open: Vec<Open> = Vec::new();
        let read = self.form_in(vm, &mut open);
        // an error may have left quotes open
        self.quoted -= open.iter().filter(|o| matches!(o, Open::Quote(_))).count() as u32;
        read
    }

    fn form_in(&mut self, vm: &mut Vm, open: &mut Vec<Open>) -> Result<Word, String> {
        loop {
            self.skip_space();
            let Some(&c) = self.src.get(self.pos) else {
                return Err(match open.last() {
                    Some(Open::List(..)) => "unclosed '('".into(),
                    _ => "unexpected end of input".into(),
                });
            };
            let line = self.line_here();
            let mut value = match c {
                b'(' => {
                    self.pos += 1;
                    open.push(Open::List(line, Vec::new()));
                    continue;
                }
                b')' => match open.pop() {
                    Some(Open::List(line, items)) => {
                        self.pos += 1;
                        self.located(vm, line, &items)
                    }
                    other => {
                        open.extend(other);
                        return Err(format!("unexpected ')' at byte {}", self.pos));
                    }
                },
                b'\'' => {
                    self.pos += 1;
                    self.quoted += 1;
                    open.push(Open::Quote(line));
                    continue;
                }
                b'"' => self.string(vm)?,
                b':' => {
                    // :name is shorthand for 'name. Inside a ' it is quoted
                    // already, and is the symbol: '(:fg :red) is (fg red),
                    // not a list of two (quote ...) forms.
                    self.pos += 1;
                    let name = self.atom(vm)?;
                    if self.quoted > 0 {
                        name
                    } else {
                        let quote = Word::sym(vm.special.quote);
                        self.located(vm, line, &[quote, name])
                    }
                }
                _ => self.atom(vm)?,
            };
            // A value is complete. It is the form asked for, or an item of
            // the list it is in, or what a quote was waiting for, which
            // completes a value in its turn.
            loop {
                match open.last_mut() {
                    None => return Ok(value),
                    Some(Open::List(_, items)) => {
                        items.push(value);
                        break;
                    }
                    Some(Open::Quote(line)) => {
                        let line = *line;
                        open.pop();
                        self.quoted -= 1;
                        let quote = Word::sym(vm.special.quote);
                        value = self.located(vm, line, &[quote, value]);
                    }
                }
            }
        }
    }

    fn string(&mut self, vm: &mut Vm) -> Result<Word, String> {
        self.pos += 1;
        let mut bytes = Vec::new();
        loop {
            let Some(&c) = self.src.get(self.pos) else {
                return Err("unterminated string".into());
            };
            self.pos += 1;
            match c {
                b'"' => break,
                b'\\' => {
                    let Some(&e) = self.src.get(self.pos) else {
                        return Err("unterminated string".into());
                    };
                    self.pos += 1;
                    bytes.push(match e {
                        b'n' => b'\n',
                        b't' => b'\t',
                        b'r' => b'\r',
                        b'e' => 0x1b,
                        other => other,
                    });
                }
                c => bytes.push(c),
            }
        }
        let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
        Ok(vm.heap.alloc_str(&text))
    }

    fn atom(&mut self, vm: &mut Vm) -> Result<Word, String> {
        let start = self.pos;
        while self.pos < self.src.len() {
            let c = self.src[self.pos];
            if c.is_ascii_whitespace() || matches!(c, b'(' | b')' | b';' | b'\'' | b'"') {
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
        if text.is_empty() {
            return Err(format!("expected a name at byte {start}"));
        }
        // -?digits[.digits]
        let digits = text.strip_prefix('-').unwrap_or(text);
        let (whole, fraction) = digits.split_once('.').unwrap_or((digits, "0"));
        let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if all_digits(whole) && all_digits(fraction) {
            let n: f64 = text.parse().map_err(|_| format!("bad number: {text}"))?;
            return Ok(vm.number(n));
        }
        Ok(Word::sym(vm.intern(text)))
    }
}
