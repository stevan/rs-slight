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

/// As `browse`, but a key that starts with a space is text to type.
///
/// Nothing here waits on the clock. Every key is queued before the browser
/// starts, and a line that is entered is evaluated within a turn or two of
/// the scheduler, long before the keys after it are reached.
fn session(cols: u16, rows: u16, keys: &[&str]) -> Vec<String> {
    run_browser(cols, rows, keys, true)
}

/// For a session whose last line must be given time to do something: the
/// browser is closed from inside, by a line that sleeps and then sends the
/// browser (process 1) the key that quits it.
const QUIT_SOON: &str = " (do (io/sleep 150) (proc/send 1 '(key \"q\" ctrl)))";

fn run_browser(cols: u16, rows: u16, keys: &[&str], quit: bool) -> Vec<String> {
    let mut vm = Vm::with_prelude();
    vm.out = Box::new(std::io::sink());
    tty::install(&mut vm, Mode::Test(cols, rows));
    vm.eval_named("shapes.slight", PROGRAM).unwrap();
    let keyboard = tty::events(&mut vm);
    for key in keys {
        match key.strip_prefix(' ') {
            Some(text) => text.chars().for_each(|c| keyboard.send(tty::key(&c.to_string(), true, &[]))),
            None => keyboard.send(tty::key(key, false, &[])),
        }
    }
    if quit {
        // an ignored key, so the last frame drawn is the one we want
        keyboard.send(Done::List(vec![Done::Symbol("key".into()), Done::Symbol("f12".into())]));
        keyboard.send(tty::key("q", true, &["ctrl"]));
    }
    // keep the screen open after the browser returns, to read it
    let source = tty::BROWSER.replace("(tty/with (lambda ()", "((lambda (thunk) (tty/open) (thunk)) (lambda ()");
    vm.eval_named("Browser", &source).unwrap();
    let value = vm.eval_named("t", "(browser/run)").unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(vm.show(value), "done");
    tty::test_screen(&mut vm)
}

/// The lines inside the Transcript pane, without their borders.
fn transcript(screen: &[String]) -> Vec<String> {
    let top = screen.iter().position(|line| line.starts_with("┌Transcript")).unwrap();
    screen[top + 1..]
        .iter()
        .take_while(|line| line.starts_with('│'))
        .map(|line| line.trim_matches('│').trim_end().to_string())
        .filter(|line| !line.is_empty() && !line.starts_with("> (do (io/sleep 150)"))
        .collect()
}

/// Load PROGRAM, open the browser, press the keys, and give the screen as
/// it was before the final ctrl-q.
fn browse(cols: u16, rows: u16, keys: &[&str]) -> Vec<String> {
    run_browser(cols, rows, keys, true)
}

fn text(screen: &[String]) -> String {
    screen.join("\n")
}

#[test]
fn opens_on_the_top_level_names() {
    let screen = browse(100, 30, &[]);
    assert!(screen[0].starts_with("┌Namespaces"), "{screen:#?}");
    assert!(screen[1].starts_with("│(top)"), "{screen:#?}");
    let all = text(&screen);
    // those that fit in the pane; the rest scroll into view
    for namespace in ["browser", "cmp", "code", "ctl"] {
        assert!(all.contains(&format!("│{namespace} ")), "no {namespace} in\n{all}");
    }
}

#[test]
fn shows_a_function_with_its_comment_and_source() {
    let keys = to_name("shape/square");
    let screen = browse(100, 40, &keys);
    let all = text(&screen);
    assert!(all.contains("- secret"), "private names are marked\n{all}");
    assert!(all.contains("┌shape/square: a function, shapes.slight:10"), "{all}");
    assert!(all.contains(";; (shape/square n) is the area of a square of side n."), "{all}");
    assert!(all.contains("(defun shape/square (n) (area n n))"), "{all}");
}

#[test]
fn shows_private_names_and_values() {
    let all = text(&browse(100, 40, &to_name("shape/secret")));
    assert!(all.contains("┌shape/secret: a function, private, shapes.slight:7"), "{all}");
    assert!(all.contains("(defun- shape/secret (x) x)"), "{all}");

    let all = text(&browse(100, 40, &to_name("shape/unit")));
    assert!(all.contains("┌shape/unit: a value: num, shapes.slight:12"), "{all}");
    assert!(all.contains("(define shape/unit 1)"), "{all}");
}

#[test]
fn shows_a_builtin_by_its_usage_and_description() {
    let all = text(&browse(100, 40, &to_name("dict/del")));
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
    let mut keys = to_name("browser/draw");
    // far more page-downs than browser/draw has pages
    keys.extend(std::iter::repeat_n("page-down", 50));
    let screen = browse(100, 16, &keys);
    // the last line of the definition sits on the last row of the pane
    let below = screen.iter().position(|line| line.starts_with("┌Transcript")).unwrap();
    assert!(screen[below - 2].contains("(tty/flush))"), "{screen:#?}");
    assert!(screen[below - 1].starts_with('└'), "{screen:#?}");

    // a short definition does not scroll at all
    let keys = to_name("shape/secret");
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
    assert!(!at_area.contains("backspace returns"), "{at_area}");

    // enter does nothing until the Used by pane has the keys
    keys.push("enter");
    assert_eq!(text(&browse(100, 40, &keys)), at_area);

    keys.extend(["right", "enter"]);
    let at_square = text(&browse(100, 40, &keys));
    assert!(at_square.contains("┌shape/square: a function, shapes.slight:10"), "{at_square}");
    assert!(at_square.contains("(defun shape/square (n) (area n n))"), "{at_square}");
    assert!(at_square.contains("- secret"), "the other columns follow\n{at_square}");
    assert!(at_square.contains("nothing that is loaded"), "{at_square}");
    assert!(at_square.contains("backspace returns"), "{at_square}");

    // enter with nothing to go to stays put
    keys.push("enter");
    assert_eq!(text(&browse(100, 40, &keys)), at_square);

    keys.push("backspace");
    let back = text(&browse(100, 40, &keys));
    assert!(back.contains("┌area: a function"), "{back}");
    assert!(!back.contains("backspace returns"), "{back}");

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
    assert!(!back.contains("backspace returns"), "{back}");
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

// -- the input line and the transcript ----------------------------------------

const TO_INPUT: [&str; 4] = ["tab", "tab", "tab", "tab"];

#[test]
fn a_line_typed_is_evaluated_and_shown() {
    let mut keys = TO_INPUT.to_vec();
    keys.extend([" (+ 1 2)", "enter"]);
    let screen = session(100, 30, &keys);
    assert_eq!(transcript(&screen), ["> (+ 1 2)", "= 3"]);
    // and the line is cleared for the next
    assert_eq!(screen[screen.len() - 2], ">");
}

#[test]
fn what_is_printed_comes_before_what_is_given() {
    let mut keys = TO_INPUT.to_vec();
    keys.extend([" (do (print \"one\") (print \"two\") :three)", "enter"]);
    assert_eq!(transcript(&session(100, 30, &keys)), ["> (do (print \"one\") (print \"two\") :three)", "one", "two", "= three"]);
}

#[test]
fn an_error_is_shown_with_where_it_happened() {
    let mut keys = TO_INPUT.to_vec();
    keys.extend([" (shape/square :x)", "enter"]);
    let lines = transcript(&session(100, 30, &keys));
    assert_eq!(lines[0], "> (shape/square :x)");
    assert_eq!(lines[1], "! (error not-a-number x)");
    assert_eq!(lines[2], "     in area (shapes.slight:5)");
    assert!(lines.iter().all(|line| !line.contains("Browser:")), "{lines:?}");
}

#[test]
fn a_mistake_in_the_text_is_an_error_too() {
    let mut keys = TO_INPUT.to_vec();
    keys.extend([" (oops", "enter"]);
    let lines = transcript(&session(100, 30, &keys));
    assert!(lines[1].starts_with("! (error syntax"), "{lines:?}");
}

#[test]
fn a_definition_typed_in_appears_in_the_panes_with_its_source() {
    let mut keys = TO_INPUT.to_vec();
    keys.extend([" (defun shape/cube (n) (* n (shape/square n)))", "enter", " (shape/cube 3)", "enter"]);
    let screen = session(100, 40, &keys);
    assert_eq!(transcript(&screen)[1..], ["= shape/cube", "> (shape/cube 3)", "= 27"]);

    // now walk to it: it is in the shape namespace, defined in "(typed)"
    keys.push("tab"); // from the input line round to Namespaces
    let before = text(&session(100, 40, &keys));
    assert!(!before.contains("┌shape/cube"), "{before}");
    // shape/ sorts where it did, and cube is now its first name
    let place = to_name("shape/secret");
    keys.extend(place);
    let all = text(&session(100, 40, &keys));
    assert!(all.contains("┌shape/cube: a function, (typed):1"), "{all}");
    assert!(all.contains("(defun shape/cube (n) (* n (shape/square n)))"), "{all}");
}

#[test]
fn earlier_lines_can_be_recalled() {
    let mut keys = TO_INPUT.to_vec();
    keys.extend([" (+ 1 1)", "enter", " (+ 2 2)", "enter", "up", "up"]);
    let screen = session(100, 30, &keys);
    assert_eq!(screen[screen.len() - 2], "> (+ 1 1)");
    keys.extend(["down"]);
    let screen = session(100, 30, &keys);
    assert_eq!(screen[screen.len() - 2], "> (+ 2 2)");
    keys.extend(["down", "down"]);
    let screen = session(100, 30, &keys);
    assert_eq!(screen[screen.len() - 2], ">");
    // a recalled line can be run again
    keys.extend(["up", "enter"]);
    let lines = transcript(&session(100, 30, &keys));
    assert_eq!(lines[lines.len() - 2..], ["> (+ 2 2)", "= 4"]);
}

#[test]
fn the_line_can_be_edited() {
    let mut keys = TO_INPUT.to_vec();
    keys.extend([" (+ 1 29)", "left", "backspace", "left", "left", " 4", "home", "delete", " (", "end", "enter"]);
    assert_eq!(transcript(&session(100, 30, &keys)), ["> (+ 14 2)", "= 16"]);
}

#[test]
fn q_is_a_letter_while_typing() {
    let mut keys = TO_INPUT.to_vec();
    keys.extend([" (str/len \"qqq\")", "enter"]);
    assert_eq!(transcript(&session(100, 30, &keys)), ["> (str/len \"qqq\")", "= 3"]);
}

#[test]
fn a_process_started_from_the_line_prints_into_the_transcript_later() {
    let mut keys = TO_INPUT.to_vec();
    keys.extend([" (do (fork (io/sleep 20) (print \"from the background\")) :started)", "enter", QUIT_SOON, "enter"]);
    let lines = transcript(&run_browser(100, 30, &keys, false));
    assert_eq!(lines[1..], ["= started", "from the background"]);
}

#[test]
fn the_browser_stays_alive_while_an_evaluation_waits() {
    // (proc/recv) never returns; the browser still takes keys and quits
    let mut keys = TO_INPUT.to_vec();
    keys.extend([" (proc/recv)", "enter", " (+ 1 1)", "enter", QUIT_SOON, "enter"]);
    let screen = run_browser(100, 30, &keys, false);
    let lines = transcript(&screen);
    assert_eq!(lines[lines.len() - 2..], ["> (+ 1 1)", "= 2"]);
    assert!(text(&screen).contains("┌Transcript (running)"), "{screen:#?}");
}
