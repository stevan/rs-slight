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
        "(defun nap (me ms) (fork (io/sleep ms) (proc/send me ms)))
         (proc/run (lambda ()
            (let me (proc/self))
            (nap me 60) (nap me 20) (nap me 40)
            (list (proc/recv) (proc/recv) (proc/recv))))",
    );
    assert_eq!(out, "(20 40 60)");
}

#[test]
fn sleeping_processes_wait_together_not_in_turn() {
    let start = Instant::now();
    let out = eval(
        "(proc/run (lambda ()
            (sum (map proc/join (map (lambda (i) (fork (io/sleep 100) 1)) (range 1 50 1))))))",
    );
    assert_eq!(out, "50");
    let took = start.elapsed().as_millis();
    assert!((100..1000).contains(&took), "fifty 100 ms sleeps took {took} ms");
}

#[test]
fn other_processes_run_while_one_sleeps() {
    let out = eval(
        "(defun count-until (deadline n) (proc/yield) (if (< (io/now) deadline) (count-until deadline (inc n)) n))
         (proc/run (lambda ()
            (let counter (fork (count-until (+ (io/now) 50) 0)))
            (io/sleep 50)
            (> (proc/join counter) 10)))",
    );
    assert_eq!(out, "#t");
}

#[test]
fn files_round_trip() {
    let path = temp("round-trip");
    let out = eval(&format!(
        r#"(proc/run (lambda ()
              (io/spew "{path}" "héllo\nworld")
              (let first (io/slurp "{path}"))
              (io/spew "{path}" (list "a" 2 :c))
              (list first (io/slurp "{path}"))))"#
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
              (io/spew path (concat "file " i))
              (io/slurp path))
           (proc/run (lambda ()
              (map proc/join (map (lambda (i) (fork (job i))) (range 1 20 1)))))"#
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
        r#"(proc/run (lambda ()
              (let reader (fork (io/slurp "/no/such/file")))
              (list (try (lambda () (io/slurp "/no/such/file")) cadr)
                    (try (lambda () (proc/join reader)) cadr)
                    (try (lambda () (proc/io (list :launch-missiles))) cadr)
                    (try (lambda () (io/sleep "soon")) cadr))))"#,
    );
    assert_eq!(out, "(io io bad-io-request bad-io-request)");
}

#[test]
fn killing_a_sleeper_cancels_its_timer() {
    let start = Instant::now();
    let out = eval(
        "(proc/run (lambda ()
            (let p (fork (io/sleep 60000) :never))
            (proc/yield)
            (proc/kill p)
            (list (try (lambda () (proc/join p)) cadr) (io/pending))))",
    );
    assert_eq!(out, "(no-process 0)");
    assert!(start.elapsed().as_millis() < 5000, "run waited for a cancelled timer");
}

#[test]
fn run_waits_for_io_started_by_processes_that_outlive_main() {
    let path = temp("outlive");
    let out = eval(&format!(r#"(proc/run (lambda () (fork (io/sleep 30) (io/spew "{path}" "late")) :main-done))"#));
    assert_eq!(out, "main-done");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "late");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn messages_reach_a_process_only_after_its_io_finishes() {
    // A message sent to a sleeping process waits in its mailbox; it must
    // not be mistaken for the answer to the sleep.
    let out = eval(
        "(proc/run (lambda ()
            (let p (fork (let slept (io/sleep 30)) (list slept (proc/recv))))
            (proc/yield)
            (proc/send p :mail)
            (proc/join p)))",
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
            r#"(proc/run (lambda ()
                  (let w (fork (io/sleep 5) (io/spew "{path}" "x") (io/slurp "{path}")))
                  (io/sleep 1)
                  (list (proc/join w) (str/len (io/localtime)) (> (io/now) 0))))"#
        ))
        .unwrap();
    assert_eq!(vm.show(value), r#"("x" 29 #t)"#);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn the_poll_builtins_directly() {
    let out = eval(
        "(list (io/poll 0)
               (io/pending)
               (do (let t (io/submit (list :sleep 10))) (list (num? t) (io/pending) (io/poll 0)))
               (cadr (io/poll ()))
               (io/poll ())
               (car (io/submit (list :nonsense))))",
    );
    assert_eq!(out, "(() 0 (#t 1 ()) (ok #t) () error)");
}

#[test]
fn utc_strings() {
    assert_eq!(slight::io::utc_string(0), "Thu, 01 Jan 1970 00:00:00 GMT");
    assert_eq!(slight::io::utc_string(951_782_400), "Tue, 29 Feb 2000 00:00:00 GMT");
    assert_eq!(slight::io::utc_string(1797683696), "Sat, 19 Dec 2026 12:34:56 GMT");
}

#[test]
fn any_number_is_a_length_of_time() {
    // An endless sleep, and one longer than the clock can count, each
    // ended the program: one could not be made into a length of time and
    // the other could not be added to the time now.
    let start = Instant::now();
    let out = eval(
        "(proc/run (lambda ()
            (let endless (fork (io/sleep (/ 1 0))))
            (let ages    (fork (io/sleep (math/pow 10 22))))
            (proc/yield)
            (proc/kill endless)
            (proc/kill ages)
            (let timer (proc/after (/ 1 0) (proc/self) :never))
            (list (proc/cancel timer)
                  (io/poll (/ 1 0))
                  (try (lambda () (io/sleep (- (/ 1 0) (/ 1 0)))) cadr)
                  (try (lambda () (io/sleep -1)) cadr)
                  (io/pending))))",
    );
    assert_eq!(out, "(#t () bad-io-request bad-io-request 0)");
    assert!(start.elapsed().as_millis() < 5000, "something waited");
}


#[test]
fn a_program_that_never_ends_can_be_interrupted() {
    // With and without a share of steps: both are seen to at the same tick.
    for share in ["", " 100", " 4096", " 1000000"] {
        let mut vm = slight::Vm::with_prelude();
        let flag = vm.io.interrupt_flag();
        let setter = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(20));
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        let program = format!("(defun spin () (spin)) (proc/run (lambda () (fork (spin)) (spin)){share})");
        let error = vm.eval_str(&program).expect_err("only an interrupt ends it");
        setter.join().unwrap();
        assert!(error.starts_with("interrupted"), "{share}: {error}");
        // and the machine can be used again
        let v = vm.eval_str("(+ 1 2)").unwrap();
        assert_eq!(vm.show(v), "3");
    }
}
