//! Widgets drawn by Ratatui into the same buffer the program draws on.
//!
//!   (tty/widget col row width height description)
//!
//! renders into that rectangle and gives back the rectangle left inside the
//! widget's border, as (col row width height), so the program can go on to
//! draw there by hand. Nothing reaches the screen until (tty/flush), so
//! widgets and hand-drawn cells share a frame.
//!
//! A description is data: a kind followed by options.
//!
//!   (block (title "Files") (border-type rounded))
//!   (list (items ("a" "b" "c")) (selected 1) (block (title "Pick one")))
//!   (gauge (ratio 0.4) (label "40%"))
//!
//! A widget is described afresh each frame. The program keeps the state
//! (which row is selected, how far a paragraph is scrolled) and passes it in.

use ratatui_core::buffer::Buffer;
use ratatui_core::layout::{Alignment, Constraint, Rect};
use ratatui_core::style::{Modifier, Style};
use ratatui_core::text::Text;
use ratatui_core::widgets::{StatefulWidget, Widget};
use ratatui_widgets::block::{Block, Padding};
use ratatui_widgets::borders::{BorderType, Borders};
use ratatui_widgets::gauge::Gauge;
use ratatui_widgets::list::{List, ListState};
use ratatui_widgets::paragraph::{Paragraph, Wrap};
use ratatui_widgets::sparkline::Sparkline;
use ratatui_widgets::table::{Row, Table, TableState};
use ratatui_widgets::tabs::Tabs;

use slight::machine::Step;
use slight::{Vm, Word};

use crate::tty::{coordinate, style, with};

/// The options of one description, checked off as they are read so that a
/// misspelt one is an error and not silently ignored.
struct Options {
    kind: String,
    entries: Vec<(String, Vec<Word>, bool)>,
}

impl Options {
    fn parse(vm: &mut Vm, description: Word) -> Step<Options> {
        let bad = |vm: &mut Vm| vm.fail("bad-widget", description);
        let Some(items) = vm.as_list(description) else { return Err(bad(vm)) };
        let Some(kind) = items.first().and_then(|w| vm.as_sym(*w)).map(String::from) else {
            return Err(bad(vm));
        };
        let mut entries = Vec::new();
        for item in &items[1..] {
            let parts = vm.as_list(*item).unwrap_or_default();
            match parts.first().and_then(|w| vm.as_sym(*w)) {
                Some(name) => entries.push((name.to_string(), parts[1..].to_vec(), false)),
                None => return Err(vm.fail("bad-widget-option", *item)),
            }
        }
        Ok(Options { kind, entries })
    }

    /// The values given for an option, if it is present.
    fn take(&mut self, name: &str) -> Option<Vec<Word>> {
        let entry = self.entries.iter_mut().find(|(n, _, used)| n == name && !used)?;
        entry.2 = true;
        Some(entry.1.clone())
    }

    /// An option that takes exactly one value.
    fn one(&mut self, vm: &mut Vm, name: &str) -> Step<Option<Word>> {
        match self.take(name).as_deref() {
            None => Ok(None),
            Some([value]) => Ok(Some(*value)),
            Some(_) => {
                let name = vm.make_sym(name);
                Err(vm.fail("widget-option-takes-one-value", name))
            }
        }
    }

    fn text(&mut self, vm: &mut Vm, name: &str) -> Step<Option<String>> {
        Ok(self.one(vm, name)?.map(|w| vm.display(w)))
    }

    fn number(&mut self, vm: &mut Vm, name: &str) -> Step<Option<f64>> {
        match self.one(vm, name)? {
            None => Ok(None),
            Some(w) => match vm.as_num(w) {
                Some(n) => Ok(Some(n)),
                None => Err(vm.fail("widget-option-wants-a-number", w)),
            },
        }
    }

    /// A row index, or nothing when the option is absent or ().
    fn index(&mut self, vm: &mut Vm, name: &str) -> Step<Option<usize>> {
        match self.one(vm, name)? {
            None | Some(Word::NIL) => Ok(None),
            Some(w) => match vm.as_num(w) {
                Some(n) if n >= 0.0 => Ok(Some(n as usize)),
                _ => Err(vm.fail("widget-option-wants-an-index", w)),
            },
        }
    }

    fn style(&mut self, vm: &mut Vm, name: &str) -> Step<Option<Style>> {
        match self.one(vm, name)? {
            None => Ok(None),
            Some(w) => style(vm, w).map(Some),
        }
    }

    /// A list of things, each shown as text.
    fn texts(&mut self, vm: &mut Vm, name: &str) -> Step<Option<Vec<String>>> {
        match self.one(vm, name)? {
            None => Ok(None),
            Some(w) => match vm.as_list(w) {
                Some(items) => Ok(Some(items.iter().map(|i| vm.display(*i)).collect())),
                None => Err(vm.fail("widget-option-wants-a-list", w)),
            },
        }
    }

    /// The surrounding block, if a (block ...) option was given.
    fn block(&mut self, vm: &mut Vm) -> Step<Option<Block<'static>>> {
        match self.take("block") {
            None => Ok(None),
            Some(rest) => {
                // (block (title "x") ...) inside another widget: the options follow directly
                let mut items = vec![vm.make_sym("block")];
                items.extend(rest);
                let description = vm.make_list(&items);
                let mut options = Options::parse(vm, description)?;
                let block = block(vm, &mut options)?;
                options.finish(vm)?;
                Ok(Some(block))
            }
        }
    }

    fn finish(self, vm: &mut Vm) -> Step<()> {
        match self.entries.iter().find(|(_, _, used)| !used) {
            None => Ok(()),
            Some((name, _, _)) => {
                let name = vm.make_sym(name);
                Err(vm.fail("unknown-widget-option", name))
            }
        }
    }
}

fn block(vm: &mut Vm, options: &mut Options) -> Step<Block<'static>> {
    let mut block = Block::bordered();
    if let Some(title) = options.text(vm, "title")? {
        block = block.title_top(title);
    }
    if let Some(title) = options.text(vm, "title-bottom")? {
        block = block.title_bottom(title);
    }
    if let Some(values) = options.take("borders") {
        let mut borders = Borders::NONE;
        // (borders all), (borders none), or any of (borders top left ...)
        let names: Vec<Word> = match values.as_slice() {
            [one] if vm.as_list(*one).is_some() && *one != Word::NIL => vm.as_list(*one).unwrap(),
            other => other.to_vec(),
        };
        for name in names {
            borders |= match vm.as_sym(name) {
                Some("all") => Borders::ALL,
                Some("none") => Borders::NONE,
                Some("top") => Borders::TOP,
                Some("bottom") => Borders::BOTTOM,
                Some("left") => Borders::LEFT,
                Some("right") => Borders::RIGHT,
                _ => return Err(vm.fail("bad-borders", name)),
            };
        }
        block = block.borders(borders);
    }
    if let Some(kind) = options.one(vm, "border-type")? {
        block = block.border_type(match vm.as_sym(kind) {
            Some("plain") => BorderType::Plain,
            Some("rounded") => BorderType::Rounded,
            Some("double") => BorderType::Double,
            Some("thick") => BorderType::Thick,
            _ => return Err(vm.fail("bad-border-type", kind)),
        });
    }
    if let Some(n) = options.number(vm, "padding")? {
        block = block.padding(Padding::uniform(n.max(0.0) as u16));
    }
    if let Some(s) = options.style(vm, "style")? {
        block = block.style(s);
    }
    if let Some(s) = options.style(vm, "border-style")? {
        block = block.border_style(s);
    }
    if let Some(s) = options.style(vm, "title-style")? {
        block = block.title_style(s);
    }
    Ok(block)
}

/// A size for a table column or a layout: a number of cells, fill,
/// (fill weight), (percent n), (min n) or (max n).
pub(crate) fn constraint(vm: &mut Vm, item: Word) -> Step<Constraint> {
    let pair = vm.as_list(item).unwrap_or_default();
    let amount = pair.get(1).and_then(|n| vm.as_num(*n)).map(|n| n.max(0.0) as u16);
    Ok(match (vm.as_num(item), vm.as_sym(item), pair.first().and_then(|t| vm.as_sym(*t)), amount) {
        (Some(n), _, _, _) => Constraint::Length(n.max(0.0) as u16),
        (_, Some("fill"), _, _) => Constraint::Fill(1),
        (_, _, Some("fill"), Some(n)) => Constraint::Fill(n),
        // More than all of it is a mistake, and Ratatui's table asserts
        // that it is not made: that ended the program.
        (_, _, Some("percent"), Some(n)) if n <= 100 => Constraint::Percentage(n),
        (_, _, Some("min"), Some(n)) => Constraint::Min(n),
        (_, _, Some("max"), Some(n)) => Constraint::Max(n),
        _ => return Err(vm.fail("bad-size", item)),
    })
}

/// What to draw, fully read out of the heap and ready to render.
enum Drawing {
    Block(Block<'static>),
    Paragraph(Paragraph<'static>),
    List(List<'static>, Option<usize>),
    Gauge(Gauge<'static>),
    Table(Table<'static>, Option<usize>),
    Sparkline(Sparkline<'static>),
    Tabs(Tabs<'static>),
}

fn describe(vm: &mut Vm, description: Word) -> Step<(Drawing, Option<Block<'static>>)> {
    let mut o = Options::parse(vm, description)?;
    let reversed = Style::default().add_modifier(Modifier::REVERSED);
    let (drawing, frame) = match o.kind.as_str() {
        "block" => {
            let b = block(vm, &mut o)?;
            (Drawing::Block(b.clone()), Some(b))
        }
        "paragraph" => {
            // (text "one string") or (text ("line" "line" ...))
            let text = match o.one(vm, "text")? {
                // no lines is no text, not the text "()"
                None | Some(Word::NIL) => String::new(),
                Some(w) if w != Word::NIL && vm.as_list(w).is_some() => {
                    let lines: Vec<String> = vm.as_list(w).unwrap().iter().map(|l| vm.display(*l)).collect();
                    lines.join("\n")
                }
                Some(w) => vm.display(w),
            };
            let mut p = Paragraph::new(Text::from(text));
            if let Some(wrap) = o.one(vm, "wrap")? {
                if wrap.truthy() {
                    p = p.wrap(Wrap { trim: false });
                }
            }
            if let Some(align) = o.one(vm, "align")? {
                p = p.alignment(match vm.as_sym(align) {
                    Some("left") => Alignment::Left,
                    Some("center") => Alignment::Center,
                    Some("right") => Alignment::Right,
                    _ => return Err(vm.fail("bad-align", align)),
                });
            }
            if let Some(lines) = o.number(vm, "scroll")? {
                p = p.scroll((lines.max(0.0) as u16, 0));
            }
            if let Some(s) = o.style(vm, "style")? {
                p = p.style(s);
            }
            let frame = o.block(vm)?;
            if let Some(b) = frame.clone() {
                p = p.block(b);
            }
            (Drawing::Paragraph(p), frame)
        }
        "list" => {
            let items = o.texts(vm, "items")?.unwrap_or_default();
            let selected = o.index(vm, "selected")?;
            let mut l = List::new(items).highlight_style(o.style(vm, "highlight-style")?.unwrap_or(reversed));
            if let Some(symbol) = o.text(vm, "highlight-symbol")? {
                l = l.highlight_symbol(symbol);
            }
            if let Some(s) = o.style(vm, "style")? {
                l = l.style(s);
            }
            let frame = o.block(vm)?;
            if let Some(b) = frame.clone() {
                l = l.block(b);
            }
            (Drawing::List(l, selected), frame)
        }
        "gauge" => {
            let ratio = o.number(vm, "ratio")?.unwrap_or(0.0);
            let mut g = Gauge::default().ratio(if ratio.is_nan() { 0.0 } else { ratio.clamp(0.0, 1.0) });
            if let Some(label) = o.text(vm, "label")? {
                g = g.label(label);
            }
            if let Some(s) = o.style(vm, "style")? {
                g = g.style(s);
            }
            if let Some(s) = o.style(vm, "gauge-style")? {
                g = g.gauge_style(s);
            }
            let frame = o.block(vm)?;
            if let Some(b) = frame.clone() {
                g = g.block(b);
            }
            (Drawing::Gauge(g), frame)
        }
        "table" => {
            let rows = match o.one(vm, "rows")? {
                None => Vec::new(),
                Some(w) => match vm.as_list(w) {
                    Some(rows) => rows,
                    None => return Err(vm.fail("widget-option-wants-a-list", w)),
                },
            };
            let mut columns = 0;
            let mut cells = Vec::new();
            for row in rows {
                let Some(items) = vm.as_list(row) else {
                    return Err(vm.fail("table-row-is-not-a-list", row));
                };
                columns = columns.max(items.len());
                cells.push(Row::new(items.iter().map(|i| vm.display(*i)).collect::<Vec<String>>()));
            }
            let header = o.texts(vm, "header")?;
            columns = columns.max(header.as_ref().map_or(0, Vec::len));
            // (widths (12 fill (percent 30))): a number is that many columns
            let widths = match o.one(vm, "widths")? {
                None => vec![Constraint::Fill(1); columns],
                Some(w) => {
                    let mut widths = Vec::new();
                    for item in vm.as_list(w).unwrap_or_default() {
                        widths.push(constraint(vm, item)?);
                    }
                    widths
                }
            };
            let selected = o.index(vm, "selected")?;
            let mut t = Table::new(cells, widths)
                .row_highlight_style(o.style(vm, "highlight-style")?.unwrap_or(reversed));
            if let Some(header) = header {
                let bold = Style::default().add_modifier(Modifier::BOLD);
                t = t.header(Row::new(header).style(o.style(vm, "header-style")?.unwrap_or(bold)));
            }
            if let Some(n) = o.number(vm, "column-spacing")? {
                t = t.column_spacing(n.max(0.0) as u16);
            }
            if let Some(s) = o.style(vm, "style")? {
                t = t.style(s);
            }
            let frame = o.block(vm)?;
            if let Some(b) = frame.clone() {
                t = t.block(b);
            }
            (Drawing::Table(t, selected), frame)
        }
        "sparkline" => {
            let data = match o.one(vm, "data")? {
                None => Vec::new(),
                Some(w) => vm.as_list(w).unwrap_or_default(),
            };
            let data: Vec<u64> = data.iter().map(|n| vm.as_num(*n).unwrap_or(0.0).max(0.0) as u64).collect();
            let mut s = Sparkline::default().data(data);
            if let Some(max) = o.number(vm, "max")? {
                s = s.max(max.max(0.0) as u64);
            }
            if let Some(st) = o.style(vm, "style")? {
                s = s.style(st);
            }
            let frame = o.block(vm)?;
            if let Some(b) = frame.clone() {
                s = s.block(b);
            }
            (Drawing::Sparkline(s), frame)
        }
        "tabs" => {
            let titles = o.texts(vm, "titles")?.unwrap_or_default();
            let mut t = Tabs::new(titles)
                .select(o.index(vm, "selected")?)
                .highlight_style(o.style(vm, "highlight-style")?.unwrap_or(reversed));
            if let Some(divider) = o.text(vm, "divider")? {
                t = t.divider(divider);
            }
            if let Some(s) = o.style(vm, "style")? {
                t = t.style(s);
            }
            let frame = o.block(vm)?;
            if let Some(b) = frame.clone() {
                t = t.block(b);
            }
            (Drawing::Tabs(t), frame)
        }
        _ => return Err(vm.fail("unknown-widget", description)),
    };
    o.finish(vm)?;
    Ok((drawing, frame))
}

/// (tty/widget col row width height description)
///
/// The widget is drawn at its full size into a buffer of its own, and the
/// part that falls inside the view is copied to the screen buffer. So a
/// widget that hangs over an edge is cut off there, not squeezed.
pub fn widget(vm: &mut Vm, args: &[Word]) -> Step<Word> {
    let (col, row) = (coordinate(vm, args[0])?, coordinate(vm, args[1])?);
    let (width, height) = (coordinate(vm, args[2])?, coordinate(vm, args[3])?);
    let (drawing, frame) = describe(vm, args[4])?;
    // a sanity limit: nothing on a terminal is this big
    let area = Rect::new(0, 0, width.clamp(0, 1000) as u16, height.clamp(0, 1000) as u16);
    let inner = frame.as_ref().map_or(area, |b| b.inner(area));
    if !area.is_empty() {
        let mut drawn = Buffer::empty(area);
        match drawing {
            Drawing::Block(w) => w.render(area, &mut drawn),
            Drawing::Paragraph(w) => w.render(area, &mut drawn),
            Drawing::Gauge(w) => w.render(area, &mut drawn),
            Drawing::Sparkline(w) => w.render(area, &mut drawn),
            Drawing::Tabs(w) => w.render(area, &mut drawn),
            Drawing::List(w, selected) => {
                StatefulWidget::render(w, area, &mut drawn, &mut ListState::default().with_selected(selected));
            }
            Drawing::Table(w, selected) => {
                StatefulWidget::render(w, area, &mut drawn, &mut TableState::default().with_selected(selected));
            }
        }
        with(vm, |_, tty| {
            let (left, top, right, bottom, origin_col, origin_row) = tty.bounds();
            for y in 0..area.height {
                for x in 0..area.width {
                    let (sx, sy) = (origin_col + col + i64::from(x), origin_row + row + i64::from(y));
                    if sx >= left && sx < right && sy >= top && sy < bottom {
                        tty.buffer[(sx as u16, sy as u16)] = drawn[(x, y)].clone();
                    }
                }
            }
        });
    }
    let items = [
        vm.number(col as f64 + f64::from(inner.x)),
        vm.number(row as f64 + f64::from(inner.y)),
        vm.number(inner.width.into()),
        vm.number(inner.height.into()),
    ];
    Ok(vm.make_list(&items))
}
