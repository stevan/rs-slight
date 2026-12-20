//! Everything here is written in the language on top of three primitives:
//! handle, perform, resume.

mod common;
use common::{ok, ok_fast, run};

#[test]
fn handle_returns_the_thunks_value() {
    assert_eq!(ok("(handle (lambda () (+ 1 2)) (lambda (eff k) 'never))"), "3");
}

#[test]
fn perform_reaches_the_handler_and_resume_returns_to_the_body() {
    assert_eq!(
        ok("(handle (lambda () (+ 1 (perform 'ask))) (lambda (eff k) (resume k 10)))"),
        "11"
    );
    // Not resuming abandons the rest of the body.
    assert_eq!(
        ok("(handle (lambda () (+ 1 (perform 'ask))) (lambda (eff k) (list 'got eff)))"),
        "(got ask)"
    );
}

#[test]
fn handlers_are_deep() {
    // The handler stays installed across resumes.
    assert_eq!(
        ok("(handle (lambda () (+ (perform 1) (+ (perform 2) (perform 3))))
                    (lambda (eff k) (resume k (* eff 10))))"),
        "60"
    );
}

#[test]
fn handlers_nest() {
    assert_eq!(
        ok("(handle
              (lambda ()
                (+ (perform 1)
                   (handle (lambda () (perform 2)) (lambda (eff k) (resume k (* eff 100))))))
              (lambda (eff k) (resume k (* eff 10))))"),
        "210"
    );
    // An inner handler can pass an effect outward by performing it again.
    assert_eq!(
        ok("(handle
              (lambda () (handle (lambda () (+ 1 (perform 5)))
                                 (lambda (eff k) (resume k (perform eff)))))
              (lambda (eff k) (resume k (* eff 2))))"),
        "11"
    );
}

#[test]
fn continuations_are_one_shot() {
    assert!(run("(handle (lambda () (perform 'x)) (lambda (eff k) (do (resume k 1) (resume k 2))))")
        .unwrap_err()
        .starts_with("unhandled: (error dead-continuation"));
}

#[test]
fn perform_without_a_handler_is_fatal() {
    assert_eq!(run("(perform 'lost)"), Err("unhandled: lost".into()));
}

const TRY: &str = "(defun try (thunk on-error) (handle thunk (lambda (eff k) (on-error eff))))";

#[test]
fn exceptions() {
    // Machine errors are performs, so the same handler catches them.
    assert_eq!(
        ok(&format!("{TRY} (try (lambda () (+ 1 (car 5))) (lambda (e) e))")),
        "(error not-a-pair 5)"
    );
    assert_eq!(ok(&format!("{TRY} (try (lambda () (undefined-thing)) (lambda (e) (car (cdr e))))")), "unbound");
    assert_eq!(ok(&format!("{TRY} (try (lambda () (perform '(my-error 1))) (lambda (e) (car e)))")), "my-error");
    // An error can also be repaired: resume supplies a value in its place.
    assert_eq!(ok("(handle (lambda () (+ 1 (car 5))) (lambda (eff k) (resume k 41)))"), "42");
}

// A generator is a thunk that performs (yield x). Running it under the
// handler `list` turns each perform into a plain value: (payload k).
const GENERATORS: &str = "
(defun start (thunk) (handle (lambda () (do (thunk) '(done))) list))
(defun next (k) (resume k '()))
(defun done? (event) (eq? (car event) 'done))

(defun take (n event)
  (if (= n 0) '()
  (if (done? event) '()
      (cons (car (cdr (car event)))
            (take (- n 1) (next (car (cdr event))))))))

(defun count-from (i) (do (perform (list 'yield i)) (count-from (+ i 1))))
(defun up-to (i n) (if (< n i) '() (do (perform (list 'yield i)) (up-to (+ i 1) n))))
";

#[test]
fn generators() {
    assert_eq!(ok(&format!("{GENERATORS} (take 10 (start (lambda () (up-to 1 5))))")), "(1 2 3 4 5)");
    // An infinite generator, abandoned part way through.
    assert_eq!(ok(&format!("{GENERATORS} (take 4 (start (lambda () (count-from 7))))")), "(7 8 9 10)");
}

// A round-robin scheduler with no mutation: the run queue and the log are
// arguments of the loop. Each queue entry is a thunk that runs a process
// until its next effect and returns that effect as (payload k), or (done).
const SCHEDULER: &str = "
(defun append (a b) (if (nil? a) b (cons (car a) (append (cdr a) b))))
(defun reverse (xs acc) (if (nil? xs) acc (reverse (cdr xs) (cons (car xs) acc))))

(defun spawn (thunk) (lambda () (handle (lambda () (do (thunk) '(done))) list)))
(defun wake (k) (lambda () (resume k '())))

(defun sched (queue log)
  (if (nil? queue) (reverse log '())
      (dispatch ((car queue)) (cdr queue) log)))

(defun dispatch (event queue log)
  (if (eq? (car event) 'done) (sched queue log)
      (on-effect (car event) (car (cdr event)) queue log)))

(defun on-effect (eff k queue log)
  (if (eq? (car eff) 'yield) (sched (append queue (list (wake k))) log)
  (if (eq? (car eff) 'emit)  (sched (cons (wake k) queue) (cons (car (cdr eff)) log))
  (if (eq? (car eff) 'fork)  (sched (append queue (list (wake k) (spawn (car (cdr eff))))) log)
      (perform eff)))))

(defun worker (name i n)
  (if (< n i) '()
      (do (perform (list 'emit (list name i)))
          (perform '(yield))
          (worker name (+ i 1) n))))
";

#[test]
fn a_scheduler_written_in_the_language() {
    let program = format!(
        "{SCHEDULER}
         (sched (list (spawn (lambda ()
                  (do (perform (list 'fork (lambda () (worker 'a 1 2))))
                      (perform (list 'fork (lambda () (worker 'b 1 3))))))))
                '())"
    );
    assert_eq!(ok(&program), "((a 1) (b 1) (a 2) (b 2) (b 3))");
}

#[test]
fn a_process_that_fails_is_seen_by_the_scheduler_as_an_effect() {
    let program = format!(
        "{SCHEDULER}
         (defun run-one (thunk) ((spawn thunk)))
         (car (run-one (lambda () (car 5))))"
    );
    assert_eq!(ok(&program), "(error not-a-pair 5)");
}

#[test]
fn many_processes() {
    // Many processes, each yielding 20 times; exercises capture and resume
    // under the collector.
    let program = |n: u32| format!(
        "{SCHEDULER}
         (defun spin (n) (if (= n 0) '() (do (perform '(yield)) (spin (- n 1)))))
         (defun forks (n) (if (= n 0) (perform (list 'emit 'forked))
                              (do (perform (list 'fork (lambda () (spin 20)))) (forks (- n 1)))))
         (sched (list (spawn (lambda () (forks {n})))) '())"
    );
    assert_eq!(ok(&program(10)), "(forked)");
    assert_eq!(ok_fast(&program(500)), "(forked)");
}

#[test]
fn addresses_survive_collecting_before_every_step() {
    // The collector closes an address nothing refers to, so the same
    // programs are run collecting before every step, when an address held
    // only by a parked reader, a mailbox or a timer would be lost at once.
    let server = "(defun server (n)
                      (let m (proc/recv))
                      (if (eq? (car m) :slow) (io/sleep 2) ())
                      (proc/reply (cadr m) n)
                      (server (inc n)))";
    assert_eq!(
        ok(&format!(
            "{server}
             (proc/run (lambda ()
                 (let s (proc/detach (fork (server 0))))
                 (let a (proc/address))
                 (proc/send a :kept-in-a-mailbox)
                 (proc/after 1 a :kept-by-a-timer)
                 (list (proc/ask s (list :get)) (proc/ask s (list :slow)) (proc/ask-within 5000 s (list :get))
                       (proc/read a) (proc/read a))))"
        )),
        "(0 1 2 kept-in-a-mailbox kept-by-a-timer)"
    );
    // an address that only a message in another address's mailbox holds
    assert_eq!(
        ok("(proc/run (lambda ()
                (let outer (proc/address))
                (proc/send outer (proc/address))
                (let inner (proc/read outer))
                (proc/send inner :through)
                (proc/read inner)))"),
        "through"
    );
    // a monitor telling an address, and an ask of a process that ends
    assert_eq!(
        ok("(proc/run (lambda ()
                (let child (proc/detach (fork (proc/recv) :finished)))
                (let a (proc/address))
                (proc/monitor child a)
                (proc/monitor child (proc/address))
                (proc/send child :go)
                (list (proc/read a)
                      (try (lambda () (proc/ask child (list :hello))) (lambda (e) e)))))"),
        "((exit 2 (ok finished)) (error ended 2))"
    );
    // joining several
    assert_eq!(
        ok("(proc/run (lambda ()
                (let early (fork :early))
                (proc/yield)
                (list (proc/join-race (list (proc/detach (fork (proc/recv))) early))
                      (proc/join-all (list (fork (proc/yield) 1) (fork 2)))
                      (proc/join-any (list (fork (try (lambda () (car 5)) (lambda (e) (perform e)))) (fork :good))))))"),
        "((2 (ok early)) (1 2) good)"
    );
    // a reader nobody can ever send to is left behind, and harms nothing
    assert_eq!(
        ok("(proc/run (lambda ()
                (fork (proc/read (proc/address)))
                (proc/yield) (proc/yield)
                (let a (proc/address))
                (proc/send a :fine)
                (proc/read a)))"),
        "fine"
    );
}
