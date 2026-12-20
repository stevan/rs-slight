//! The terminal, as a buffer the program draws into.
//!
//! The program never touches the screen directly. `tty/put` and `tty/clear`
//! change a buffer of cells held here; `tty/flush` copies it into Ratatui's
//! frame, and Ratatui writes only the cells that differ from what is on
//! screen. The program holds no handle to any of this: it names positions
//! and passes data.
//!
//! Key presses and resizes are read on a thread of their own and sent into
//! the interpreter's event stream "tty", where `(io '(next tty))` finds them.

use std::io::{stdout, Stdout};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen};
use crossterm::{cursor, execute};
use ratatui_core::backend::TestBackend;
use ratatui_core::buffer::{Buffer, Cell};
use ratatui_core::layout::Rect;
use ratatui_core::style::{Color, Modifier, Style};
use ratatui_core::terminal::Terminal;
use ratatui_crossterm::CrosstermBackend;

use slight::io::{Done, EventSender};
use slight::machine::Step;
use slight::{Vm, Word};

const LIBRARY: &str = include_str!("../lib/Tty.slight");
/// The documentation browser: `(browser/run)`.
pub const BROWSER: &str = include_str!("../lib/Browser.slight");

/// Set while the real terminal is in raw mode, so a panic can restore it.
static RAW: AtomicBool = AtomicBool::new(false);

pub enum Mode {
    /// The process's own terminal.
    Real,
    /// An in-memory screen of the given size, for tests.
    Test(u16, u16),
}

enum Screen {
    Real(Terminal<CrosstermBackend<Stdout>>),
    Test(Terminal<TestBackend>),
}

pub struct Tty {
    mode: Mode,
    screen: Option<Screen>,
    pub(crate) buffer: Buffer,
    cursor: Option<(u16, u16)>,
    stop: Arc<AtomicBool>,
}

/// Give a machine the terminal builtins and their library.
pub fn install(vm: &mut Vm, mode: Mode) {
    vm.host = Some(Box::new(Tty {
        mode,
        screen: None,
        buffer: Buffer::empty(Rect::new(0, 0, 0, 0)),
        cursor: None,
        stop: Arc::new(AtomicBool::new(false)),
    }));
    vm.io.stream("tty");
    vm.add_builtin("tty/open", Some(0), open, "(tty/open)", "Take over the screen. Gives its size as (cols rows). Prefer tty/with, which gives the screen back however its body ends.");
    vm.add_builtin("tty/close", Some(0), close, "(tty/close)", "Give the screen back.");
    vm.add_builtin("tty/size", Some(0), size, "(tty/size)", "The size of the screen, as (cols rows).");
    vm.add_builtin("tty/put", None, put, "(tty/put col row text [style])", "Write text into the buffer at a position, counting from 0. Anything off screen is clipped. Nothing shows until tty/flush. A style is a list such as (bold (fg red)).");
    vm.add_builtin("tty/clear", None, clear, "(tty/clear)  (tty/clear col row width height [style])", "Blank the whole buffer, or a rectangle of it.");
    vm.add_builtin("tty/cursor", None, set_cursor, "(tty/cursor col row)  (tty/cursor ())", "Show the cursor at a position, or hide it.");
    vm.add_builtin("tty/flush", Some(0), flush, "(tty/flush)", "Show what has been drawn. Only the cells that changed since the last flush are written to the terminal.");
    vm.add_builtin("tty/widget", Some(5), crate::widgets::widget, "(tty/widget col row width height description)", "Draw a widget into a rectangle of the buffer, and give the rectangle left inside its border as (col row width height). A description is a kind and options, such as (list (items (\"a\" \"b\")) (selected 0) (block (title \"T\"))). Kinds: block paragraph list table gauge sparkline tabs.");
    vm.eval_named("Tty", LIBRARY).expect("the terminal library loads");
    vm.eval_named("Browser", BROWSER).expect("the browser loads");
}

/// Put the real terminal back as it was. Safe to call at any time.
pub fn restore() {
    if RAW.swap(false, Ordering::SeqCst) {
        let _ = execute!(stdout(), cursor::Show, LeaveAlternateScreen);
        let _ = disable_raw_mode();
    }
}

/// Close the screen if a program left it open.
pub fn shutdown(vm: &mut Vm) {
    with(vm, |_, tty| tty.close());
}

/// The test screen's contents, one string per row.
pub fn test_screen(vm: &mut Vm) -> Vec<String> {
    with(vm, |_, tty| match &tty.screen {
        Some(Screen::Test(terminal)) => {
            let buffer = terminal.backend().buffer();
            let width = buffer.area.width as usize;
            buffer
                .content
                .chunks(width.max(1))
                .map(|row| row.iter().map(Cell::symbol).collect::<String>().trim_end().to_string())
                .collect()
        }
        _ => Vec::new(),
    })
}

/// The style of one cell of the test screen.
pub fn test_style(vm: &mut Vm, col: u16, row: u16) -> Style {
    with(vm, |_, tty| match &tty.screen {
        Some(Screen::Test(terminal)) => terminal.backend().buffer()[(col, row)].style(),
        _ => Style::default(),
    })
}

/// A sender for the "tty" stream, for tests to play the keyboard.
pub fn events(vm: &mut Vm) -> EventSender {
    vm.io.stream("tty")
}

pub fn key(name: &str, text: bool, mods: &[&str]) -> Done {
    let mut items = vec![Done::Symbol("key".into())];
    items.push(if text { Done::Text(name.into()) } else { Done::Symbol(name.into()) });
    items.extend(mods.iter().map(|m| Done::Symbol(m.to_string())));
    Done::List(items)
}

// -----------------------------------------------------------------------------

/// Run `f` with both the machine and the terminal state in hand.
pub(crate) fn with<T>(vm: &mut Vm, f: impl FnOnce(&mut Vm, &mut Tty) -> T) -> T {
    let mut host = vm.host.take().expect("the terminal is installed");
    let result = f(vm, host.downcast_mut::<Tty>().expect("the host state is the terminal"));
    vm.host = Some(host);
    result
}

impl Tty {
    fn open(&mut self, events: EventSender, interrupt: Arc<AtomicBool>) -> std::io::Result<()> {
        if self.screen.is_some() {
            return Ok(());
        }
        let screen = match self.mode {
            Mode::Test(cols, rows) => Screen::Test(Terminal::new(TestBackend::new(cols, rows)).unwrap()),
            Mode::Real => {
                enable_raw_mode()?;
                RAW.store(true, Ordering::SeqCst);
                execute!(stdout(), EnterAlternateScreen)?;
                let mut terminal = Terminal::new(CrosstermBackend::new(stdout()))?;
                terminal.clear()?;
                self.stop = Arc::new(AtomicBool::new(false));
                let stop = Arc::clone(&self.stop);
                std::thread::Builder::new()
                    .name("slight-tty".into())
                    .stack_size(128 * 1024)
                    .spawn(move || read_events(events, stop, interrupt))?;
                Screen::Real(terminal)
            }
        };
        self.screen = Some(screen);
        let (cols, rows) = self.size();
        self.buffer = Buffer::empty(Rect::new(0, 0, cols, rows));
        self.cursor = None;
        Ok(())
    }

    fn close(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(Screen::Real(_)) = self.screen.take() {
            restore();
        }
    }

    fn size(&self) -> (u16, u16) {
        let size = match &self.screen {
            Some(Screen::Real(t)) => t.size().ok(),
            Some(Screen::Test(t)) => t.size().ok(),
            None => None,
        };
        size.map_or((0, 0), |s| (s.width, s.height))
    }

    /// Keep what fits when the terminal changes size.
    fn fit(&mut self, area: Rect) {
        if self.buffer.area == area {
            return;
        }
        let mut fitted = Buffer::empty(area);
        for row in 0..area.height.min(self.buffer.area.height) {
            for col in 0..area.width.min(self.buffer.area.width) {
                fitted[(col, row)] = self.buffer[(col, row)].clone();
            }
        }
        self.buffer = fitted;
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let (cols, rows) = self.size();
        self.fit(Rect::new(0, 0, cols, rows));
        let (buffer, cursor) = (&self.buffer, self.cursor);
        macro_rules! draw {
            ($terminal:expr) => {
                $terminal
                    .draw(|frame| {
                        let target = frame.buffer_mut();
                        if target.area == buffer.area {
                            target.content.clone_from_slice(&buffer.content);
                        }
                        if let Some(position) = cursor {
                            frame.set_cursor_position(position);
                        }
                    })
                    .map(|_| ())
            };
        }
        match &mut self.screen {
            Some(Screen::Real(t)) => draw!(t),
            Some(Screen::Test(t)) => {
                draw!(t).unwrap();
                Ok(())
            }
            None => Ok(()),
        }
    }
}

impl Drop for Tty {
    fn drop(&mut self) {
        self.close();
    }
}

/// The keyboard thread. Two ctrl-c presses within half a second stop the
/// program even if it is not reading keys; a single one is just a key.
fn read_events(events: EventSender, stop: Arc<AtomicBool>, interrupt: Arc<AtomicBool>) {
    let mut last_ctrl_c: Option<Instant> = None;
    while !stop.load(Ordering::SeqCst) {
        match event::poll(Duration::from_millis(50)) {
            Ok(false) => continue,
            Ok(true) => {}
            Err(_) => return,
        }
        match event::read() {
            Ok(Event::Key(key)) if key.kind != KeyEventKind::Release => {
                if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
                    if last_ctrl_c.is_some_and(|t| t.elapsed() < Duration::from_millis(500)) {
                        interrupt.store(true, Ordering::Relaxed);
                    }
                    last_ctrl_c = Some(Instant::now());
                }
                if let Some(event) = key_event(key) {
                    events.send(event);
                }
            }
            Ok(Event::Resize(cols, rows)) => events.send(Done::List(vec![
                Done::Symbol("resize".into()),
                Done::Number(cols.into()),
                Done::Number(rows.into()),
            ])),
            Ok(_) => {}
            Err(_) => return,
        }
    }
}

/// (key "a" ctrl) or (key enter): a string for a character, a symbol for a
/// named key, then the modifiers held.
fn key_event(key: KeyEvent) -> Option<Done> {
    let name = match key.code {
        KeyCode::Char(c) => Done::Text(c.to_string()),
        KeyCode::F(n) => Done::Symbol(format!("f{n}")),
        other => Done::Symbol(
            match other {
                KeyCode::Enter => "enter",
                KeyCode::Esc => "escape",
                KeyCode::Backspace => "backspace",
                KeyCode::Tab => "tab",
                KeyCode::BackTab => "backtab",
                KeyCode::Up => "up",
                KeyCode::Down => "down",
                KeyCode::Left => "left",
                KeyCode::Right => "right",
                KeyCode::Home => "home",
                KeyCode::End => "end",
                KeyCode::PageUp => "page-up",
                KeyCode::PageDown => "page-down",
                KeyCode::Delete => "delete",
                KeyCode::Insert => "insert",
                _ => return None,
            }
            .to_string(),
        ),
    };
    let is_char = matches!(key.code, KeyCode::Char(_));
    let mut items = vec![Done::Symbol("key".into()), name];
    for (modifier, label) in [
        (KeyModifiers::CONTROL, "ctrl"),
        (KeyModifiers::ALT, "alt"),
        (KeyModifiers::SHIFT, "shift"),
    ] {
        // shift on a character is already in the character
        if key.modifiers.contains(modifier) && !(is_char && modifier == KeyModifiers::SHIFT) {
            items.push(Done::Symbol(label.into()));
        }
    }
    Some(Done::List(items))
}

// -- the builtins -------------------------------------------------------------

fn io_error(vm: &mut Vm, error: std::io::Error) -> slight::machine::Fault {
    let message = vm.make_str(&error.to_string());
    vm.fail("tty", message)
}

fn size_list(vm: &mut Vm, (cols, rows): (u16, u16)) -> Word {
    let items = [vm.number(cols.into()), vm.number(rows.into())];
    vm.make_list(&items)
}

fn open(vm: &mut Vm, _: &[Word]) -> Step<Word> {
    let events = vm.io.stream("tty");
    let interrupt = vm.io.interrupt_flag();
    match with(vm, |_, tty| tty.open(events, interrupt).map(|()| tty.size())) {
        Ok(size) => Ok(size_list(vm, size)),
        Err(e) => {
            restore();
            Err(io_error(vm, e))
        }
    }
}

fn close(vm: &mut Vm, _: &[Word]) -> Step<Word> {
    with(vm, |_, tty| tty.close());
    Ok(Word::NIL)
}

fn size(vm: &mut Vm, _: &[Word]) -> Step<Word> {
    let size = with(vm, |_, tty| tty.size());
    Ok(size_list(vm, size))
}

fn flush(vm: &mut Vm, _: &[Word]) -> Step<Word> {
    match with(vm, |_, tty| tty.flush()) {
        Ok(()) => Ok(Word::NIL),
        Err(e) => Err(io_error(vm, e)),
    }
}

/// A coordinate: any whole number, including ones off the screen.
pub(crate) fn coordinate(vm: &mut Vm, w: Word) -> Step<i64> {
    match vm.as_num(w) {
        Some(n) if n.fract() == 0.0 => Ok(n as i64),
        _ => Err(vm.fail("not-a-coordinate", w)),
    }
}

fn put(vm: &mut Vm, args: &[Word]) -> Step<Word> {
    if args.len() < 3 || args.len() > 4 {
        let n = vm.number(args.len() as f64);
        return Err(vm.fail("tty/put-expects-col-row-text-style", n));
    }
    let (col, row) = (coordinate(vm, args[0])?, coordinate(vm, args[1])?);
    let text = vm.display(args[2]);
    let style = style(vm, args.get(3).copied().unwrap_or(Word::NIL))?;
    with(vm, |_, tty| {
        let area = tty.buffer.area;
        if row < 0 || row >= area.height.into() || col >= area.width.into() {
            return;
        }
        // text starting left of the screen loses its first characters
        let skip = (-col).max(0) as usize;
        let visible: String = text.chars().skip(skip).collect();
        tty.buffer.set_string(col.max(0) as u16, row as u16, visible, style);
    });
    Ok(Word::NIL)
}

fn clear(vm: &mut Vm, args: &[Word]) -> Step<Word> {
    if args.is_empty() {
        with(vm, |_, tty| tty.buffer.reset());
        return Ok(Word::NIL);
    }
    if args.len() < 4 || args.len() > 5 {
        let n = vm.number(args.len() as f64);
        return Err(vm.fail("tty/clear-expects-col-row-width-height-style", n));
    }
    let (col, row) = (coordinate(vm, args[0])?, coordinate(vm, args[1])?);
    let (width, height) = (coordinate(vm, args[2])?, coordinate(vm, args[3])?);
    let style = style(vm, args.get(4).copied().unwrap_or(Word::NIL))?;
    with(vm, |_, tty| {
        let area = tty.buffer.area;
        for y in row.max(0)..(row + height).min(area.height.into()) {
            for x in col.max(0)..(col + width).min(area.width.into()) {
                let cell = &mut tty.buffer[(x as u16, y as u16)];
                cell.reset();
                cell.set_style(style);
            }
        }
    });
    Ok(Word::NIL)
}

fn set_cursor(vm: &mut Vm, args: &[Word]) -> Step<Word> {
    let cursor = match args {
        [Word::NIL] => None,
        [col, row] => {
            let (col, row) = (coordinate(vm, *col)?, coordinate(vm, *row)?);
            Some((col.clamp(0, u16::MAX.into()) as u16, row.clamp(0, u16::MAX.into()) as u16))
        }
        _ => {
            let n = vm.number(args.len() as f64);
            return Err(vm.fail("tty/cursor-expects-col-row", n));
        }
    };
    with(vm, |_, tty| tty.cursor = cursor);
    Ok(Word::NIL)
}

/// Read a style such as (bold (fg red) (bg 17)).
pub(crate) fn style(vm: &mut Vm, spec: Word) -> Step<Style> {
    let Some(items) = vm.as_list(spec) else {
        return Err(vm.fail("bad-style", spec));
    };
    let mut style = Style::default();
    for item in items {
        if let Some(name) = vm.as_sym(item) {
            style = style.add_modifier(match name {
                "bold" => Modifier::BOLD,
                "dim" => Modifier::DIM,
                "italic" => Modifier::ITALIC,
                "underline" => Modifier::UNDERLINED,
                "reverse" => Modifier::REVERSED,
                _ => return Err(vm.fail("bad-style", item)),
            });
            continue;
        }
        let parts = vm.as_list(item).unwrap_or_default();
        let colour = match parts.as_slice() {
            [_, value] => color(vm, *value),
            _ => None,
        };
        match (parts.first().and_then(|w| vm.as_sym(*w)), colour) {
            (Some("fg"), Some(c)) => style = style.fg(c),
            (Some("bg"), Some(c)) => style = style.bg(c),
            _ => return Err(vm.fail("bad-style", item)),
        }
    }
    Ok(style)
}

fn color(vm: &Vm, w: Word) -> Option<Color> {
    if let Some(n) = vm.as_num(w) {
        return (n.fract() == 0.0 && (0.0..=255.0).contains(&n)).then_some(Color::Indexed(n as u8));
    }
    if let Some(name) = vm.as_sym(w) {
        return Some(match name {
            "black" => Color::Black,
            "red" => Color::Red,
            "green" => Color::Green,
            "yellow" => Color::Yellow,
            "blue" => Color::Blue,
            "magenta" => Color::Magenta,
            "cyan" => Color::Cyan,
            "gray" | "grey" => Color::Gray,
            "white" => Color::White,
            "bright-black" => Color::DarkGray,
            "bright-red" => Color::LightRed,
            "bright-green" => Color::LightGreen,
            "bright-yellow" => Color::LightYellow,
            "bright-blue" => Color::LightBlue,
            "bright-magenta" => Color::LightMagenta,
            "bright-cyan" => Color::LightCyan,
            "bright-white" => Color::White,
            _ => return None,
        });
    }
    // (rgb r g b)
    let parts = vm.as_list(w)?;
    let channel = |w: &Word| vm.as_num(*w).filter(|n| (0.0..=255.0).contains(n)).map(|n| n as u8);
    match parts.as_slice() {
        [tag, r, g, b] if vm.as_sym(*tag) == Some("rgb") => Some(Color::Rgb(channel(r)?, channel(g)?, channel(b)?)),
        _ => None,
    }
}
