mod common;
use common::{ok, ok_fast, run};
use slight::Vm;

#[test]
fn atoms_and_arithmetic() {
    assert_eq!(ok("42"), "42");
    assert_eq!(ok("-7"), "-7");
    assert_eq!(ok("(+ 1 (* 2 3))"), "7");
    assert_eq!(ok("(- 1 5)"), "-4");
    assert_eq!(ok("(< 1 2)"), "#t");
    assert_eq!(ok("(= 2 3)"), "#f");
    assert_eq!(ok("'()"), "()");
    assert_eq!(ok("'(a (b 2) #t)"), "(a (b 2) #t)");
}

#[test]
fn conditionals() {
    assert_eq!(ok("(if #t 1 2)"), "1");
    assert_eq!(ok("(if #f 1 2)"), "2");
    assert_eq!(ok("(if '() 1 2)"), "2");
    assert_eq!(ok("(if 0 1 2)"), "1");
    assert_eq!(ok("(if #f 1)"), "()");
}

#[test]
fn let_binds_for_the_rest_of_the_sequence() {
    assert_eq!(ok("(do (let x 1) (let y 2) (+ x y))"), "3");
    assert_eq!(ok("(do (let x 1) (let x (+ x 10)) x)"), "11");
    assert_eq!(ok("(do 1 (let x 5))"), "5");
    assert_eq!(ok("((lambda (a) (let b (+ a 1)) (* a b)) 3)"), "12");
}

#[test]
fn closures_capture_an_immutable_environment() {
    assert_eq!(ok("(defun adder (n) (lambda (x) (+ x n))) ((adder 3) 4)"), "7");
    // A closure does not see bindings made after it was created.
    assert_eq!(ok("(do (let x 1) (let f (lambda () x)) (let x 2) (f))"), "1");
    // Parameters resolve by position: the last one is nearest.
    assert_eq!(ok("((lambda (a b c) (list c b a)) 1 2 3)"), "(3 2 1)");
}

#[test]
fn recursion() {
    assert_eq!(ok("(defun fib (n) (if (< n 2) n (+ (fib (- n 1)) (fib (- n 2))))) (fib 20)"), "6765");
    assert_eq!(ok("((lambda fact (n) (if (= n 0) 1 (* n (fact (- n 1))))) 10)"), "3628800");
    assert_eq!(
        ok("(defun even? (n) (if (= n 0) #t (odd? (- n 1))))
            (defun odd? (n) (if (= n 0) #f (even? (- n 1))))
            (even? 100)"),
        "#t"
    );
}

#[test]
fn lists() {
    assert_eq!(
        ok("(defun map (f xs) (if (nil? xs) '() (cons (f (car xs)) (map f (cdr xs)))))
            (map (lambda (x) (* x x)) (list 1 2 3 4))"),
        "(1 4 9 16)"
    );
    assert_eq!(ok("(cons 1 2)"), "(1 . 2)");
    assert_eq!(ok("(cons? '(1))"), "#t");
    assert_eq!(ok("(list)"), "()");
    assert_eq!(ok("(eq? 'a 'a)"), "#t");
}

#[test]
fn builtins_are_values() {
    assert_eq!(ok("(define plus +) (plus 1 2)"), "3");
    assert_eq!(ok("((if #t car cdr) '(1 2))"), "1");
}

#[test]
fn deep_non_tail_recursion_lives_on_the_heap() {
    let count = "(defun count (n) (if (= n 0) 0 (+ 1 (count (- n 1)))))";
    assert_eq!(ok(&format!("{count} (count 300)")), "300");
    assert_eq!(ok_fast(&format!("{count} (count 100000)")), "100000");
}

#[test]
fn tail_calls_run_in_constant_space() {
    // The heap after a million iterations is the size it is after a
    // thousand. The size itself is not asserted: it follows what the
    // libraries hold, and has been a multiple of the loop's needs.
    let run = |n: u32| {
        let mut vm = Vm::with_prelude();
        let v = vm
            .eval_str(&format!("(defun loop (i acc) (if (= i 0) acc (loop (- i 1) (+ acc 1)))) (loop {n} 0)"))
            .unwrap();
        assert_eq!(vm.show(v), n.to_string());
        // not counting the library's code, which is permanent
        (vm.heap.dynamic_capacity(), vm.heap.collections)
    };
    let (short, _) = run(1000);
    let (long, collections) = run(1_000_000);
    assert_eq!(long, short, "heap grew from {short} to {long} cells");
    assert!(collections > 100);
}

#[test]
fn uncaught_errors_end_the_run() {
    assert_eq!(run("(nope 1)"), Err("unhandled: (error unbound nope)".into()));
    assert_eq!(run("(car 5)"), Err("unhandled: (error not-a-pair 5)".into()));
    assert_eq!(run("(5 5)"), Err("unhandled: (error not-callable 5)".into()));
    assert!(run("((lambda (x) x))").unwrap_err().starts_with("unhandled: (error arity"));
    assert!(run("(lambda (x) (define y 1))").unwrap_err().contains("top level"));
    assert!(run("(lambda (x) (defun y))").unwrap_err().contains("defun expects"));
    assert!(run("(+ 1").unwrap_err().contains("unclosed"));
}

#[test]
fn the_machine_is_usable_after_an_error() {
    let mut vm = Vm::with_prelude();
    assert!(vm.eval_str("(car 5)").is_err());
    let v = vm.eval_str("(+ 1 2)").unwrap();
    assert_eq!(vm.show(v), "3");
}

#[test]
fn match_patterns_that_make_no_sense_are_refused() {
    let refused = |src: &str, why: &str| {
        let error = run(src).expect_err("should not resolve");
        assert!(error.contains(why), "{src}: {error}");
    };
    refused("(match 1 ((a a) 1))", "binds a twice");
    refused("(match 1 ((a ...a) 1))", "binds a twice");
    refused("(match 1 ((...r a) 1))", "must come last");
    refused("(match 1 (...r 1))", "must come last");
    refused("(match 1 ((a ...) 1))", "must be named");
    refused("(match 1 5)", "clause is not a list");
    refused("(match 1 ((a ^a) 1))", "both binds a and asks for ^a");
    refused("(match 1 ((^a a) 1))", "both binds a and asks for ^a");
    refused("(match 1 (^ 1))", "must be followed by a variable's name");
    refused("(match)", "match expects");
}

#[test]
fn a_match_clause_body_is_in_tail_position() {
    // As for tail_calls_run_in_constant_space: a loop whose recursive call
    // is the body of a match clause leaves the heap no larger after
    // 200,000 turns than after a thousand.
    let run = |n: u32| {
        let mut vm = Vm::with_prelude();
        let v = vm
            .eval_str(&format!(
                "(defun loop (state) (match state ((0 acc) acc) ((i acc) (loop (list (- i 1) (+ acc 1))))))
                 (loop (list {n} 0))"
            ))
            .unwrap();
        assert_eq!(vm.show(v), n.to_string());
        vm.heap.dynamic_capacity()
    };
    assert_eq!(run(200_000), run(1000));
}
