//! The terminal builtins, against an in-memory screen.

use ratatui_core::style::{Color, Modifier};
use slight::Vm;
use slight_cli::tty::{self, Mode};

fn machine(cols: u16, rows: u16) -> Vm {
    let mut vm = Vm::with_prelude();
    vm.out = Box::new(std::io::sink());
    tty::install(&mut vm, Mode::Test(cols, rows));
    vm
}

fn run(vm: &mut Vm, src: &str) -> String {
    let value = vm.eval_named("t", src).unwrap_or_else(|e| panic!("{e}"));
    vm.show(value)
}

#[test]
fn nothing_reaches_the_screen_until_flush() {
    let mut vm = machine(12, 3);
    assert_eq!(run(&mut vm, "(tty/open)"), "(12 3)");
    run(&mut vm, r#"(tty/put 2 1 "hello")"#);
    assert_eq!(tty::test_screen(&mut vm), ["", "", ""]);
    run(&mut vm, "(tty/flush)");
    assert_eq!(tty::test_screen(&mut vm), ["", "  hello", ""]);
}

#[test]
fn the_buffer_persists_between_flushes() {
    let mut vm = machine(10, 2);
    run(&mut vm, r#"(tty/open) (tty/put 0 0 "one") (tty/flush)"#);
    run(&mut vm, r#"(tty/put 0 1 "two") (tty/flush)"#);
    assert_eq!(tty::test_screen(&mut vm), ["one", "two"]);
    run(&mut vm, r#"(tty/put 1 0 "X") (tty/flush)"#);
    assert_eq!(tty::test_screen(&mut vm), ["oXe", "two"]);
}

#[test]
fn text_is_clipped_at_every_edge() {
    let mut vm = machine(6, 2);
    run(
        &mut vm,
        r#"(tty/open)
           (tty/put 3 0 "abcdef")
           (tty/put -2 1 "abcdef")
           (tty/put 0 5 "below")
           (tty/put 0 -1 "above")
           (tty/put 9 0 "right")
           (tty/flush)"#,
    );
    assert_eq!(tty::test_screen(&mut vm), ["   abc", "cdef"]);
}

#[test]
fn any_value_can_be_put() {
    let mut vm = machine(20, 1);
    run(&mut vm, r#"(tty/open) (tty/put 0 0 (list 1 :two "3")) (tty/flush)"#);
    assert_eq!(tty::test_screen(&mut vm), [r#"(1 two "3")"#]);
}

#[test]
fn clear_blanks_the_buffer_or_a_rectangle() {
    let mut vm = machine(5, 3);
    run(
        &mut vm,
        r#"(tty/open)
           (dotimes 0 3 (lambda (row) (tty/put 0 row "=====")))
           (tty/clear 1 1 3 1)
           (tty/flush)"#,
    );
    assert_eq!(tty::test_screen(&mut vm), ["=====", "=   =", "====="]);
    run(&mut vm, "(tty/clear -5 -5 7 7) (tty/flush)");
    assert_eq!(tty::test_screen(&mut vm), ["  ===", "    =", "====="]);
    run(&mut vm, "(tty/clear) (tty/flush)");
    assert_eq!(tty::test_screen(&mut vm), ["", "", ""]);
}

#[test]
fn styles() {
    let mut vm = machine(10, 2);
    run(
        &mut vm,
        r#"(tty/open)
           (tty/put 0 0 "a" '(bold (fg red)))
           (tty/put 1 0 "b" (list :underline :italic (list :bg 17)))
           (tty/put 2 0 "c" '((fg (rgb 1 2 3)) reverse dim))
           (tty/put 3 0 "d")
           (tty/clear 0 1 2 1 '((bg blue)))
           (tty/flush)"#,
    );
    let a = tty::test_style(&mut vm, 0, 0);
    assert_eq!((a.fg, a.add_modifier), (Some(Color::Red), Modifier::BOLD));
    let b = tty::test_style(&mut vm, 1, 0);
    assert_eq!((b.bg, b.add_modifier), (Some(Color::Indexed(17)), Modifier::UNDERLINED | Modifier::ITALIC));
    let c = tty::test_style(&mut vm, 2, 0);
    assert_eq!((c.fg, c.add_modifier), (Some(Color::Rgb(1, 2, 3)), Modifier::REVERSED | Modifier::DIM));
    assert_eq!(tty::test_style(&mut vm, 3, 0).fg, Some(Color::Reset));
    assert_eq!(tty::test_style(&mut vm, 1, 1).bg, Some(Color::Blue));
    assert_eq!(tty::test_style(&mut vm, 2, 1).bg, Some(Color::Reset));
}

#[test]
fn bad_arguments_are_errors_a_program_can_catch() {
    let mut vm = machine(10, 2);
    let out = run(
        &mut vm,
        r#"(tty/open)
           (list (try (lambda () (tty/put 0 0 "x" '(sparkly))) cadr)
                 (try (lambda () (tty/put 0 0 "x" '((fg mauve)))) cadr)
                 (try (lambda () (tty/put 0.5 0 "x")) cadr)
                 (try (lambda () (tty/put 0 0)) cadr)
                 (try (lambda () (tty/cursor 1)) cadr))"#,
    );
    assert_eq!(
        out,
        "(bad-style bad-style not-a-coordinate tty/put-expects-col-row-text-style tty/cursor-expects-col-row)"
    );
}

#[test]
fn key_events_arrive_through_the_scheduler() {
    let mut vm = machine(20, 2);
    let keyboard = tty::events(&mut vm);
    keyboard.send(tty::key("a", true, &[]));
    keyboard.send(tty::key("c", true, &["ctrl"]));
    keyboard.send(tty::key("up", false, &["shift"]));
    let out = run(&mut vm, "(proc/run (lambda () (tty/open) (list (tty/read) (tty/read) (tty/read))))");
    assert_eq!(out, r#"((key "a") (key "c" ctrl) (key up shift))"#);
}

#[test]
fn other_processes_run_while_one_waits_for_a_key() {
    // The key is sent from another thread after 50 ms; meanwhile a ticker
    // process keeps drawing.
    let mut vm = machine(20, 2);
    let keyboard = tty::events(&mut vm);
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(50));
        keyboard.send(tty::key("q", true, &[]));
    });
    let out = run(
        &mut vm,
        r#"(defun ticker (n)
             (tty/put 0 0 (concat "ticks " n))
             (tty/flush)
             (io/sleep 5)
             (ticker (inc n)))
           (proc/run (lambda ()
             (tty/open)
             (let t (fork (ticker 0)))
             (let event (tty/read))
             (proc/kill t)
             event))"#,
    );
    assert_eq!(out, r#"(key "q")"#);
    let screen = tty::test_screen(&mut vm);
    let ticks: u32 = screen[0].strip_prefix("ticks ").unwrap().parse().unwrap();
    assert!(ticks >= 2, "only {ticks} ticks were drawn while waiting");
}

#[test]
fn a_key_is_not_lost_when_its_reader_is_killed() {
    let mut vm = machine(20, 2);
    let keyboard = tty::events(&mut vm);
    let out = run(
        &mut vm,
        "(proc/run (lambda ()
           (let reader (fork (tty/read)))
           (proc/yield)
           (proc/kill reader)
           :reader-gone))",
    );
    assert_eq!(out, "reader-gone");
    keyboard.send(tty::key("x", true, &[]));
    assert_eq!(run(&mut vm, "(proc/run (lambda () (tty/read)))"), r#"(key "x")"#);
}

#[test]
fn tty_with_closes_the_screen_even_on_error() {
    let mut vm = machine(10, 2);
    let out = run(
        &mut vm,
        r#"(list (tty/with (lambda () (tty/put 0 0 "hi") (tty/flush) (tty/size)))
                 (try (lambda () (tty/with (lambda () (car 5)))) cadr)
                 (tty/size))"#,
    );
    assert_eq!(out, "((10 2) not-a-pair (0 0))");
}

#[test]
fn drawing_under_gc_stress() {
    let mut vm = machine(8, 2);
    vm.gc_stress = true;
    run(
        &mut vm,
        r#"(tty/open)
           (dotimes 0 8 (lambda (i) (tty/put i (% i 2) (concat i) '(bold))))
           (tty/cursor 3 1)
           (tty/flush)"#,
    );
    assert_eq!(tty::test_screen(&mut vm), ["0 2 4 6", " 1 3 5 7"]);
}
