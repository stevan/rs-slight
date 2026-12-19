//! Timers and files through the completion queue: an operation stops only
//! the process that asked for it.

use std::time::Instant;

use slight::Vm;

fn eval(src: &str) -> String {
    let mut vm = Vm::with_prelude();
    vm.out = Box::new(std::io::sink());
    let value = vm.eval_named("t", src).unwrap_or_else(|e| panic!("{e}"));
    vm.show(value)
}

fn temp(name: &str) -> String {
    let path = std::env::temp_dir().join(format!("slight-test-{}-{name}", std::process::id()));
    path.to_str().unwrap().to_string()
}

#[test]
fn sleepers_wake_in_order_of_their_deadlines() {
    let out = eval(
        "(defun nap (me ms) (fork (sleep ms) (send me ms)))
         (run (lambda ()
            (let me (self))
            (nap me 60) (nap me 20) (nap me 40)
            (list (recv) (recv) (recv))))",
    );
    assert_eq!(out, "(20 40 60)");
}

#[test]
fn sleeping_processes_wait_together_not_in_turn() {
    let start = Instant::now();
    let out = eval(
        "(run (lambda ()
            (sum (map join (map (lambda (i) (fork (sleep 100) 1)) (range 1 50 1))))))",
    );
    assert_eq!(out, "50");
    let took = start.elapsed().as_millis();
    assert!((100..1000).contains(&took), "fifty 100 ms sleeps took {took} ms");
}

#[test]
fn other_processes_run_while_one_sleeps() {
    let out = eval(
        "(defun count-until (deadline n) (yield) (if (< (now) deadline) (count-until deadline (inc n)) n))
         (run (lambda ()
            (let counter (fork (count-until (+ (now) 50) 0)))
            (sleep 50)
            (> (join counter) 10)))",
    );
    assert_eq!(out, "#t");
}

#[test]
fn files_round_trip() {
    let path = temp("round-trip");
    let out = eval(&format!(
        r#"(run (lambda ()
              (spew "{path}" "héllo\nworld")
              (let first (slurp "{path}"))
              (spew "{path}" (list "a" 2 :c))
              (list first (slurp "{path}"))))"#
    ));
    assert_eq!(out, r#"("héllo\nworld" "a\n2\nc")"#);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn many_files_at_once() {
    let base = temp("many");
    let out = eval(&format!(
        r#"(defun job (i)
              (let path (concat "{base}-" i))
              (spew path (concat "file " i))
              (slurp path))
           (run (lambda ()
              (map join (map (lambda (i) (fork (job i))) (range 1 20 1)))))"#
    ));
    let expected: Vec<String> = (1..=20).map(|i| format!("\"file {i}\"")).collect();
    assert_eq!(out, format!("({})", expected.join(" ")));
    for i in 1..=20 {
        std::fs::remove_file(format!("{base}-{i}")).unwrap();
    }
}

#[test]
fn an_io_error_is_raised_in_the_process_that_asked() {
    let out = eval(
        r#"(run (lambda ()
              (let reader (fork (slurp "/no/such/file")))
              (list (try (lambda () (slurp "/no/such/file")) cadr)
                    (try (lambda () (join reader)) cadr)
                    (try (lambda () (io (list :launch-missiles))) cadr)
                    (try (lambda () (sleep "soon")) cadr))))"#,
    );
    assert_eq!(out, "(io io bad-io-request bad-io-request)");
}

#[test]
fn killing_a_sleeper_cancels_its_timer() {
    let start = Instant::now();
    let out = eval(
        "(run (lambda ()
            (let p (fork (sleep 60000) :never))
            (yield)
            (kill p)
            (list (try (lambda () (join p)) cadr) (io-pending))))",
    );
    assert_eq!(out, "(killed 0)");
    assert!(start.elapsed().as_millis() < 5000, "run waited for a cancelled timer");
}

#[test]
fn run_waits_for_io_started_by_processes_that_outlive_main() {
    let path = temp("outlive");
    let out = eval(&format!(r#"(run (lambda () (fork (sleep 30) (spew "{path}" "late")) :main-done))"#));
    assert_eq!(out, "main-done");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "late");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn messages_reach_a_process_only_after_its_io_finishes() {
    // A message sent to a sleeping process waits in its mailbox; it must
    // not be mistaken for the answer to the sleep.
    let out = eval(
        "(run (lambda ()
            (let p (fork (let slept (sleep 30)) (list slept (recv))))
            (yield)
            (send p :mail)
            (join p)))",
    );
    assert_eq!(out, "(#t mail)");
}

#[test]
fn io_under_gc_stress() {
    let path = temp("stress");
    let mut vm = Vm::with_prelude();
    vm.gc_stress = true;
    let value = vm
        .eval_str(&format!(
            r#"(run (lambda ()
                  (let w (fork (sleep 5) (spew "{path}" "x") (slurp "{path}")))
                  (sleep 1)
                  (list (join w) (str-len (localtime)) (> (now) 0))))"#
        ))
        .unwrap();
    assert_eq!(vm.show(value), r#"("x" 29 #t)"#);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn the_poll_builtins_directly() {
    let out = eval(
        "(list (io-poll 0)
               (io-pending)
               (do (let t (io-submit (list :sleep 10))) (list (num? t) (io-pending) (io-poll 0)))
               (cadr (io-poll ()))
               (io-poll ())
               (car (io-submit (list :nonsense))))",
    );
    assert_eq!(out, "(() 0 (#t 1 ()) (ok #t) () error)");
}

#[test]
fn utc_strings() {
    assert_eq!(slight::io::utc_string(0), "Thu, 01 Jan 1970 00:00:00 GMT");
    assert_eq!(slight::io::utc_string(951_782_400), "Tue, 29 Feb 2000 00:00:00 GMT");
    assert_eq!(slight::io::utc_string(1797683696), "Sat, 19 Dec 2026 12:34:56 GMT");
}
