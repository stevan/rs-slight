//! examples/editor.slight, driven by scripted keys on an in-memory screen.

use slight::io::Done;
use slight::Vm;
use slight_cli::tty::{self, Mode};

enum Key<'a> {
    Text(&'a str),
    Named(&'a str),
    Ctrl(&'a str),
}
use Key::*;

/// Run the editor on `path` with the keys queued up, ending with ctrl-q.
/// Gives the screen as it was just before quitting.
fn edit(path: Option<&str>, cols: u16, rows: u16, keys: &[Key]) -> Vec<String> {
    let mut vm = Vm::with_prelude();
    vm.out = Box::new(std::io::sink());
    tty::install(&mut vm, Mode::Test(cols, rows));
    vm.set_argv(&path.map(String::from).into_iter().collect::<Vec<_>>());
    let keyboard = tty::events(&mut vm);
    for key in keys {
        match key {
            Text(text) => text.chars().for_each(|c| keyboard.send(tty::key(&c.to_string(), true, &[]))),
            Named(name) => keyboard.send(tty::key(name, false, &[])),
            Ctrl(letter) => keyboard.send(tty::key(letter, true, &["ctrl"])),
        }
    }
    // Stop on a key the editor ignores, so the last frame can be read...
    keyboard.send(Done::List(vec![Done::Symbol("key".into()), Done::Symbol("f12".into())]));
    keyboard.send(tty::key("q", true, &["ctrl"]));
    let source = include_str!("../../examples/editor.slight");
    // ...by keeping the screen open after the editor returns.
    let source = source.replace("(tty/with (lambda ()", "((lambda (thunk) (tty/open) (thunk)) (lambda ()");
    let value = vm.eval_named("editor", &source).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(vm.show(value), "quit");
    tty::test_screen(&mut vm)
}

fn temp(name: &str, contents: Option<&str>) -> String {
    let path = std::env::temp_dir().join(format!("slight-editor-{}-{name}", std::process::id()));
    match contents {
        Some(text) => std::fs::write(&path, text).unwrap(),
        None => {
            let _ = std::fs::remove_file(&path);
        }
    }
    path.to_str().unwrap().to_string()
}

#[test]
fn shows_a_file() {
    let path = temp("show", Some("alpha\nbeta\n"));
    let screen = edit(Some(&path), 40, 6, &[]);
    assert_eq!(screen[0], "   1  alpha");
    assert_eq!(screen[1], "   2  beta");
    assert_eq!(screen[2], "~");
    assert!(screen[4].contains("line 1, column 1"), "{screen:?}");
    assert!(!screen[4].contains("[modified]"));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn typing_and_saving() {
    let path = temp("type", Some("one\ntwo\n"));
    let screen = edit(
        Some(&path),
        40,
        6,
        &[Named("end"), Text("!"), Named("enter"), Text("new"), Named("down"), Named("home"), Text("> "), Ctrl("s")],
    );
    assert_eq!(&screen[..3], ["   1  one!", "   2  new", "   3  > two"]);
    assert!(screen[5].contains("wrote 3 lines"), "{screen:?}");
    assert!(!screen[4].contains("[modified]"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "one!\nnew\n> two\n");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn joining_and_splitting_lines() {
    let path = temp("join", Some("abcdef\nghi\n"));
    let screen = edit(
        Some(&path),
        70,
        6,
        &[
            // split "abcdef" in the middle, then join it back with backspace
            Named("right"), Named("right"), Named("right"), Named("enter"), Named("backspace"),
            // delete at the end of the line pulls the next one up; the
            // cursor stays at the join, after the "f"
            Named("end"), Named("delete"),
            // and ordinary deletes on either side of the cursor
            Named("backspace"), Named("home"), Named("delete"),
        ],
    );
    assert_eq!(&screen[..2], ["   1  bcdeghi", "~"]);
    assert!(screen[4].contains("[modified]"));
    assert!(screen[4].contains("line 1, column 1"), "{screen:?}");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn the_column_is_remembered_across_short_lines() {
    let path = temp("column", Some("a long line\nx\nanother long\n"));
    let screen = edit(Some(&path), 40, 6, &[Named("end"), Named("down"), Named("down"), Text("|")]);
    assert_eq!(screen[2], "   3  another lon|g");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn scrolling() {
    let text: String = (1..=30).map(|n| format!("line {n}\n")).collect();
    let path = temp("scroll", Some(&text));
    // 4 rows of text on a 6-row screen
    let screen = edit(Some(&path), 40, 6, &[Named("page-down"), Named("page-down"), Named("down")]);
    assert_eq!(&screen[..4], ["   7  line 7", "   8  line 8", "   9  line 9", "  10  line 10"]);
    assert!(screen[4].contains("line 10,"), "{screen:?}");
    let screen = edit(Some(&path), 40, 6, &[Named("page-down"), Named("page-down"), Named("page-up"), Named("up")]);
    assert_eq!(screen[0], "   4  line 4");
    // far past either end is just the end
    let downs: Vec<Key> = (0..12).map(|_| Named("page-down")).collect();
    let screen = edit(Some(&path), 40, 6, &downs);
    assert_eq!(screen[3], "  30  line 30");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_long_line_slides_to_keep_the_cursor_in_view() {
    let path = temp("wide", Some("0123456789abcdefghijklmnopqrstuvwxyz\n"));
    let screen = edit(Some(&path), 20, 6, &[Named("end")]);
    // 14 columns of text; the cursor sits just past the last character
    assert_eq!(screen[0], "   1  nopqrstuvwxyz");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn evaluating_a_line() {
    let screen = edit(None, 50, 6, &[Text("(map inc (list 1 2 3))"), Ctrl("e")]);
    assert_eq!(screen[5], " >>> (2 3 4)");
    let screen = edit(None, 50, 6, &[Text("(car 5)"), Ctrl("e")]);
    assert_eq!(screen[5], " !!! (not-a-pair 5)");
    let screen = edit(None, 50, 6, &[Text("(oops"), Ctrl("e")]);
    assert!(screen[5].starts_with(" !!! (syntax"), "{screen:?}");
    // a definition made on one line can be used from another
    let screen = edit(
        None,
        50,
        6,
        &[Text("(defun twice (x) (* 2 x))"), Ctrl("e"), Named("enter"), Text("(twice 21)"), Ctrl("e")],
    );
    assert_eq!(screen[5], " >>> 42");
}

#[test]
fn a_missing_file_is_a_new_one() {
    let path = temp("new", None);
    let screen = edit(Some(&path), 60, 6, &[]);
    assert!(screen[5].ends_with("is a new file"), "{screen:?}");
    let screen = edit(Some(&path), 60, 6, &[Text("hello"), Ctrl("s")]);
    assert!(screen[5].contains("wrote 1 lines"), "{screen:?}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello\n");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn saving_without_a_name_says_so() {
    let screen = edit(None, 60, 6, &[Text("x"), Ctrl("s")]);
    assert!(screen[5].contains("no file name"), "{screen:?}");
    assert!(screen[4].contains("[no name] [modified]"), "{screen:?}");
}
