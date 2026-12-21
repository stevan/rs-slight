//! Uncaught errors carry a stack trace: the first line is the message, the
//! rest say which calls were still waiting, innermost first. A call in tail
//! position is not waiting for anything, so it has no entry; that includes
//! a top-level form that is nothing but a call.

use slight::Vm;

fn failure(name: &str, src: &str, stress: bool) -> Vec<String> {
    let mut vm = Vm::with_prelude();
    vm.gc_stress = stress;
    vm.out = Box::new(std::io::sink());
    let error = vm.eval_named(name, src).expect_err("program should fail");
    error.lines().map(|l| l.trim().to_string()).collect()
}

fn trace(src: &str) -> Vec<String> {
    let normal = failure("t", src, false);
    assert_eq!(normal, failure("t", src, true), "trace changed under gc stress");
    normal
}

#[test]
fn names_the_function_and_line_of_each_waiting_call() {
    let lines = trace(
        "(defun inner (x)
           (+ 1 (car x)))
         (defun middle (x)
           (let y (inner x))
           (* y 2))
         (defun outer (x)
           (list (middle x)))
         (outer 5)",
    );
    assert_eq!(
        lines,
        [
            "unhandled: (error not-a-pair 5)",
            "in inner (t:2)",
            "in middle (t:4)",
            "in outer (t:7)",
        ]
    );
}

#[test]
fn a_failing_builtin_in_tail_position_still_reports_its_caller() {
    // (car x) is the whole body: no frame of f's is left when it fails.
    let lines = trace(
        "(defun f (x)
           (car x))
         (+ 1 (f 5))",
    );
    assert_eq!(lines, ["unhandled: (error not-a-pair 5)", "in f (t:2)", "in top level (t:3)"]);
}

#[test]
fn tail_calls_leave_no_entry() {
    let lines = trace(
        "(defun a (x) (b x))
         (defun b (x) (c x))
         (defun c (x) (+ 1 (car x)))
         (a 5)",
    );
    assert_eq!(lines, ["unhandled: (error not-a-pair 5)", "in c (t:3)"]);
}

#[test]
fn a_statement_in_a_body_reports_its_own_line() {
    let lines = trace(
        "(defun f (x)
           (print 1)
           (g x)
           (print 2))
         (defun g (x)
           (print 3)
           (nope x)
           4)
         (f 1)",
    );
    assert_eq!(lines, ["unhandled: (error unbound nope)", "in g (t:7)", "in f (t:3)"]);
}

#[test]
fn recursion_is_collapsed() {
    let lines = trace(
        "(defun count (n)
           (if (== n 0)
               (car 5)
               (+ 1 (count (- n 1)))))
         (count 1000)",
    );
    assert_eq!(
        lines,
        ["unhandled: (error not-a-pair 5)", "in count (t:3)", "in count (t:4) x1000"]
    );
}

#[test]
fn lambdas_and_sugar() {
    let lines = trace(
        "(defun classify (x)
           (cond
             ((== x 1) :one)
             ((== x 2)
               (+ 1 (car x)))
             (#true :many)))
         (define each (lambda (f x) (list (f x))))
         (each (lambda (x) (list (classify x))) 2)",
    );
    assert_eq!(
        lines,
        [
            "unhandled: (error not-a-pair 2)",
            "in classify (t:5)",
            "in lambda (t:8)",
            "in lambda (t:7)",
        ]
    );
    // A named lambda is known by its name.
    let lines = trace("((lambda loop (n) (+ 1 (if (== n 0) (car n) (loop (- n 1))))) 2)");
    assert_eq!(lines[1..], ["in loop (t:1) x3"]);
}

#[test]
fn traces_cross_handler_boundaries() {
    // The handler re-performs, with no handler above it: the trace is of
    // the handler's own position.
    let lines = trace(
        "(defun body ()
           (+ 1 (perform :ask)))
         (defun go ()
           (handle body
             (lambda (eff k)
               (+ 1 (perform eff)))))
         (list (go))",
    );
    assert_eq!(lines, ["unhandled: ask", "in lambda (t:6)", "in top level (t:7)"]);
}

#[test]
fn a_continuation_can_be_asked_for_its_trace() {
    let mut vm = Vm::with_prelude();
    let v = vm
        .eval_named(
            "t",
            "(defun worker (x)
               (+ 1 (helper x)))
             (defun helper (x)
               (* 2 (car x)))
             (handle (lambda () (list (worker 5)))
                     (lambda (eff k) (list eff (ctl/trace k))))",
        )
        .unwrap();
    assert_eq!(
        vm.show(v),
        r#"((error not-a-pair 5) ("helper (t:4)" "worker (t:2)" "lambda (t:5)"))"#
    );
}

#[test]
fn each_source_keeps_its_own_name_and_lines() {
    let mut vm = Vm::with_prelude();
    vm.eval_named("lib", "\n\n(defun third-line (x) (+ 1 (car x)))").unwrap();
    let error = vm.eval_named("main", "(map third-line (list 1))").unwrap_err();
    let lines: Vec<&str> = error.lines().map(str::trim).collect();
    assert_eq!(lines[0], "unhandled: (error not-a-pair 1)");
    assert_eq!(lines[1], "in third-line (lib:3)");
    // map is a function of its own, not a lambda handed to a fold
    assert!(lines[2].starts_with("in list/map (Prelude:"), "{lines:?}");
}

#[test]
fn long_traces_are_cut() {
    let mut src = String::new();
    for i in 0..40 {
        src += &format!("(defun f{i} (x) (+ 1 (f{} x)))\n", i + 1);
    }
    src += "(defun f40 (x) (car x))\n(f0 5)";
    let lines = trace(&src);
    assert_eq!(lines.len(), 1 + 24 + 1);
    assert_eq!(lines[1], "in f40 (t:41)");
    assert_eq!(lines[25], "... 17 more");
}

#[test]
fn local_functions_defined_side_by_side_are_each_named() {
    // `second` is reached through a reference made inside `first`; each
    // frame is still under its own function's name, and the function
    // around them under its own.
    let lines = trace(
        "(defun outer (x)
           (defun first (x)
             (+ 1 (second x)))
           (defun second (x)
             (* 2 (third x)))
           (defun third (x)
             (+ 1 (car x)))
           (list (first x)))
         (outer 5)",
    );
    assert_eq!(
        lines,
        [
            "unhandled: (error not-a-pair 5)",
            "in third (t:7)",
            "in second (t:5)",
            "in first (t:3)",
            "in outer (t:8)",
        ]
    );
}
