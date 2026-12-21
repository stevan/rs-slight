//! Widgets rendered by Ratatui into the program's buffer.

use ratatui_core::style::{Color, Modifier};
use slight::Vm;
use slight_cli::tty::{self, Mode};

fn machine(cols: u16, rows: u16) -> Vm {
    let mut vm = Vm::with_prelude();
    vm.out = Box::new(std::io::sink());
    tty::install(&mut vm, Mode::Test(cols, rows));
    vm.eval_str("(tty/open)").unwrap();
    vm
}

fn run(vm: &mut Vm, src: &str) -> String {
    let value = vm.eval_named("t", src).unwrap_or_else(|e| panic!("{e}"));
    vm.show(value)
}

fn screen(vm: &mut Vm, src: &str) -> Vec<String> {
    run(vm, src);
    run(vm, "(tty/flush)");
    tty::test_screen(vm)
}

#[test]
fn block() {
    let mut vm = machine(12, 4);
    assert_eq!(
        screen(&mut vm, r#"(tty/widget 0 0 12 4 '(block (title "Box")))"#),
        ["┌Box───────┐", "│          │", "│          │", "└──────────┘"]
    );
    assert_eq!(
        screen(&mut vm, r#"(tty/clear) (tty/widget 1 0 8 3 '(block (border-type rounded) (title-bottom "ok")))"#),
        [" ╭──────╮", " │      │", " ╰ok────╯", ""]
    );
    assert_eq!(
        screen(&mut vm, "(tty/clear) (tty/widget 0 0 6 3 '(block (borders top bottom) (border-type double)))"),
        ["══════", "", "══════", ""]
    );
}

#[test]
fn a_widget_gives_back_the_space_inside_it() {
    let mut vm = machine(20, 6);
    assert_eq!(run(&mut vm, "(tty/widget 2 1 10 4 '(block))"), "(3 2 8 2)");
    assert_eq!(run(&mut vm, "(tty/widget 2 1 10 4 '(block (padding 1)))"), "(4 3 6 0)");
    assert_eq!(run(&mut vm, "(tty/widget 2 1 10 4 '(block (borders none)))"), "(2 1 10 4)");
    assert_eq!(run(&mut vm, r#"(tty/widget 2 1 10 4 '(list (items ("a"))))"#), "(2 1 10 4)");
    assert_eq!(run(&mut vm, r#"(tty/widget 2 1 10 4 '(list (items ("a")) (block)))"#), "(3 2 8 2)");
    // and the program can draw there, in the same frame
    assert_eq!(
        screen(
            &mut vm,
            r#"(do (tty/clear)
                   (let inside (tty/widget 0 0 9 3 '(block (title "w"))))
                   (tty/put (car inside) (cadr inside) "by hand"))"#
        )[..3],
        ["┌w──────┐", "│by hand│", "└───────┘"]
    );
}

#[test]
fn paragraph() {
    let mut vm = machine(12, 4);
    assert_eq!(
        screen(&mut vm, r#"(tty/widget 0 0 12 4 '(paragraph (text "the quick brown fox jumps") (wrap #true)))"#),
        ["the quick", "brown fox", "jumps", ""]
    );
    assert_eq!(
        screen(&mut vm, r#"(tty/clear) (tty/widget 0 0 12 4 (list :paragraph (list :text (list "one" 2 :three))))"#),
        ["one", "2", "three", ""]
    );
    assert_eq!(screen(&mut vm, "(tty/clear) (tty/widget 0 0 12 4 '(paragraph (text ())))"), ["", "", "", ""]);
    assert_eq!(
        screen(
            &mut vm,
            r#"(tty/clear) (tty/widget 0 0 12 2 '(paragraph (text ("a" "b" "c" "d")) (scroll 2) (align right)))"#
        ),
        ["           c", "           d", "", ""]
    );
}

#[test]
fn list() {
    let mut vm = machine(10, 4);
    let lines = screen(
        &mut vm,
        r#"(tty/widget 0 0 10 4 '(list (items ("ant" "bee" "cat")) (selected 1) (highlight-symbol "> ")))"#,
    );
    assert_eq!(lines, ["  ant", "> bee", "  cat", ""]);
    assert!(tty::test_style(&mut vm, 3, 1).add_modifier.contains(Modifier::REVERSED));
    assert!(!tty::test_style(&mut vm, 3, 0).add_modifier.contains(Modifier::REVERSED));
}

#[test]
fn a_list_scrolls_to_keep_the_selection_in_view() {
    let mut vm = machine(6, 3);
    let lines = screen(&mut vm, "(tty/widget 0 0 6 3 (list :list (list :items (range 0 9 1)) (list :selected 7)))");
    assert_eq!(lines, ["5", "6", "7"]);
}

#[test]
fn table() {
    let mut vm = machine(20, 4);
    let lines = screen(
        &mut vm,
        r#"(tty/widget 0 0 20 4
             '(table (header ("name" "age"))
                     (rows (("ada" 36) ("brian" 41)))
                     (widths (8 fill))
                     (selected 1)))"#,
    );
    assert_eq!(lines, ["name     age", "ada      36", "brian    41", ""]);
    assert!(tty::test_style(&mut vm, 0, 0).add_modifier.contains(Modifier::BOLD));
    assert!(tty::test_style(&mut vm, 0, 2).add_modifier.contains(Modifier::REVERSED));
}

#[test]
fn gauge_sparkline_and_tabs() {
    let mut vm = machine(10, 3);
    let lines = screen(
        &mut vm,
        r#"(tty/widget 0 0 10 1 '(gauge (ratio 0.5) (label "half") (gauge-style ((fg green)))))
           (tty/widget 0 1 10 1 '(sparkline (data (0 2 4 8)) (max 8)))
           (tty/widget 0 2 10 1 '(tabs (titles ("a" "b")) (selected 1)))"#,
    );
    assert!(lines[0].contains("half"), "{lines:?}");
    assert_eq!(tty::test_style(&mut vm, 0, 0).fg, Some(Color::Green));
    assert_eq!(lines[1], " ▂▄█");
    assert_eq!(lines[2], " a │ b");
    assert!(tty::test_style(&mut vm, 5, 2).add_modifier.contains(Modifier::REVERSED));
}

#[test]
fn a_gauge_out_of_range_is_clamped() {
    let mut vm = machine(10, 1);
    run(&mut vm, "(tty/widget 0 0 10 1 '(gauge (ratio 7)))");
    run(&mut vm, "(tty/widget 0 0 10 1 '(gauge (ratio -1)))");
}

#[test]
fn a_widget_is_cut_off_at_the_edge_of_the_screen() {
    // It is drawn at its full size and what does not fit is not shown; the
    // space inside it is reported as if all of it were there.
    let mut vm = machine(8, 3);
    assert_eq!(run(&mut vm, "(tty/widget 5 1 10 10 '(block))"), "(6 2 8 8)");
    assert_eq!(run(&mut vm, "(tty/widget -3 -3 6 5 '(block))"), "(-2 -2 4 3)");
    assert_eq!(run(&mut vm, "(tty/widget 50 50 5 5 '(block))"), "(51 51 3 3)");
    assert_eq!(run(&mut vm, "(tty/widget 0 0 0 0 '(block))"), "(0 0 0 0)");
    assert_eq!(screen(&mut vm, "(tty/clear) (tty/widget 5 1 10 10 '(block))"), ["", "     ┌──", "     │"]);
    assert_eq!(screen(&mut vm, "(tty/clear) (tty/widget -2 -1 6 3 '(block (title \"abcd\")))"), ["   │", "───┘", ""]);
}

#[test]
fn mistakes_are_errors_a_program_can_catch() {
    let mut vm = machine(10, 3);
    let out = run(
        &mut vm,
        r#"(defun attempt (description) (try (lambda () (tty/widget 0 0 5 3 description)) cadr))
           (list (attempt '(spinner))
                 (attempt '(block (titel "x")))
                 (attempt '(block (border-type wobbly)))
                 (attempt '(list (items 5)))
                 (attempt '(list (items ("a")) (block (colour red))))
                 (attempt '(gauge (ratio "lots")))
                 (attempt '(table (rows (1 2))))
                 (attempt '(block (style (sparkly))))
                 (attempt "block")
                 (attempt '(block title))
                 (attempt '(table (rows ((1 2))) (widths ((percent 101)))))
                 (try (lambda () (tty/layout :cols 0 0 20 5 '((percent 101)))) cadr)
                 (length (tty/layout :cols 0 0 20 5 '((percent 100)))))"#,
    );
    // More than all of the width used to reach an assertion in the table
    // widget, which ended the program: nothing could catch it.
    assert_eq!(
        out,
        "(unknown-widget unknown-widget-option bad-border-type widget-option-wants-a-list \
         unknown-widget-option widget-option-wants-a-number table-row-is-not-a-list bad-style \
         bad-widget bad-widget-option bad-size bad-size 1)"
    );
}

#[test]
fn positions_far_off_the_screen_are_only_off_the_screen() {
    // At the far end of the range, adding an origin to a position
    // overflowed: a panic, in a build that checks.
    let mut vm = machine(6, 2);
    let far = "9000000000000000000";
    let lines = screen(
        &mut vm,
        &format!(
            "(do (tty/put 0 0 \"kept\")
                 (tty/view {far} {far} {far} {far})
                 (tty/put {far} {far} \"x\")
                 (tty/put -{far} -{far} \"x\")
                 (tty/clear {far} {far} {far} {far})
                 (tty/cursor {far} {far})
                 (tty/widget {far} {far} 3 1 '(paragraph (text \"x\")))
                 (tty/view -{far} -{far} {far} {far})
                 (tty/put {far} {far} \"x\")
                 (tty/clear -{far} -{far} {far} {far})
                 (tty/widget -{far} -{far} 3 1 '(paragraph (text \"x\")))
                 (tty/view))"
        ),
    );
    assert_eq!(lines, ["kept", ""]);
}

#[test]
fn widgets_under_gc_stress() {
    let mut vm = machine(14, 5);
    vm.gc_stress = true;
    let lines = screen(
        &mut vm,
        r#"(do (let inside (tty/widget 0 0 14 5 '(block (title "all"))))
               (tty/widget (car inside) (cadr inside) (caddr inside) 3
                   (list :list (list :items (map (lambda (i) (concat "item " i)) (range 1 3 1)))
                               (list :selected 0))))"#,
    );
    assert_eq!(lines, ["┌all─────────┐", "│item 1      │", "│item 2      │", "│item 3      │", "└────────────┘"]);
}
