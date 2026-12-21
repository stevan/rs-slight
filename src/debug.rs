//! Source positions and stack traces.
//!
//! Nothing here costs anything while a program runs. A frame already holds
//! the code cell of the expression it is waiting on, because that is how
//! evaluation continues. Code cells are allocated with ever-increasing
//! indices, so three small tables, each sorted by cell index, are enough to
//! turn a cell into "function f, file x, line n":
//!
//!   sources    (first cell, name)       one entry per text evaluated
//!   lines      (first cell, line)       one entry each time the line changes
//!   functions  (first, end, name)       one entry per lambda
//!
//! Lambdas nest, and an inner one is finished (and recorded) before the one
//! around it, so the first range that contains a cell is the innermost.
//!
//! A tail call leaves no frame, so a trace shows the calls that are still
//! waiting for an answer, not every call that was made.

use crate::heap::*;
use crate::machine::Vm;
use crate::resolver::ANONYMOUS;
use crate::word::Word;

/// The file of code that came from data, not from a text.
pub const NO_FILE: u32 = u32::MAX;

/// A trace longer than this is cut, keeping the innermost entries.
const MAX_LINES: usize = 24;

/// What the last sys/edit-source changed, kept so that sys/undo-edit can
/// put it back exactly if the new text then fails to evaluate. There is
/// one at most: the next sys/edit-source replaces it.
pub(crate) struct EditUndo {
    pub(crate) name: u32,
    pub(crate) file: u32,
    /// Where the new text starts in the file, and how long it is.
    pub(crate) top: usize,
    pub(crate) len: usize,
    /// The text it replaced.
    pub(crate) old: String,
    /// Where every definition in the file was.
    pub(crate) spans: Vec<(u32, (u32, u32, u32))>,
    /// The line table as it was. Only what is added afterwards is new.
    pub(crate) lines: Vec<(u32, u32)>,
}

impl Vm {
    pub(crate) fn begin_source(&mut self, name: &str, file: u32) {
        if self.sources.last().is_none_or(|(_, last, f)| last != name || *f != file) {
            self.sources.push((self.heap.perm_mark(), name.to_string(), file));
        }
        self.noted_line = u32::MAX; // line numbers start over
    }

    /// Code allocated from here on is from `line`.
    pub(crate) fn note_line(&mut self, line: u32) {
        if line != self.noted_line {
            self.lines.push((self.heap.perm_mark(), line));
            self.noted_line = line;
        }
    }

    /// "f (file:line)" for a code cell.
    fn describe(&self, code: Word) -> String {
        let cell = code.index() as u32;
        let function = self
            .functions
            .iter()
            .find(|&&(first, end, _)| first <= cell && cell < end)
            .map_or("top level", |&(_, _, name)| {
                if name == ANONYMOUS {
                    "lambda"
                } else {
                    &self.symbols[name as usize]
                }
            });
        let before = |table_cell: u32| table_cell <= cell;
        let source = match self.sources.partition_point(|(c, _, _)| before(*c)) {
            0 => "?",
            i => &self.sources[i - 1].1,
        };
        let line = match self.lines.partition_point(|(c, _)| before(*c)) {
            0 => 0,
            i => self.lines[i - 1].1,
        };
        format!("{function} ({source}:{line})")
    }

    /// One description per waiting frame, innermost first, with runs of
    /// identical entries collapsed. `site` is a call with no frame of its
    /// own (a builtin being applied); `k` and `m` are the frames to walk.
    pub(crate) fn trace_lines(&self, site: Word, k: Word, m: Word) -> Vec<String> {
        let mut entries: Vec<(String, usize)> = Vec::new();
        // The frame that made the failing call is often still waiting on
        // the same line; say it once.
        if site != Word::NIL {
            entries.push((self.describe(site), 0));
        }
        let (mut frame, mut meta) = (k, m);
        let mut above: Option<(String, Word)> = None;
        loop {
            while frame != Word::NIL {
                let kind = self.heap.kind(frame);
                let (cells, env_field) = match kind {
                    K_ARGS => (4, 3),
                    K_DEF | K_AT => (1, 9),
                    _ => (2, 1),
                };
                let code = self.heap.get(frame, 0);
                let mut env = Word::NIL;
                for i in 0..cells {
                    if i == env_field {
                        env = self.heap.get(frame, 0);
                    }
                    frame = self.heap.get(frame, 1);
                }
                if kind == K_DEF || !code.is_cell() {
                    continue;
                }
                let text = self.describe(code);
                if kind == K_AT {
                    // where a builtin failed: often the frame beneath is
                    // waiting on the same line, and is then the same entry
                    entries.push((text, 0));
                    above = None;
                    continue;
                }
                // Two frames at one place with one environment are the same
                // activation (a statement and the call inside it, say), not
                // two calls.
                let same_activation = above.as_ref().is_some_and(|(t, e)| *t == text && *e == env);
                above = Some((text.clone(), env));
                if same_activation {
                    continue;
                }
                match entries.last_mut() {
                    Some((last, count)) if *last == text => *count += 1,
                    _ => entries.push((text, 1)),
                }
            }
            if meta == Word::NIL {
                break;
            }
            // carry on into the segment below
            frame = self.heap.get(self.heap.get(meta, 0), 1);
            meta = self.heap.get(meta, 1);
            above = None;
        }
        let total = entries.len();
        let mut lines: Vec<String> = entries
            .into_iter()
            .take(MAX_LINES)
            .map(|(text, count)| if count > 1 { format!("{text} x{count}") } else { text })
            .collect();
        if total > MAX_LINES {
            lines.push(format!("... {} more", total - MAX_LINES));
        }
        lines
    }

    /// The trace as text to append to an error message.
    pub(crate) fn trace(&self, site: Word, k: Word, m: Word) -> Vec<String> {
        self.trace_lines(site, k, m)
            .into_iter()
            .map(|l| if l.starts_with("...") { format!("\n    {l}") } else { format!("\n    in {l}") })
            .collect()
    }

    /// Charge this step to a function: the one whose code is being
    /// evaluated, or for a value being returned, the one whose frame is
    /// about to receive it.
    pub(crate) fn profile_step(&mut self) {
        let code = if !self.returning_now() && self.current().is_cell() && self.heap.kind(self.current()) == PAIR {
            self.current()
        } else if self.k != Word::NIL && self.heap.kind(self.k) != K_DEF {
            self.heap.get(self.k, 0)
        } else {
            Word::NIL
        };
        let name = if code.is_cell() {
            let cell = code.index() as u32;
            match self.functions.iter().find(|&&(first, end, _)| first <= cell && cell < end) {
                Some(&(_, _, name)) if name != ANONYMOUS => self.symbols[name as usize].clone(),
                Some(_) => "(lambda)".to_string(),
                None => "(top level)".to_string(),
            }
        } else {
            "(other)".to_string()
        };
        *self.profile.as_mut().unwrap().entry(name).or_insert(0) += 1;
    }

    /// The text of a file has had lines put in or taken out after `line`:
    /// move the line numbers recorded for code that came from below there.
    pub(crate) fn shift_lines(&mut self, file: u32, after_line: u32, delta: i64) {
        if delta == 0 {
            return;
        }
        for i in 0..self.sources.len() {
            if self.sources[i].2 != file {
                continue;
            }
            let first = self.sources[i].0;
            let end = self.sources.get(i + 1).map_or(u32::MAX, |next| next.0);
            for entry in self.lines.iter_mut() {
                if entry.0 >= first && entry.0 < end && entry.1 > after_line {
                    entry.1 = (i64::from(entry.1) + delta) as u32;
                }
            }
        }
    }

    /// The bytes a definition occupies in its file: (file, where its comment
    /// block starts, where the form starts, where it ends).
    pub(crate) fn definition_range(&self, name: u32) -> Option<(u32, usize, usize, usize)> {
        let &(file, start, end) = self.defs.get(&name)?;
        let (_, text) = self.files.get(file as usize)?;
        let (start, end) = (start as usize, end as usize);
        let mut top = start;
        // Only a form that starts its line has a comment block above it.
        let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
        if text[line_start..start].trim().is_empty() {
            let mut at = line_start;
            while at > 0 {
                let above = text[..at - 1].rfind('\n').map_or(0, |i| i + 1);
                if !text[above..at - 1].trim_start().starts_with(';') {
                    break;
                }
                at = above;
                top = above;
            }
        }
        Some((file, top, start, end))
    }

    /// Where a global was defined: (file, line, text, comment above it).
    pub(crate) fn definition(&self, name: u32) -> Option<(String, usize, String, Option<String>)> {
        let &(file, start, end) = self.defs.get(&name)?;
        let (file, text) = self.files.get(file as usize)?;
        let (start, end) = (start as usize, end as usize);
        let before = &text[..start];
        let line = before.matches('\n').count() + 1;
        // The documentation is the unbroken run of comment lines directly
        // above. A blank line ends it.
        let mut doc: Vec<&str> = Vec::new();
        for above in before.lines().rev().skip(usize::from(!before.ends_with('\n'))) {
            let trimmed = above.trim_start();
            if !trimmed.starts_with(';') {
                break;
            }
            let body = trimmed.trim_start_matches(';');
            doc.push(body.strip_prefix(' ').unwrap_or(body));
        }
        doc.reverse();
        let doc = (!doc.is_empty()).then(|| doc.join("\n"));
        Some((file.clone(), line, text[start..end].to_string(), doc))
    }

    /// The globals whose source mentions `name`, or any other name for the
    /// same global. It reads text, not code: a word in a definition counts
    /// if it would resolve to the same slot at top level.
    pub(crate) fn users(&self, name: u32) -> Vec<u32> {
        let Some(&slot) = self.global_ids.get(&name) else { return Vec::new() };
        let mut users: Vec<u32> = Vec::new();
        for (&user, &(file, start, end)) in &self.defs {
            // an alias "uses" its target only in the trivial sense
            if self.global_ids.get(&user) == Some(&slot) || self.aliases.contains_key(&user) {
                continue;
            }
            let Some((_, text)) = self.files.get(file as usize) else { continue };
            let body = &text[start as usize..end as usize];
            let mut in_string = false;
            let mut in_comment = false;
            let mut word = String::new();
            let mut found = false;
            for c in body.chars().chain([' ']) {
                if in_comment {
                    in_comment = c != '\n';
                } else if in_string {
                    in_string = c != '"';
                } else if c.is_whitespace() || matches!(c, '(' | ')' | '\'' | '"' | ';') {
                    // a leading colon is a quote: :name is data, not a use
                    let mentions = self
                        .symbol_id(&word)
                        .and_then(|s| self.global_ids.get(&s))
                        .is_some_and(|&s| s == slot);
                    found |= mentions;
                    word.clear();
                    in_string = c == '"';
                    in_comment = c == ';';
                } else {
                    word.push(c);
                }
            }
            if found {
                users.push(user);
            }
        }
        users.sort_by(|a, b| self.symbols[*a as usize].cmp(&self.symbols[*b as usize]));
        users
    }

    /// The usage and description of a builtin, if the name is one.
    pub(crate) fn builtin_doc(&self, name: u32) -> Option<String> {
        let slot = *self.global_ids.get(&name)?;
        let id = self.globals[slot as usize].as_imm(crate::word::SUB_BUILTIN)? as usize;
        let (usage, doc) = match crate::builtins::BUILTINS.get(id) {
            Some(b) => (b.3, b.4),
            None => {
                let host = self.host_fns.get(id - crate::builtins::BUILTINS.len())?;
                (host.3.as_str(), host.4.as_str())
            }
        };
        Some(format!("{usage}\n\n{doc}"))
    }

    /// Bytes held by the debug tables.
    pub fn debug_bytes(&self) -> usize {
        self.lines.len() * 8
            + self.functions.len() * 12
            + self.sources.iter().map(|(_, name, _)| 8 + name.len()).sum::<usize>()
            + self.edit_undo.as_ref().map_or(0, |undo| undo.old.len() + undo.spans.len() * 16 + undo.lines.len() * 8)
    }
}
