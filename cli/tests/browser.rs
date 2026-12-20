//! The documentation browser, driven by scripted keys on an in-memory screen.

use slight::io::Done;
use slight::Vm;
use slight_cli::tty::{self, Mode};

const PROGRAM: &str = r#"
;; (area w h) is the area of a rectangle.
;; Both sides are in the same unit.
(defun area (w h)
    (* w h))

(defun- shape/secret (x) x)

;; (shape/square n) is the area of a square of side n.
(defun shape/square (n) (area n n))

(define shape/unit 1)
"#;

/// Load PROGRAM, open the browser, press the keys, and give the screen as
/// it was before the final q.
fn browse(cols: u16, rows: u16, keys: &[&str]) -> Vec<String> {
    let mut vm = Vm::with_prelude();
    vm.out = Box::new(std::io::sink());
    tty::install(&mut vm, Mode::Test(cols, rows));
    vm.eval_named("shapes.slight", PROGRAM).unwrap();
    let keyboard = tty::events(&mut vm);
    for key in keys {
        keyboard.send(tty::key(key, false, &[]));
    }
    // an ignored key, so the last frame drawn is the one we want
    keyboard.send(Done::List(vec![Done::Symbol("key".into()), Done::Symbol("f12".into())]));
    keyboard.send(tty::key("q", true, &[]));
    // keep the screen open after the browser returns, to read it
    let source = tty::BROWSER.replace("(tty/with (lambda ()", "((lambda (thunk) (tty/open) (thunk)) (lambda ()");
    vm.eval_named("Browser", &source).unwrap();
    let value = vm.eval_named("t", "(browser/run)").unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(vm.show(value), "done");
    tty::test_screen(&mut vm)
}

fn text(screen: &[String]) -> String {
    screen.join("\n")
}

/// Keys that move the namespace selection down to `name`, then into Names.
fn to_namespace(screen: &[String], name: &str) -> Vec<&'static str> {
    let row = screen.iter().position(|line| line.starts_with(&format!("│{name} "))).expect("namespace is listed");
    let mut keys = vec!["down"; row - 1];
    keys.push("right");
    keys
}

#[test]
fn opens_on_the_top_level_names() {
    let screen = browse(100, 30, &[]);
    assert!(screen[0].starts_with("┌Namespaces"), "{screen:#?}");
    assert!(screen[1].starts_with("│(top)"), "{screen:#?}");
    let all = text(&screen);
    // those that fit in the pane; the rest scroll into view
    for namespace in ["browser", "cmp", "code", "ctl", "dict", "err", "io", "list"] {
        assert!(all.contains(&format!("│{namespace} ")), "no {namespace} in\n{all}");
    }
}

#[test]
fn shows_a_function_with_its_comment_and_source() {
    let first = browse(100, 40, &[]);
    let mut keys = to_namespace(&first, "shape");
    keys.push("down"); // past "- secret" to "square"
    let screen = browse(100, 40, &keys);
    let all = text(&screen);
    assert!(all.contains("- secret"), "private names are marked\n{all}");
    assert!(all.contains("┌shape/square: a function, shapes.slight:10"), "{all}");
    assert!(all.contains(";; (shape/square n) is the area of a square of side n."), "{all}");
    assert!(all.contains("(defun shape/square (n) (area n n))"), "{all}");
}

#[test]
fn shows_private_names_and_values() {
    let first = browse(100, 40, &[]);
    let keys = to_namespace(&first, "shape");
    let all = text(&browse(100, 40, &keys));
    assert!(all.contains("┌shape/secret: a function, private, shapes.slight:7"), "{all}");
    assert!(all.contains("(defun- shape/secret (x) x)"), "{all}");

    let mut keys = to_namespace(&first, "shape");
    keys.extend(["down", "down"]);
    let all = text(&browse(100, 40, &keys));
    assert!(all.contains("┌shape/unit: a value: num, shapes.slight:12"), "{all}");
    assert!(all.contains("(define shape/unit 1)"), "{all}");
}

#[test]
fn shows_a_builtin_by_its_usage_and_description() {
    let first = browse(100, 40, &[]);
    let keys = to_namespace(&first, "dict");
    let all = text(&browse(100, 40, &keys));
    assert!(all.contains("┌dict/del: a builtin function, built in"), "{all}");
    assert!(all.contains("(dict/del dict key)"), "{all}");
    assert!(all.contains("A dictionary like dict but without key."), "{all}");
}

#[test]
fn an_alias_shows_what_it_stands_for() {
    // (top) is first; its names are sorted, so find "map" by walking down
    let mut vm = Vm::with_prelude();
    tty::install(&mut vm, Mode::Test(10, 10));
    let v = vm
        .eval_str(
            "(defun count-before (target names n) (if (eq? (car names) target) n (count-before target (cdr names) (inc n))))
             (count-before :map (grep (lambda (n) (<= (str/index-of (str/concat n) \"/\") 0)) (sys/globals)) 0)",
        )
        .unwrap();
    let downs: usize = vm.show(v).parse().unwrap();
    let mut keys = vec!["right"];
    keys.extend(std::iter::repeat_n("down", downs));
    let all = text(&browse(100, 40, &keys));
    assert!(all.contains("┌map = list/map: a function, Prelude:"), "{all}");
    assert!(all.contains(";; (list/map f lst) is the list of (f x) for each item."), "{all}");
    assert!(all.contains("(defun list/map (f lst)"), "{all}");
}

#[test]
fn a_users_own_top_level_function_is_under_top() {
    // names sort by character code, so symbols and capitals come first;
    // walk down to it
    let mut vm = Vm::with_prelude();
    tty::install(&mut vm, Mode::Test(10, 10));
    vm.eval_named("shapes.slight", PROGRAM).unwrap();
    let v = vm
        .eval_str(
            "(defun count-before (target names n) (if (eq? (car names) target) n (count-before target (cdr names) (inc n))))
             (count-before :area (grep (lambda (n) (<= (str/index-of (str/concat n) \"/\") 0)) (sys/globals)) 0)",
        )
        .unwrap();
    let downs: usize = vm.show(v).parse().unwrap();
    let mut keys = vec!["right"];
    keys.extend(std::iter::repeat_n("down", downs));
    let all = text(&browse(100, 40, &keys));
    assert!(all.contains("  area"), "{all}");
    assert!(all.contains(";; (area w h) is the area of a rectangle."), "{all}");
    assert!(all.contains(";; Both sides are in the same unit."), "{all}");
    assert!(all.contains("┌area: a function, shapes.slight:4"), "{all}");
    assert!(all.contains("┌Used by (1)"), "{all}");
    assert!(all.contains("│shape/square"), "{all}");
}

#[test]
fn the_source_scrolls() {
    // browser/draw is long; scroll it from the Names pane with page-down
    let keys = to_name("browser/draw");
    let mut scrolled = keys.clone();
    scrolled.push("page-down");
    let before = text(&browse(100, 16, &keys));
    let after = text(&browse(100, 16, &scrolled));
    assert_ne!(before, after);
    assert!(before.contains("(defun- browser/draw (st)"), "{before}");
    assert!(!after.contains("(defun- browser/draw (st)"), "{after}");
}

#[test]
fn the_source_cannot_be_scrolled_past_its_end() {
    let first = browse(100, 40, &[]);
    let mut keys = to_name("browser/draw");
    // far more page-downs than browser/draw has pages
    keys.extend(std::iter::repeat_n("page-down", 50));
    let screen = browse(100, 16, &keys);
    // the last line of the definition sits on the last row of the pane
    let last_row = &screen[screen.len() - 3];
    assert!(last_row.contains("(tty/flush))"), "{screen:#?}");
    assert!(screen[screen.len() - 2].starts_with('└'), "{screen:#?}");

    // a short definition does not scroll at all
    let keys = to_namespace(&first, "shape");
    let unscrolled = text(&browse(100, 30, &keys));
    let mut scrolled_keys = keys.clone();
    scrolled_keys.extend(["tab", "tab", "down", "down", "page-down"]);
    let scrolled = text(&browse(100, 30, &scrolled_keys));
    assert!(scrolled.contains("(defun- shape/secret (x) x)"), "{scrolled}");
    assert_eq!(unscrolled, scrolled);
}

/// Keys that choose any name, by asking the browser's own index where it is.
fn to_name(name: &str) -> Vec<&'static str> {
    let mut vm = Vm::with_prelude();
    tty::install(&mut vm, Mode::Test(10, 10));
    vm.eval_named("shapes.slight", PROGRAM).unwrap();
    let place = vm.eval_str(&format!("(browser/locate :{name} (browser/index) 0)")).unwrap();
    let place = vm.show(place); // "(ns . name)"
    let numbers: Vec<usize> =
        place.trim_matches(|c| c == '(' || c == ')').split(" . ").map(|n| n.parse().unwrap()).collect();
    let mut keys = vec!["down"; numbers[0]];
    keys.push("right");
    keys.extend(std::iter::repeat_n("down", numbers[1]));
    keys
}

/// Keys that choose `name` under (top), from a fresh browser.
fn to_top_level(name: &str) -> Vec<&'static str> {
    let mut vm = Vm::with_prelude();
    tty::install(&mut vm, Mode::Test(10, 10));
    vm.eval_named("shapes.slight", PROGRAM).unwrap();
    let v = vm
        .eval_str(&format!(
            "(defun count-before (target names n) (if (eq? (car names) target) n (count-before target (cdr names) (inc n))))
             (count-before :{name} (grep (lambda (n) (<= (str/index-of (str/concat n) \"/\") 0)) (sys/globals)) 0)"
        ))
        .unwrap();
    let downs: usize = vm.show(v).parse().unwrap();
    let mut keys = vec!["right"];
    keys.extend(std::iter::repeat_n("down", downs));
    keys
}

#[test]
fn enter_goes_to_a_user_and_backspace_comes_back() {
    // area is used by shape/square
    let mut keys = to_top_level("area");
    let at_area = text(&browse(100, 40, &keys));
    assert!(at_area.contains("┌area: a function"), "{at_area}");
    assert!(!at_area.contains("backspace goes back"), "{at_area}");

    // enter does nothing until the Used by pane has the keys
    keys.push("enter");
    assert_eq!(text(&browse(100, 40, &keys)), at_area);

    keys.extend(["right", "enter"]);
    let at_square = text(&browse(100, 40, &keys));
    assert!(at_square.contains("┌shape/square: a function, shapes.slight:10"), "{at_square}");
    assert!(at_square.contains("(defun shape/square (n) (area n n))"), "{at_square}");
    assert!(at_square.contains("- secret"), "the other columns follow\n{at_square}");
    assert!(at_square.contains("nothing that is loaded"), "{at_square}");
    assert!(at_square.contains("backspace goes back"), "{at_square}");

    // enter with nothing to go to stays put
    keys.push("enter");
    assert_eq!(text(&browse(100, 40, &keys)), at_square);

    keys.push("backspace");
    let back = text(&browse(100, 40, &keys));
    assert!(back.contains("┌area: a function"), "{back}");
    assert!(!back.contains("backspace goes back"), "{back}");

    // and with nowhere to go back to, backspace does nothing
    keys.push("backspace");
    assert_eq!(text(&browse(100, 40, &keys)), back);
}

#[test]
fn a_chain_of_users_can_be_followed() {
    // from math/dec, two definitions up through its users, and back again
    let mut keys = to_name("math/dec");
    let start = text(&browse(100, 40, &keys));
    assert!(start.contains("┌math/dec: a function"), "{start}");
    keys.extend(["right", "enter", "enter"]);
    let two_up = text(&browse(100, 40, &keys));
    assert!(!two_up.contains("┌math/dec:"), "{two_up}");
    keys.extend(["backspace", "backspace"]);
    let back = text(&browse(100, 40, &keys));
    assert!(back.contains("┌math/dec: a function"), "{back}");
    assert!(!back.contains("backspace goes back"), "{back}");
}

#[test]
fn about_lists_what_uses_a_name() {
    let mut vm = Vm::with_prelude();
    vm.eval_named("shapes.slight", PROGRAM).unwrap();
    let show = |vm: &mut Vm, src: &str| {
        let v = vm.eval_str(src).unwrap();
        vm.show(v)
    };
    assert_eq!(show(&mut vm, "(sys/users :area)"), "(shape/square)");
    assert_eq!(show(&mut vm, "(sys/users :shape/square)"), "()");
    // through an alias, and not counting the alias itself
    assert_eq!(show(&mut vm, "(member? :list/map (sys/users :list/foldr))"), "#t");
    assert_eq!(show(&mut vm, "(member? :foldr (sys/users :list/foldr))"), "#f");
    // a mention in a string or a comment is not a use
    vm.eval_named("more.slight", "(defun talks () \"area\") ; area\n(defun uses () (area 1 2))").unwrap();
    assert_eq!(show(&mut vm, "(sys/users :area)"), "(shape/square uses)");
}

#[test]
fn survives_a_small_screen_and_running_off_either_end() {
    let keys: Vec<&str> = std::iter::repeat_n("up", 5)
        .chain(std::iter::repeat_n("down", 60))
        .chain(["right", "right", "right", "left", "tab", "tab", "tab"])
        .chain(std::iter::repeat_n("down", 400))
        .chain(std::iter::repeat_n("page-up", 3))
        .collect();
    browse(30, 8, &keys);
    browse(100, 30, &keys);
}
