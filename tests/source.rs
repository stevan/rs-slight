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

const VALUES: &str = "\
;; the first
(define first 1)

(defun second ()
    (car first))

(defun third () (+ 1 (second)))
";

/// What is remembered of VALUES: each definition's text and line, the
/// whole text of the file (from an edit that changes nothing), and the
/// lines a trace gives for an error two calls down.
fn remembered(vm: &mut Vm) -> (String, String, String) {
    let places = show(
        vm,
        "(list (sys/source-text :first) (sys/source :second) (sys/source :third) first)",
    );
    let file = show(vm, r#"(cadr (sys/edit-source :third "(defun third () (+ 1 (second)))"))"#);
    let trace = vm.eval_named("t", "(third)").unwrap_err();
    (places, file, trace)
}

#[test]
fn an_edit_that_fails_to_evaluate_can_be_put_back() {
    let mut vm = Vm::with_prelude();
    vm.out = Box::new(std::io::sink());
    vm.eval_named("g.slight", VALUES).unwrap();
    let before = remembered(&mut vm);
    assert!(before.2.contains("in second (g.slight:5)") && before.2.contains("in third (g.slight:7)"), "{}", before.2);

    // Text that reads, and is a definition of the right name, but fails
    // when it is evaluated. It is taller than what it replaces, so
    // everything below it has moved.
    show(&mut vm, r#"(sys/edit-source :first ";; the first\n;; made taller\n;; and wrong\n(define first\n    (car 5))")"#);
    assert_eq!(show(&mut vm, "(try (lambda () (code/reload :first)) cadr)"), "not-a-pair");
    assert_eq!(show(&mut vm, "(cadr (sys/source :third))"), "10");
    // The old definition is still the one running. Its text comes back,
    // and everything below is where it was.
    assert_eq!(show(&mut vm, "(sys/undo-edit :first)"), "#t");
    assert_eq!(remembered(&mut vm), before);

    // Text that is refused before anything runs, and is shorter than what
    // it replaces: the lines of the old definition itself must not move.
    show(&mut vm, r#"(sys/edit-source :second "(defun second () (if))")"#);
    assert_eq!(show(&mut vm, "(try (lambda () (code/reload :second)) cadr)"), "syntax");
    assert_eq!(show(&mut vm, "(sys/undo-edit :second)"), "#t");
    assert_eq!(remembered(&mut vm), before);

    // There is one edit to put back, once, and only under its own name.
    assert_eq!(show(&mut vm, "(sys/undo-edit :second)"), "#f");
    show(&mut vm, r#"(sys/edit-source :first "(define first 2)")"#);
    assert_eq!(show(&mut vm, "(sys/undo-edit :second)"), "#f");
    // An edit that is refused puts nothing back of the one before it,
    // which was accepted.
    show(&mut vm, "(code/reload :first)");
    assert_eq!(show(&mut vm, r#"(try (lambda () (sys/edit-source :first "(define first")) cadr)"#), "syntax");
    assert_eq!(show(&mut vm, "(sys/undo-edit :first)"), "#f");
    assert_eq!(show(&mut vm, "(list first (sys/source-text :first))"), r#"(2 "(define first 2)")"#);
}

#[test]
fn text_after_the_definition_is_refused() {
    // Only the first form would be evaluated, and the rest would go into
    // the file unread.
    let mut vm = machine();
    let attempts = show(
        &mut vm,
        r#"(defun attempt (name text) (try (lambda () (sys/edit-source name text)) cdr))
           (list (attempt :b "(defun b () 1) (defun other () 2)")
                 (attempt :b "(defun b () 1)\n((( \"x")
                 (attempt :b "(defun b () 1)\n\n)"))"#,
    );
    assert_eq!(
        attempts,
        r#"((text-after-definition "(defun other () 2)") (text-after-definition "((( \"x") (text-after-definition ")"))"#
    );
    assert_eq!(show(&mut vm, "(sys/source-text :b)"), r#"";;; two, oddly commented\n(defun b () (+ (a) 1))""#);
    // a comment after it is not code
    assert_eq!(show(&mut vm, r#"(car (sys/edit-source :b "(defun b () 1) ; as it was\n; and more"))"#), r#""f.slight""#);
    assert_eq!(show(&mut vm, "(sys/source-text :c)"), r#""(defun c () (* (b) 10))""#);
}

#[test]
fn a_definition_that_shares_its_form_is_not_replaced() {
    // Both names have the whole (do ...) as their text. Replacing it for
    // one left the other pointing at text that had gone: sys/users, which
    // reads every definition, then ran off the end of the file.
    let mut vm = Vm::with_prelude();
    vm.out = Box::new(std::io::sink());
    vm.eval_named("h.slight", "(do (define p 1) (define a-much-longer-name 2))\n(defun r () (+ p a-much-longer-name))\n").unwrap();
    assert_eq!(
        show(&mut vm, r#"(try (lambda () (sys/edit-source :p "(define p 5)")) cdr)"#),
        "(shares-its-form p)"
    );
    assert_eq!(show(&mut vm, "(sys/users :p)"), "(a-much-longer-name r)");
    assert_eq!(
        show(&mut vm, "(sys/source-text :a-much-longer-name)"),
        r#""(do (define p 1) (define a-much-longer-name 2))""#
    );
    // one that has a form to itself, in the same file, is edited as usual
    show(&mut vm, r#"(sys/edit-source :r "(defun r () (* p a-much-longer-name))")"#);
    show(&mut vm, "(code/reload :r)");
    assert_eq!(show(&mut vm, "(r)"), "2");
}

#[test]
fn only_what_was_read_from_a_file_has_a_path() {
    // A library built into the program has a name, and so does text given
    // to code/load. Neither is a file, whatever is called that on disk.
    let mut vm = Vm::with_prelude();
    vm.out = Box::new(std::io::sink());
    vm.eval_file("some/where/program.slight", "(defun from-a-file () 1)").unwrap();
    vm.eval_named("Library", "(defun from-a-library () 1)").unwrap();
    assert_eq!(
        show(
            &mut vm,
            r#"(code/load "typed" "(defun typed-in () 1)")
               (list (sys/source-file :from-a-file) (sys/source-file :from-a-library) (sys/source-file :typed-in)
                     (sys/source-file :list/map) (sys/source-file :list/car) (sys/source-file :never-defined))"#
        ),
        r#"("some/where/program.slight" () () () () ())"#
    );
}

#[test]
fn a_class_and_a_generic_function_are_definitions_like_any_other() {
    // defrecord and defgeneric define a name, so its text is remembered,
    // with the comment above it, and can be put back changed.
    let mut vm = Vm::with_prelude();
    vm.out = Box::new(std::io::sink());
    vm.eval_named(
        "r.slight",
        ";; A point on a plane.\n(defrecord point () (x y))\n\n;; (norm p) is how far a point is from the middle.\n(defgeneric norm (p))\n(defmethod norm ((p point)) (+ (rec/get p :x) (rec/get p :y)))\n\n(define p (point 3 4))\n",
    )
    .unwrap();
    assert_eq!(
        show(&mut vm, "(list (sys/doc :point) (sys/source-text :point) (sys/doc :norm) (cadr (sys/source :norm)) (norm p))"),
        r#"("A point on a plane." ";; A point on a plane.\n(defrecord point () (x y))" "(norm p) is how far a point is from the middle." 5 7)"#
    );
    // A slot more: a new version of the class. The record made before is
    // of the old one, and the method is for both.
    show(&mut vm, r#"(sys/edit-source :point ";; A point in space.\n(defrecord point () (x y z))")"#);
    show(&mut vm, "(code/reload :point)");
    assert_eq!(
        show(&mut vm, "(list (sys/doc :point) p (point 1 2 3) (norm p) (norm (point 1 2 3)) (cadr (sys/source :norm)))"),
        r#"("A point in space." #<point 3 4> #<point 1 2 3> 7 3 5)"#
    );
    // the generic function put back as it was keeps its method
    show(&mut vm, r#"(sys/edit-source :norm ";; (norm p) is a number.\n(defgeneric norm (p))")"#);
    show(&mut vm, "(code/reload :norm)");
    assert_eq!(show(&mut vm, "(list (sys/doc :norm) (norm p))"), r#"("(norm p) is a number." 7)"#);
    // and neither can be turned into a definition of something else
    assert_eq!(
        show(&mut vm, r#"(try (lambda () (sys/edit-source :point "(defrecord other () (x))")) cadr)"#),
        "not-a-definition-of"
    );
}

