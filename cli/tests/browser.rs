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
    run_browser_on("shapes.slight", cols, rows, keys, quit)
}

/// `file` is the name PROGRAM is loaded under. If it is a path to a real
/// file, the program is read from it, and the browser can save to it.
fn run_browser_on(file: &str, cols: u16, rows: u16, keys: &[&str], quit: bool) -> Vec<String> {
    run_browser_from(file, std::path::Path::new(file).exists(), cols, rows, keys, quit)
}

/// With `from_disk`, the program is read from `file`, as the command does
/// with a file it is given. Without, PROGRAM is loaded under that name, as
/// a library built into the program is.
fn run_browser_from(file: &str, from_disk: bool, cols: u16, rows: u16, keys: &[&str], quit: bool) -> Vec<String> {
    let mut vm = Vm::with_prelude();
    vm.out = Box::new(std::io::sink());
    tty::install(&mut vm, Mode::Test(cols, rows));
    if from_disk {
        vm.eval_file(file, &std::fs::read_to_string(file).unwrap()).unwrap();
    } else {
        vm.eval_named(file, PROGRAM).unwrap();
    }
    let keyboard = tty::events(&mut vm);
    for key in keys {
        match (key.strip_prefix(' '), key.strip_prefix("ctrl-")) {
            (Some(text), _) => text.chars().for_each(|c| keyboard.send(tty::key(&c.to_string(), true, &[]))),
            (_, Some(letter)) => keyboard.send(tty::key(letter, true, &["ctrl"])),
            _ => keyboard.send(tty::key(key, false, &[])),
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
    let scrolled = browse(100, 30, &scrolled_keys);
    assert_eq!(source(&scrolled), ["(defun- shape/secret (x) x)"]);
    assert!(unscrolled.contains("(defun- shape/secret (x) x)"), "{unscrolled}");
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
    assert_eq!(show(&mut vm, "(member? :list/append (sys/users :list/foldr))"), "#t");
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

#[test]
fn an_effect_nothing_handles_ends_the_evaluation_and_not_the_browser() {
    // It used to be performed outside the scheduler, where nothing handles
    // anything, and that ended the program. Now the evaluation dies of it,
    // says so, and is no longer shown as running.
    let mut keys = TO_INPUT.to_vec();
    keys.extend([" (perform (list :no-such-effect))", "enter", " (+ 1 2)", "enter"]);
    let screen = session(100, 30, &keys);
    let lines = transcript(&screen);
    assert!(lines.iter().any(|line| line.ends_with("died: (error unhandled (no-such-effect))")), "{lines:?}");
    assert_eq!(lines[lines.len() - 2..], ["> (+ 1 2)", "= 3"]);
    assert!(text(&screen).contains("┌Transcript─"), "{screen:#?}");
}

#[test]
fn an_evaluation_that_ends_without_a_result_is_not_left_running() {
    let mut keys = TO_INPUT.to_vec();
    keys.extend([" (proc/kill (proc/self))", "enter", " (+ 1 2)", "enter"]);
    let screen = session(100, 30, &keys);
    assert_eq!(transcript(&screen), ["> (proc/kill (proc/self))", "> (+ 1 2)", "= 3"]);
    assert!(text(&screen).contains("┌Transcript─"), "{screen:#?}");
}

#[test]
fn a_run_inside_an_evaluation_leaves_the_keys_alone() {
    // The line calls proc/run itself. While that inner scheduler waited
    // for its sleep it was handed the key the browser was waiting for, and
    // dropped it: no key was ever read again.
    let mut keys = TO_INPUT.to_vec();
    keys.extend([" (proc/run (lambda () (io/sleep 30) :inner))", "enter", " (+ 1 2)", "enter"]);
    let screen = session(100, 30, &keys);
    assert_eq!(
        transcript(&screen),
        ["> (proc/run (lambda () (io/sleep 30) :inner))", "= inner", "> (+ 1 2)", "= 3"]
    );
}

#[test]
fn a_class_and_a_generic_function_say_what_they_are() {
    let mut vm = Vm::with_prelude();
    tty::install(&mut vm, Mode::Test(10, 10));
    vm.eval_named(
        "pets.slight",
        "(defrecord pet/any () (name))
         (defrecord pet/dog (pet/any) (tricks))
         (defgeneric pet/speak (p))
         (defmethod pet/speak ((p pet/dog)) :woof)
         (defmethod pet/speak (p) :nothing)",
    )
    .unwrap();
    let kinds = vm.eval_str("(list (browser/kind :pet/dog) (browser/kind :pet/speak))").unwrap();
    assert_eq!(
        vm.show(kinds),
        r#"("a class of records: pet/dog < pet/any < record < any" "a generic function, with methods for (pet/dog), (any)")"#
    );
}

// -- editing ------------------------------------------------------------------

/// A copy of PROGRAM in a real file, so that the browser can save to it.
fn program_file(name: &str) -> String {
    let path = std::env::temp_dir().join(format!("slight-browser-{}-{name}.slight", std::process::id()));
    std::fs::write(&path, PROGRAM).unwrap();
    path.to_str().unwrap().to_string()
}

/// Keys that choose a name and start editing its source.
fn editing(name: &str) -> Vec<&'static str> {
    let mut keys = to_name(name);
    keys.extend(["right", "right", "enter"]);
    keys
}

/// The lines inside the Source pane.
fn source(screen: &[String]) -> Vec<String> {
    let bottom = screen.iter().position(|line| line.starts_with("┌Transcript")).unwrap();
    let top = screen[..bottom].iter().rposition(|line| line.starts_with('┌')).unwrap();
    screen[top + 1..bottom - 1]
        .iter()
        .map(|line| line.trim_matches('│').trim_end().to_string())
        .filter(|line| !line.is_empty())
        .collect()
}

#[test]
fn enter_on_the_source_opens_an_editor() {
    let screen = browse(100, 40, &editing("area"));
    let all = text(&screen);
    assert!(all.contains("┌editing area"), "{all}");
    assert!(all.contains("ctrl-s accepts   escape cancels"), "{all}");
    // exactly the text of the file, comment and all
    assert_eq!(
        source(&screen),
        [";; (area w h) is the area of a rectangle.", ";; Both sides are in the same unit.", "(defun area (w h)", "    (* w h))"]
    );
}

#[test]
fn an_accepted_edit_takes_effect_and_is_saved() {
    let file = program_file("accept");
    let mut keys = editing("area");
    // on the last line, replace (* w h)) with (+ w h))
    keys.extend(["page-down", "end"]);
    keys.extend(std::iter::repeat_n("backspace", 8));
    keys.extend([" (+ w h))", "ctrl-s"]);
    // then ask for something that calls it: shape/square is unchanged, and
    // must see the new area
    // (saving waits on the disk, so let the session end itself)
    keys.extend(["tab", " (shape/square 5)", "enter", QUIT_SOON, "enter"]);
    let screen = run_browser_on(&file, 100, 40, &keys, false);
    let lines = transcript(&screen);
    assert!(lines[0].starts_with("accepted area, saved to slight-browser-"), "{lines:?}");
    assert_eq!(lines[1..], ["> (shape/square 5)", "= 10"]);
    // the editor has closed and the pane shows the new definition
    assert!(text(&screen).contains("┌area: a function"), "{screen:#?}");
    assert!(source(&screen).contains(&"    (+ w h))".to_string()), "{screen:#?}");

    let saved = std::fs::read_to_string(&file).unwrap();
    assert_eq!(saved, PROGRAM.replace("(* w h))", "(+ w h))"));
    std::fs::remove_file(file).unwrap();
}

#[test]
fn a_longer_definition_moves_the_ones_after_it() {
    let file = program_file("longer");
    let mut keys = editing("area");
    // add two lines of comment at the top
    keys.extend([" ;; an extra line", "enter", " ;; and another", "enter", "ctrl-s"]);
    run_browser_on(&file, 100, 40, &keys, true);
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(saved.contains(";; an extra line\n;; and another\n;; (area w h) is the area of a rectangle."), "{saved}");

    // load the saved file afresh: everything after it is where it says
    let mut vm = Vm::with_prelude();
    tty::install(&mut vm, Mode::Test(10, 10));
    vm.eval_named(&file, &saved).unwrap();
    let v = vm.eval_str("(list (cadr (sys/source :area)) (cadr (sys/source :shape/square)) (shape/square 3))").unwrap();
    assert_eq!(vm.show(v), "(6 12 9)");
    std::fs::remove_file(file).unwrap();
}

#[test]
fn escape_gives_up_the_changes() {
    let file = program_file("escape");
    let mut keys = editing("area");
    keys.extend([" garbage ", "escape", "tab", " (area 2 3)", "enter"]);
    let screen = run_browser_on(&file, 100, 40, &keys, true);
    assert_eq!(transcript(&screen), ["> (area 2 3)", "= 6"]);
    assert!(text(&screen).contains("┌area: a function"), "{screen:#?}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), PROGRAM);
    std::fs::remove_file(file).unwrap();
}

#[test]
fn text_that_will_not_do_is_refused_and_the_editor_stays() {
    let file = program_file("refuse");
    // unbalanced
    let mut keys = editing("area");
    keys.extend(["page-down", "end", "backspace", "ctrl-s"]);
    let screen = run_browser_on(&file, 100, 40, &keys, true);
    assert!(transcript(&screen)[0].starts_with("! not accepted: (syntax"), "{screen:#?}");
    assert!(text(&screen).contains("┌editing area"), "{screen:#?}");

    // a definition of something else
    let mut keys = editing("area");
    keys.extend(["down", "down", "end"]);
    keys.extend(std::iter::repeat_n("left", 6));
    keys.extend([" x", "ctrl-s"]); // (defun areax (w h)
    let screen = run_browser_on(&file, 100, 40, &keys, true);
    assert_eq!(transcript(&screen), ["! not accepted: (not-a-definition-of area)"]);
    assert!(text(&screen).contains("┌editing area"), "{screen:#?}");

    // something more after the definition, which would go into the file
    // without ever being read
    let mut keys = editing("shape/unit");
    keys.extend(["end", " (define other 2)", "ctrl-s"]);
    let screen = run_browser_on(&file, 100, 40, &keys, true);
    assert_eq!(transcript(&screen), ["! not accepted: (text-after-definition \"(define other 2)\")"]);
    assert!(text(&screen).contains("┌editing shape/unit"), "{screen:#?}");

    assert_eq!(std::fs::read_to_string(&file).unwrap(), PROGRAM);
    std::fs::remove_file(file).unwrap();
}

#[test]
fn an_edit_that_fails_when_evaluated_changes_nothing() {
    // (define shape/unit (car 5)) reads, and defines the right name, but
    // cannot be evaluated. The old definition is still the one running, so
    // its text must still be the one remembered: the editor opened again
    // shows it, and a later save writes it.
    let file = program_file("rejected");
    let mut keys = editing("shape/unit");
    keys.extend(["end", "backspace", "backspace", " (car 5))", "ctrl-s"]);
    // give up, open the editor again, and make a change that will do
    keys.extend(["escape", "enter", "end", "backspace", "backspace", " 7)", "ctrl-s"]);
    let screen = run_browser_on(&file, 100, 40, &keys, true);
    let lines = transcript(&screen);
    assert_eq!(lines[0], "! not accepted: (not-a-pair 5)");
    assert!(lines[1].starts_with("accepted shape/unit, saved to slight-browser-"), "{lines:?}");
    assert_eq!(source(&screen), ["(define shape/unit 7)"]);
    let saved = std::fs::read_to_string(&file).unwrap();
    assert_eq!(saved, PROGRAM.replace("(define shape/unit 1)", "(define shape/unit 7)"));
    std::fs::remove_file(file).unwrap();
}

#[test]
fn a_library_is_not_saved_over_a_file_of_its_name() {
    // PROGRAM loaded under a name, as Prelude is, while a file of that
    // name exists and belongs to somebody else. Whether to save used to be
    // decided by whether such a file could be read.
    let file = program_file("library");
    std::fs::write(&file, "somebody's notes\n").unwrap();
    let mut keys = editing("shape/unit");
    keys.extend(["end", "backspace", "backspace", " 7)", "ctrl-s"]);
    let screen = run_browser_from(&file, false, 100, 40, &keys, true);
    let lines = transcript(&screen);
    assert!(lines[0].starts_with("accepted shape/unit, not saved: "), "{lines:?}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "somebody's notes\n");
    std::fs::remove_file(file).unwrap();
}

#[test]
fn a_builtin_cannot_be_edited() {
    let mut keys = to_name("dict/del");
    keys.extend(["right", "right", "enter"]);
    let screen = browse(100, 40, &keys);
    assert_eq!(transcript(&screen), ["dict/del is built into the interpreter: there is no source to edit"]);
    assert!(!text(&screen).contains("┌editing"), "{screen:#?}");
}

#[test]
fn what_is_not_in_a_file_is_changed_but_not_saved() {
    // PROGRAM loaded under a name that is not a file
    let mut keys = editing("shape/unit");
    keys.extend(["end", "backspace", "backspace", " 7)", "ctrl-s", "tab", " shape/unit", "enter", QUIT_SOON, "enter"]);
    let screen = run_browser(100, 40, &keys, false);
    assert_eq!(
        transcript(&screen),
        ["accepted shape/unit, not saved: shapes.slight is not a file", "> shape/unit", "= 7"]
    );
}

#[test]
fn editing_an_alias_edits_what_it_stands_for() {
    let keys = editing("inc");
    let all = text(&browse(100, 40, &keys));
    assert!(all.contains("┌editing math/inc"), "{all}");
    assert!(all.contains("(defun math/inc (n) (math/+ n 1))"), "{all}");
}

#[test]
fn keys_mean_editing_while_the_editor_is_open() {
    // q, tab and the arrows belong to the editor, not to the browser
    let mut keys = editing("shape/unit");
    keys.extend(["end", " q", "tab", "left", "left"]);
    let screen = browse(100, 40, &keys);
    assert!(text(&screen).contains("┌editing shape/unit"), "{screen:#?}");
    assert_eq!(source(&screen), ["(define shape/unit 1)q"]);
}
