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
    // inside a function: at top level these would be globals
    assert_eq!(ok("((lambda () (let x 1) (let y 2) (+ x y)))"), "3");
    assert_eq!(ok("((lambda () (let x 1) (let x (+ x 10)) x))"), "11");
    assert_eq!(ok("((lambda () 1 (let x 5)))"), "5");
    assert_eq!(ok("((lambda (a) (let b (+ a 1)) (* a b)) 3)"), "12");
    assert_eq!(ok("(when #t (let x 1) (let y 2) (+ x y))"), "3");
}

#[test]
fn let_and_define_are_one_word() {
    // inside a body both bind for the rest of the sequence
    assert_eq!(ok("((lambda (a) (define b (+ a 1)) (define- c 2) (* c (* a b))) 3)"), "24");
    assert_eq!(ok("((lambda () (define x 1) (let x (+ x 10)) (define x (+ x 100)) x))"), "111");
    // and a local made with define is not a global afterwards
    assert_eq!(run("((lambda () (define only-here 1) only-here)) only-here"), Err("unhandled: (error unbound only-here)".into()));
    // at top level both make a global, and give its name
    assert_eq!(ok("(let x 5)"), "x");
    assert_eq!(ok("(let x 5) (define y 6) (let x (+ x y)) x"), "11");
    assert_eq!(ok("(let f (lambda (n) (if (= n 0) :done (f (- n 1))))) (f 3)"), "done");
    // in a top-level do as well, as define does there
    assert_eq!(ok("(do (let x 1) (define y 2)) (+ x y)"), "3");
    // so a function made in one sees a later let of the same name there
    assert_eq!(ok("(do (let x 1) (let f (lambda () x)) (let x 2) (f))"), "2");
    // but not under anything else: a when's body is a body
    assert_eq!(run("(when #t (let x 1) (define y 2)) (+ x y)"), Err("unhandled: (error unbound x)".into()));
    assert!(run("(let x)").unwrap_err().contains("let expects (let name value)"));
    assert!(run("(lambda () (define x))").unwrap_err().contains("define expects (define name value)"));
}

#[test]
fn a_top_level_let_lasts_from_one_evaluation_to_the_next() {
    // what the REPL does with each line
    let mut vm = Vm::with_prelude();
    vm.eval_str("(let x 5)").unwrap();
    vm.eval_str("(let double (lambda (n) (* n 2)))").unwrap();
    let v = vm.eval_str("(double x)").unwrap();
    assert_eq!(vm.show(v), "10");
    let v = vm.eval_str("(let x (+ x 1)) (define y x) (list x y)").unwrap();
    assert_eq!(vm.show(v), "(6 6)");
}

#[test]
fn local_functions_side_by_side_see_each_other() {
    assert_eq!(
        ok("(defun f ()
                (defun a (n) (if (= n 0) :done (b (- n 1))))
                (defun b (n) (a n))
                (a 3))
            (f)"),
        "done"
    );
    // one handed to another as a value, and one used from a lambda inside another
    assert_eq!(
        ok("(defun f (k)
                (defun twice (g x) (g (g x)))
                (defun add (x) (+ x k))
                (defun both (x) ((lambda (y) (twice add y)) x))
                (both 1))
            (f 10)"),
        "21"
    );
    // a let between two ends the group: what follows sees what came before
    // as variables, and what came before cannot see what follows
    assert_eq!(
        ok("(defun f ()
                (defun a () 1)
                (let n (a))
                (defun b () (+ n (a)))
                (b))
            (f)"),
        "2"
    );
}

#[test]
fn a_mutual_tail_call_of_local_functions_runs_in_constant_space() {
    let run = |n: u32| {
        let mut vm = Vm::with_prelude();
        let v = vm
            .eval_str(&format!(
                "(defun parity (n)
                     (defun even? (n) (if (= n 0) :even (odd? (- n 1))))
                     (defun odd? (n) (if (= n 0) :odd (even? (- n 1))))
                     (even? n))
                 (parity {n})"
            ))
            .unwrap();
        assert_eq!(vm.show(v), "even");
        vm.heap.dynamic_capacity()
    };
    assert_eq!(run(200_000), run(1000));
}

#[test]
fn a_name_bound_later_in_a_body_is_refused_when_the_code_is_loaded() {
    let later = |name: &str| format!("{name} is bound later in this body; code before it cannot see it");
    // a closure made before the let it wants
    assert_eq!(run("(defun f () (let g (lambda () y)) (let y 1) (g))"), Err(later("y")));
    // nothing has run: f was not defined
    assert_eq!(run("(defun f () 1) (defun f () (let g (lambda () y)) (let y 1) (g)) (f)"), Err(later("y")));
    // plain use before the binding, with let, define and defun
    assert_eq!(run("(defun f () (list y) (let y 1))"), Err(later("y")));
    assert_eq!(run("(defun f () (list y) (define y 1))"), Err(later("y")));
    assert_eq!(run("(defun f () (y) 2 (defun y () 1))"), Err(later("y")));
    // a let cannot see itself
    assert_eq!(run("(defun f () (let y (lambda () y)) y)"), Err(later("y")));
    // a local function, and one after a let that separates them
    assert_eq!(run("(defun f () (defun a () (b)) (let n 1) (defun b () n) (a))"), Err(later("b")));
    // in a pattern, and in a body that is not a function's
    assert_eq!(run("(defun f (x) (match x (^y 1)) (let y 1))"), Err(later("y")));
    assert_eq!(run("(when #t (list y) (let y 1))"), Err(later("y")));
    // from a body inside the one that binds it
    assert_eq!(run("(defun f (c) (when c (list y)) (let y 1))"), Err(later("y")));
}

#[test]
fn what_is_not_refused_for_a_later_binding() {
    // a global that has a value when the code is loaded is what is meant,
    // as it always was
    assert_eq!(ok("(define y 5) (defun f () (let before y) (let y 1) (list before y)) (f)"), "(5 1)");
    assert_eq!(ok("(defun f (xs) (let list (list xs xs)) list) (f 1)"), "(1 1)");
    // a name bound in a body that has ended, or in one beside this one
    assert_eq!(ok("(define z 7) (defun f () (do (let y 1) y) (when #t (let z 2) z) z) (f)"), "7");
    assert_eq!(run("(defun f () (do (let y 1) y) y) (f)"), Err("unhandled: (error unbound y)".into()));
    // top level: these are globals, and found when the code runs
    assert_eq!(ok("(defun f () later-on) (let later-on 3) (f)"), "3");
    assert_eq!(run("(do (list later-on) (let later-on 3))"), Err("unhandled: (error unbound later-on)".into()));
}

#[test]
fn closures_capture_an_immutable_environment() {
    assert_eq!(ok("(defun adder (n) (lambda (x) (+ x n))) ((adder 3) 4)"), "7");
    // A closure does not see bindings made after it was created.
    assert_eq!(ok("((lambda () (let x 1) (let f (lambda () x)) (let x 2) (f)))"), "1");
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
    refused("(match 1 ((a/b x x) 1))", "binds x twice");
    refused("(match 1 ((a/b ...) 1))", "must be named");
    refused("(match 1 ((a/b ...r x) 1))", "must come last");
    refused("(lambda () (defun f () (match 1 ((a/b x) x))) (defun a/b () 1) (f))", "must be a class");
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

#[test]
fn values_in_evaluated_code_are_kept() {
    // Data given to code/eval can hold a value with no written form. The
    // code then refers to the value itself, and the collector does not
    // look inside code: unless the machine holds the value it is freed,
    // and the code is left pointing at whatever uses its cell next.
    // A dictionary, quoted, with nothing else referring to it:
    assert_eq!(
        ok("(define d (dict/put (dict/put () 1 \"one\") 2 \"two\"))
            (define g (code/eval (list 'lambda '() (list 'quote d))))
            (define d ())
            (list (type/of (g)) (dict/get (g) 1 ()) (dict/get (g) 2 ()))"),
        "(dict \"one\" \"two\")"
    );
    // A function, where the name of one would be:
    assert_eq!(
        ok("(define g (code/eval (list 'lambda '() (list (lambda (x) (str/concat \"hello \" x)) \"world\"))))
            (list (g) (g))"),
        "(\"hello world\" \"hello world\")"
    );
    assert_eq!(ok("(code/eval (list (lambda (x) (* x 2)) 21))"), "42");
}

#[test]
fn deeply_nested_data_is_read_written_and_compared() {
    // Reading, writing, comparing and quoting a list each called
    // themselves once for every list inside a list, on the stack of the
    // machine this runs on. Nested deeply enough, that ran off its end and
    // the program was killed: 50,000 deep in text, or a million built by a
    // program.
    assert_eq!(
        ok("(define text (str/concat (str/repeat \"(\" 20000) (str/repeat \")\" 20000)))
            (define a (code/parse text))
            (define b (code/parse text))
            (list (eq? a b)
                  (eq? a (list b))
                  (eq? (str/repr a) text)
                  (eq? (code/eval (list :quote a)) a)
                  (try (lambda () (code/parse (str/repeat \"(\" 20000))) cdr)
                  (str/len (str/repr (code/parse (str/concat (str/repeat \"'\" 20000) \"x\")))))"),
        "(#t #f #t #t (syntax \"unclosed '('\") 160001)"
    );
    // a list that ends in something other than (), inside lists
    assert_eq!(ok("(list (list (cons 1 2) (cons (list 3) 4)) 5)"), "(((1 . 2) ((3) . 4)) 5)");
    assert_eq!(ok("(eq? (list (list (cons 1 2)) 3) (list (list (cons 1 2)) 3))"), "#t");
    assert_eq!(ok("(eq? (list (list (cons 1 2)) 3) (list (list (cons 1 9)) 3))"), "#f");
    assert_eq!(ok("(eq? (list (list 1 (list 2 \"x\")) 3) (list (list 1 (list 2 \"y\")) 3))"), "#f");
    assert_eq!(ok("(eq? (list 1 (list 2)) (list 1 (list 2) 3))"), "#f");
}

#[test]
fn code_nested_too_deeply_is_refused() {
    // Code inside code is resolved by calls inside calls, and a program
    // can make code from data nested as deeply as it likes. There is a
    // limit, and passing it is an error like any other mistake in code.
    let nested = |open: &str, close: &str, depth: usize| {
        format!(
            "(try (lambda () (code/eval (code/parse (str/concat (str/repeat \"{open}\" {depth}) \"1\" (str/repeat \"{close}\" {depth}))))) cadr)"
        )
    };
    assert_eq!(ok(&nested("(+ 1 ", ")", 40)), "41");
    assert_eq!(ok(&nested("(+ 1 ", ")", 500)), "syntax");
    assert_eq!(ok(&nested("((lambda () ", "))", 500)), "syntax");
    assert_eq!(
        ok("(try (lambda () (code/eval (code/parse (str/concat \"(match 1 (\" (str/repeat \"(\" 500) \"x\" (str/repeat \")\" 500) \" 2))\")))) cadr)"),
        "syntax"
    );
    // and the machine is none the worse for it
    assert_eq!(ok(&format!("{} (+ 1 2)", nested("(+ 1 ", ")", 500))), "3");
}

#[test]
fn a_string_too_long_to_hold_is_refused() {
    // Asked for before it was built, this used to end the program.
    assert_eq!(ok("(try (lambda () (str/repeat \"aaaaaaaaaa\" 1000000000)) cdr)"), "(too-long 1000000000)");
    assert_eq!(ok("(try (lambda () (str/pad-end \"x\" 1073741823 \"\u{1F600}\")) cadr)"), "too-long");
    assert_eq!(ok("(list (str/repeat \"ab\" 3) (str/pad-start \"x\" 5 \"ab\") (str/repeat \"\" 1000000000))"), "(\"ababab\" \"ababx\" \"\")");
}

