//! Keeping, showing and changing the source text of definitions.

use slight::Vm;

const FILE: &str = "\
;; one
(defun a () 1)

;;; two, oddly commented
(defun b () (+ (a) 1))

(defun c () (* (b) 10))
";

fn machine() -> Vm {
    let mut vm = Vm::with_prelude();
    vm.out = Box::new(std::io::sink());
    vm.eval_named("f.slight", FILE).unwrap();
    vm
}

fn show(vm: &mut Vm, src: &str) -> String {
    let value = vm.eval_named("t", src).unwrap_or_else(|e| panic!("{e}"));
    vm.show(value)
}

#[test]
fn source_text_is_the_definition_as_written_with_its_comment() {
    let mut vm = machine();
    assert_eq!(show(&mut vm, "(sys/source-text :b)"), r#"";;; two, oddly commented\n(defun b () (+ (a) 1))""#);
    assert_eq!(show(&mut vm, "(sys/source-text :c)"), r#""(defun c () (* (b) 10))""#);
    assert_eq!(show(&mut vm, "(sys/source-text :car)"), r#""(alias car list/car)""#);
    assert_eq!(show(&mut vm, "(sys/source-text :list/car)"), "()");
    assert_eq!(show(&mut vm, "(sys/doc :b)"), r#""two, oddly commented""#);
}

#[test]
fn an_edit_replaces_the_text_and_reload_makes_it_so() {
    let mut vm = machine();
    assert_eq!(show(&mut vm, "(c)"), "20");
    let changed = show(&mut vm, r#"(sys/edit-source :b ";; two, improved\n;; over two lines\n(defun b ()\n    (+ (a) 100))\n")"#);
    assert!(changed.starts_with(r#"("f.slight" ";; one\n(defun a () 1)\n\n;; two, improved\n;; over two lines\n(defun b ()\n    (+ (a) 100))\n\n(defun c ()"#), "{changed}");
    // nothing has been evaluated yet
    assert_eq!(show(&mut vm, "(c)"), "20");
    assert_eq!(show(&mut vm, "(code/reload :b)"), "b");
    assert_eq!(show(&mut vm, "(c)"), "1010");
    assert_eq!(show(&mut vm, "(sys/doc :b)"), r#""two, improved\nover two lines""#);
}

#[test]
fn definitions_after_an_edit_are_still_found_where_they_are() {
    let mut vm = machine();
    show(&mut vm, r#"(sys/edit-source :a ";; one\n;; and a bit\n;; more\n(defun a ()\n    1)")"#);
    assert_eq!(
        show(&mut vm, "(list (cadr (sys/source :a)) (cadr (sys/source :b)) (cadr (sys/source :c)))"),
        "(4 8 10)"
    );
    assert_eq!(show(&mut vm, "(sys/source-text :c)"), r#""(defun c () (* (b) 10))""#);
    // and a shorter one moves them back
    show(&mut vm, r#"(sys/edit-source :a "(defun a () 1)")"#);
    assert_eq!(show(&mut vm, "(list (cadr (sys/source :b)) (cadr (sys/source :c)))"), "(4 6)");
    // each can still be edited in turn
    show(&mut vm, r#"(sys/edit-source :c "(defun c () :changed)")"#);
    show(&mut vm, "(code/reload :c)");
    assert_eq!(show(&mut vm, "(c)"), "changed");
    assert_eq!(show(&mut vm, "(sys/source-text :b)"), r#"";;; two, oddly commented\n(defun b () (+ (a) 1))""#);
}

#[test]
fn text_that_is_not_a_definition_of_the_name_is_refused() {
    let mut vm = machine();
    let attempts = show(
        &mut vm,
        r#"(defun attempt (name text) (try (lambda () (sys/edit-source name text)) cadr))
           (list (attempt :b "(defun other () 1)")
                 (attempt :b "(+ 1 2)")
                 (attempt :b "")
                 (attempt :b "; only a comment")
                 (attempt :b "(defun b (")
                 (attempt :list/car "(defun list/car (x) x)")
                 (attempt :never-defined "(defun never-defined () 1)")
                 (attempt "b" "(defun b () 1)"))"#,
    );
    assert_eq!(
        attempts,
        "(not-a-definition-of not-a-definition-of not-a-definition not-a-definition syntax no-source no-source not-a-symbol)"
    );
    // and nothing was changed
    assert_eq!(show(&mut vm, "(sys/source-text :b)"), r#"";;; two, oddly commented\n(defun b () (+ (a) 1))""#);
}

#[test]
fn a_reloaded_definition_reports_the_right_lines_in_a_trace() {
    let mut vm = machine();
    show(&mut vm, r#"(sys/edit-source :b ";; two\n;; taller now\n(defun b ()\n    (+ 1\n       (car (a))))")"#);
    show(&mut vm, "(code/reload :b)");
    let error = vm.eval_named("t", "(c)").unwrap_err();
    let lines: Vec<&str> = error.lines().map(str::trim).collect();
    // c was not reloaded, but it has moved down the file, and says so
    assert_eq!(
        lines,
        ["unhandled: (error not-a-pair 1)", "in b (f.slight:8)", "in b (f.slight:7)", "in c (f.slight:10)"]
    );
}

#[test]
fn a_process_in_a_loop_picks_up_a_reloaded_function() {
    let mut vm = machine();
    let out = show(
        &mut vm,
        r#"(defun server ()
             (let from (proc/recv))
             (proc/send from (a))
             (server))
           (proc/run (lambda ()
             (let s (fork (server)))
             (proc/send s (proc/self))
             (let before (proc/recv))
             (sys/edit-source :a "(defun a () :new)")
             (code/reload :a)
             (proc/send s (proc/self))
             (list before (proc/recv))))"#,
    );
    assert_eq!(out, "(1 new)");
}

#[test]
fn an_alias_follows_a_reloaded_definition() {
    let mut vm = machine();
    show(&mut vm, "(alias first-one a)");
    show(&mut vm, r#"(sys/edit-source :a "(defun a () 99)")"#);
    show(&mut vm, "(code/reload :a)");
    assert_eq!(show(&mut vm, "(first-one)"), "99");
}

#[test]
fn text_loaded_from_a_string_can_be_edited_too() {
    let mut vm = machine();
    show(&mut vm, r#"(code/load "(typed)" ";; made by hand\n(defun typed-in () 1)")"#);
    assert_eq!(show(&mut vm, "(car (sys/source :typed-in))"), r#""(typed)""#);
    show(&mut vm, r#"(sys/edit-source :typed-in "(defun typed-in () 2)")"#);
    show(&mut vm, "(code/reload :typed-in)");
    assert_eq!(show(&mut vm, "(list (typed-in) (sys/source-text :typed-in))"), r#"(2 "(defun typed-in () 2)")"#);
}

#[test]
fn dict_with_changes_several_keys() {
    let mut vm = machine();
    assert_eq!(
        show(&mut vm, "(do (let d (dict/with () :a 1 :b 2 :a 3)) (list (dict/get d :a 0) (dict/get d :b 0) (dict/keys (dict/with d))))"),
        "(3 2 (a b))"
    );
}
