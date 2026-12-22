//! Runs the test files in tests/slight, which are written in the language
//! using lib/Test.slight, and checks their TAP output.

use std::cell::RefCell;
use std::io::Write;
use std::rc::Rc;

use slight::Vm;

#[derive(Clone, Default)]
struct Capture(Rc<RefCell<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn run_file(name: &str, stress: bool) -> String {
    let path = format!("{}/tests/slight/{name}.slight", env!("CARGO_MANIFEST_DIR"));
    let source = std::fs::read_to_string(&path).unwrap();
    let capture = Capture::default();
    let mut vm = Vm::with_prelude();
    vm.eval_str(include_str!("../lib/Test.slight")).unwrap();
    vm.gc_stress = stress;
    vm.out = Box::new(capture.clone());
    let result = vm.eval_str(&source);
    let output = String::from_utf8(capture.0.borrow().clone()).unwrap();
    let value = result.unwrap_or_else(|e| panic!("{name}: {e}\n{output}"));
    assert_eq!(vm.show(value), "#t", "{name} reported failures:\n{output}");
    assert!(!output.contains("not ok"), "{name}:\n{output}");
    output
}

/// What a heap came to: its size, and the most cells a collection found
/// live.
fn cells(vm: &Vm) -> (usize, usize) {
    (vm.heap.capacity(), vm.heap.peak_live)
}

/// Requires that a program run for longer, in a machine of its own, left a
/// heap no larger and with no more live in it. A long run is
/// compared with a short one, and not with a number of cells, because the
/// libraries' own data and the size the heap starts at both move that
/// number. The allowance is for where the collections happen to fall, and
/// for a step that needs more than is free and adds a few hundred cells,
/// once.
fn assert_bounded(what: &str, short: (usize, usize), long: (usize, usize)) {
    assert!(long.0 <= short.0 + 512, "{what}: the heap grew from {} cells to {} with more work", short.0, long.0);
    assert!(long.1 <= short.1 + 128, "{what}: live cells grew from {} to {} with more work", short.1, long.1);
}

fn check(name: &str, stress: bool) {
    let normal = run_file(name, false);
    assert!(normal.lines().filter(|l| l.starts_with("ok ")).count() > 5);
    if stress {
        assert_eq!(normal, run_file(name, true), "{name} changed under gc stress");
    }
}

#[test]
fn numbers() {
    // Not compared under stress: (rand) differs between runs only in value,
    // but run it anyway to exercise the collector.
    check("numbers", false);
    run_file("numbers", true);
}

#[test]
fn strings() {
    check("strings", true);
}

#[test]
fn language() {
    check("language", true);
}

#[test]
fn process() {
    check("process", false);
}

#[test]
fn records() {
    check("records", true);
}

#[test]
fn a_process_that_dies_unobserved_reports_itself() {
    let capture = Capture::default();
    let mut vm = Vm::with_prelude();
    vm.out = Box::new(capture.clone());
    let v = vm
        .eval_named(
            "t",
            "(defun worker (x)
               (+ 1 (car x)))
             (proc/run (lambda () (fork (worker 5)) (proc/yield) :main-carries-on))",
        )
        .unwrap();
    assert_eq!(vm.show(v), "main-carries-on");
    let output = String::from_utf8(capture.0.borrow().clone()).unwrap();
    assert_eq!(output, "process 2 died: (error not-a-pair 5)\n    in worker (t:2)\n");
}

#[test]
fn processes_survive_the_collector() {
    // A ring of processes passing a token, collecting before every step.
    let mut vm = Vm::with_prelude();
    vm.gc_stress = true;
    let v = vm
        .eval_str(
            "(defun node (next) (let n (proc/recv)) (proc/send next (+ n 1)) (node next))
             (defun ring (n next) (if (== n 0) next (ring (dec n) (fork (node next)))))
             (proc/run (lambda () (proc/send (ring 5 (proc/self)) 0) (proc/recv)))",
        )
        .unwrap();
    assert_eq!(vm.show(v), "5");
}

#[test]
fn finished_processes_leave_nothing_behind() {
    // 20,000 children spawned and joined in turn: the heap must not grow
    // with the number of processes that have ever existed.
    let run = |n: u32| {
        let mut vm = Vm::with_prelude();
        let v = vm
            .eval_str(&format!(
                "(defun churn (n acc) (if (== n 0) acc (churn (dec n) (+ acc (proc/join (fork 1))))))
                 (proc/run (lambda () (churn {n} 0)))"
            ))
            .unwrap();
        assert_eq!(vm.show(v), n.to_string());
        cells(&vm)
    };
    assert_bounded("children joined", run(2000), run(20000));
}

#[test]
fn addresses_nobody_holds_are_closed() {
    // 20,000 asks, each with an address of its own. The collector closes an
    // address once nothing refers to it, and its slot is given out again:
    // an address made afterwards must be in a low slot, and the heap small.
    let run = |n: u32| {
        let mut vm = Vm::with_prelude();
        let v = vm
            .eval_str(&format!(
                "(defun server (n) (let m (proc/recv)) (proc/reply (car m) n) (server (inc n)))
                 (defun churn (s n) (when (> n 0) (proc/ask s ()) (churn s (dec n))))
                 (proc/run (lambda ()
                     (let s (proc/detach (fork (server 0))))
                     (churn s {n})
                     (list (proc/ask s ()) (str/repr (proc/address)))))"
            ))
            .unwrap();
        let shown = vm.show(v);
        let slot: u32 = shown
            .strip_prefix(&format!("({n} \"#<address "))
            .and_then(|rest| rest.strip_suffix(">\")"))
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("unexpected result {shown}"));
        assert!(slot < 4096, "address slots are not reused: {slot}");
        cells(&vm)
    };
    assert_bounded("asks", run(2000), run(20000));
}

#[test]
fn monitors_with_nobody_to_tell_are_forgotten() {
    // 20,000 monitors on one long-lived process, each telling an address
    // that is dropped at once and never stopped by hand. A monitor does not
    // keep its address alive, and goes when the address does.
    fn monitors(vm: &mut Vm, _: &[slight::Word]) -> slight::machine::Step<slight::Word> {
        Ok(vm.number(vm.monitors() as f64))
    }
    let mut vm = Vm::with_prelude();
    vm.add_builtin("test/monitors", Some(0), monitors, "(test/monitors)", "How many monitors there are.");
    let v = vm
        .eval_str(
            "(defun churn (s n) (when (> n 0) (proc/monitor s (proc/address)) (churn s (dec n))))
             (proc/run (lambda ()
                 (let s (proc/detach (fork (proc/recv))))
                 (churn s 20000)
                 (list (< (test/monitors) 4096) (str/repr (proc/address)))))",
        )
        .unwrap();
    let shown = vm.show(v);
    let slot: u32 = shown
        .strip_prefix("(#t \"#<address ")
        .and_then(|rest| rest.strip_suffix(">\")"))
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("unexpected result {shown}"));
    assert!(slot < 4096, "address slots are not reused: {slot}");
}

#[test]
fn joining_several_leaves_nothing_behind() {
    // 5,000 rounds of four children joined together. Their results must be
    // taken, as proc/join takes one, or the parent would hold them all.
    // Those not waited for are killed, which for a parent keeps nothing,
    // and detached, since one that had already finished cannot be killed
    // and its result would be held.
    for join in ["(proc/join-all kids)", "(proc/join-any kids)", "(proc/join-race kids)"] {
        let run = |n: u32| {
            let mut vm = Vm::with_prelude();
            let v = vm
                .eval_str(&format!(
                    "(defun churn (n)
                         (when (> n 0)
                             (let kids (list (fork (list n n n n)) (fork n) (fork (proc/yield) n) (fork n)))
                             {join}
                             (map proc/kill kids)
                             (map proc/detach kids)
                             (churn (dec n))))
                     (proc/run (lambda () (churn {n}) :done))"
                ))
                .unwrap();
            assert_eq!(vm.show(v), "done");
            cells(&vm)
        };
        assert_bounded(join, run(500), run(5000));
    }
}

#[test]
fn a_recv_loop_runs_in_constant_space() {
    // 20,000 messages through a process that loops in (recv ...), every
    // other one fitting nothing and dropped. The loop that takes the next
    // message after a drop, and the tail call in each clause, must not grow.
    let run = |n: usize| {
        let capture = Capture::default();
        let mut vm = Vm::with_prelude();
        vm.out = Box::new(capture.clone());
        let v = vm
            .eval_str(&format!(
                "(defun tally (n) (recv ((:add amount) (tally (+ n amount))) (:stop n)))
                 (defun feed (t n) (when (> n 0) (proc/send t '(add 1)) (proc/send t :noise) (feed t (dec n))))
                 (proc/run (lambda ()
                     (let t (fork (tally 0)))
                     (feed t {n})
                     (proc/send t :stop)
                     (proc/join t)))"
            ))
            .unwrap();
        assert_eq!(vm.show(v), n.to_string());
        let output = String::from_utf8(capture.0.borrow().clone()).unwrap();
        assert_eq!(output.lines().filter(|line| line.contains("dropped a message nothing fits: noise")).count(), n);
        cells(&vm)
    };
    assert_bounded("messages", run(1000), run(10000));
}

#[test]
fn children_nobody_joins_leave_nothing_behind() {
    // 20,000 children, none joined. A fork whose pid is thrown away is
    // detached, and so is one given to proc/detach; neither result may be
    // kept by the parent, which lives throughout.
    for spawn in ["(fork (list n n n n)) (proc/yield)", "(let p (proc/detach (fork (list n n n n)))) (proc/yield)"] {
        let run = |n: u32| {
            let mut vm = Vm::with_prelude();
            let v = vm
                .eval_str(&format!(
                    "(defun churn (n) (when (> n 0) {spawn} (churn (dec n))))
                     (proc/run (lambda () (churn {n}) :done))"
                ))
                .unwrap();
            assert_eq!(vm.show(v), "done");
            cells(&vm)
        };
        assert_bounded(spawn, run(2000), run(20000));
    }
}

#[test]
fn it_does_not_matter_where_a_process_is_stopped() {
    // Every share from the least up, so that each step of the program that
    // can be the last of a turn is.
    let source = include_str!("slight/process.slight");
    let definitions = &source[..source.find("(run-tests").unwrap()];
    let mut vm = Vm::with_prelude();
    vm.eval_str(definitions).unwrap();
    let v = vm.eval_str("(let want (proc/run mixed)) (filter (lambda (share) (ne? (proc/run mixed share) want)) (range 16 80 1))");
    let v = v.unwrap();
    assert_eq!(vm.show(v), "()", "the shares that gave another answer");
}

#[test]
fn stopping_a_process_leaves_nothing_behind() {
    // Stopped 20,000 times inside three handlers, with another process to
    // go first each time.
    let run = |n: u32, share: &str| {
        let mut vm = Vm::with_prelude();
        let v = vm
            .eval_str(&format!(
                "(defun churn (n) (when (> n 0) (sched/preempt) (churn (dec n))))
                 (defun within (n) (try (lambda () (try (lambda () (try (lambda () (churn n) :done) list)) list)) list))
                 (proc/run (lambda () (let p (fork (within {n}))) (within {n}) (proc/join p)){share})"
            ))
            .unwrap();
        assert_eq!(vm.show(v), "done");
        cells(&vm)
    };
    assert_bounded("stops", run(2000, ""), run(20000, ""));
    // and again, stopped by the machine as well
    assert_bounded("stops with a share", run(2000, " 50"), run(20000, " 50"));
}

#[test]
fn prelude() {
    check("prelude", false);
}

#[test]
fn text_is_reclaimed() {
    // Build and drop a megabyte of strings a hundred times over; the arena
    // must not keep it all.
    let mut vm = Vm::with_prelude();
    let v = vm
        .eval_str(
            "(defun churn (n) (when (> n 0) (str/repeat \"0123456789\" 1000) (churn (dec n))))
             (churn 10000)
             (str/len (str/repeat \"ab\" 5))",
        )
        .unwrap();
    assert_eq!(vm.show(v), "10");
    vm.collect();
    assert!(vm.heap.text_bytes() < 64 * 1024, "arena holds {} bytes", vm.heap.text_bytes());
    assert!(vm.heap.collections > 100);
}

#[test]
fn strings_survive_compaction() {
    // Live strings interleaved with garbage must keep their contents as the
    // arena slides them down.
    let mut vm = Vm::with_prelude();
    vm.gc_stress = true;
    let v = vm
        .eval_str(
            "(defun build (n acc)
               (if (== n 0) acc
                   (do (concat \"garbage-\" n)
                       (build (dec n) (cons (concat \"keep-\" n) acc)))))
             (str/join \" \" (build 6 ()))",
        )
        .unwrap();
    assert_eq!(vm.show(v), "\"keep-1 keep-2 keep-3 keep-4 keep-5 keep-6\"");
}

#[test]
fn children_killed_by_their_parent_leave_nothing_behind() {
    // 20,000 children, each killed by its parent while it waits. The
    // parent keeps no (error killed pid) for any of them.
    let run = |n: u32| {
        let mut vm = Vm::with_prelude();
        let v = vm
            .eval_str(&format!(
                "(defun churn (n) (when (> n 0) (let p (fork (proc/recv))) (proc/yield) (proc/kill p) (churn (dec n))))
                 (proc/run (lambda () (churn {n}) :done))"
            ))
            .unwrap();
        assert_eq!(vm.show(v), "done");
        cells(&vm)
    };
    assert_bounded("children killed", run(2000), run(20000));
}

#[test]
fn killed_joiners_leave_nothing_behind() {
    // Children that wait to join a long-lived process and are killed
    // waiting. Each used to stay in that process's list of joiners, with
    // the whole of its continuation, for as long as the process lived.
    let run = |n: u32| {
        let mut vm = Vm::with_prelude();
        let v = vm
            .eval_str(&format!(
                "(defun churn (server n)
                     (when (> n 0)
                         (let joiner (fork (proc/join server)))
                         (proc/yield)
                         (proc/kill joiner)
                         (churn server (dec n))))
                 (proc/run (lambda ()
                     (let server (fork (proc/recv)))
                     (churn server {n})
                     (proc/kill server)
                     :done))"
            ))
            .unwrap();
        assert_eq!(vm.show(v), "done");
        cells(&vm)
    };
    assert_bounded("joiners killed", run(500), run(5000));
}

/// The cells live once a program has run and what it defined is all that
/// is left.
fn live_after(program: &str) -> usize {
    let mut vm = Vm::with_prelude();
    vm.eval_str(program).unwrap();
    vm.collect();
    vm.heap.capacity() - vm.heap.free_count()
}

#[test]
fn a_record_is_one_cell_and_one_for_each_slot() {
    // Five slots: the record's cell and five for its values. The seventh
    // is the cell of the list these are kept in.
    let kept = |n: usize| {
        live_after(&format!(
            "(define point (rec/define :point () '(x y z colour label)))
             (defun make (n acc) (if (== n 0) acc (make (- n 1) (cons (point n n n :red :p) acc))))
             (define kept (make {n} ()))"
        ))
    };
    assert_eq!((kept(3000) - kept(1000)) / 2000, 7);
    // Another with its first slot changed shares the other four: its own
    // cell, one value, and the list's.
    let changed = |n: usize| {
        live_after(&format!(
            "(define point (rec/define :point () '(x y z colour label)))
             (define base (point 0 0 0 :red :p))
             (defun make (n acc) (if (== n 0) acc (make (- n 1) (cons (rec/with base :x n) acc))))
             (define kept (make {n} ()))"
        ))
    };
    assert_eq!((changed(3000) - changed(1000)) / 2000, 3);
    // The same five things in a dictionary, for comparison: each key is a
    // path through a tree, and the paths of five symbols share little.
    let dicts = |n: usize| {
        live_after(&format!(
            "(defun make (n acc)
                 (if (== n 0) acc
                     (make (- n 1) (cons (dict/with () :x n :y n :z n :colour :red :label :p) acc))))
             (define kept (make {n} ()))"
        ))
    };
    assert!((dicts(3000) - dicts(1000)) / 2000 > 40, "a dictionary of five keys is {} cells", (dicts(3000) - dicts(1000)) / 2000);
}

#[test]
fn a_generic_call_is_no_more_steps_than_a_plain_one() {
    // The method is chosen inside the call. The plain function is given
    // the argument a method is given first, so that the two calls are of
    // the same shape.
    let steps = |call: &str, n: u32| {
        let mut vm = Vm::with_prelude();
        vm.eval_str(
            "(defrecord thing () (n))
             (define t (thing 7))
             (define size (gen/define :size 1))
             (gen/add size '(thing) (lambda (next x) 1))
             (defun plain (next x) 1)
             (defgeneric measure (x))
             (defmethod measure ((x thing)) 1)
             (defun plain-one (x) 1)",
        )
        .unwrap();
        let before = vm.steps;
        let v = vm
            .eval_str(&format!("(defun spin (n acc) (if (== n 0) acc (spin (- n 1) (+ acc {call})))) (spin {n} 0)"))
            .unwrap();
        assert_eq!(vm.show(v), n.to_string());
        vm.steps - before
    };
    let each = |call: &str| (steps(call, 1100) - steps(call, 100)) / 1000;
    let (generic, plain) = (each("(size t)"), each("(plain () t)"));
    assert!(generic <= plain, "a generic call is {generic} steps a turn and a plain one {plain}");
    // A method written with defmethod has the same parameters as a plain
    // function would: the one before them costs no step.
    let (method, plain) = (each("(measure t)"), each("(plain-one t)"));
    assert_eq!(method, plain, "a call of a method against a call of a plain function, in steps a turn");
}

#[test]
fn records_and_generic_calls_leave_nothing_behind() {
    // Records made, changed and dropped, and a generic function called
    // with arguments of every pair of five classes, over and over. What
    // it remembers is one entry for each pair of classes, however many
    // calls there are.
    let run = |n: u32| {
        let mut vm = Vm::with_prelude();
        let v = vm
            .eval_str(&format!(
                "(define a (rec/define :a () '(v)))
                 (define b (rec/define :b :a '(w)))
                 (define meet (gen/define :meet 2))
                 (gen/add meet '(any any) (lambda (next x y) 1))
                 (gen/add meet '(a any)   (lambda (next x y) (+ 1 (gen/next next x y))))
                 (gen/add meet '(b a)     (lambda (next x y) (+ 1 (gen/next next x y))))
                 (defun things (n) (list (a n) (b n n) n \"s\" (list n)))
                 (defun each (xs ys acc)
                     (cond ((nil? xs) acc)
                           ((nil? ys) (each (cdr xs) (things 0) acc))
                           (#true (each xs (cdr ys)
                                      (+ acc (+ (meet (car xs) (car ys)) (rec/get (rec/with (b 1 2) :w 0) :w)))))))
                 (defun churn (n acc) (if (== n 0) acc (churn (- n 1) (+ acc (each (things n) (things n) 0)))))
                 (churn {n} 0)"
            ))
            .unwrap();
        assert_eq!(vm.show(v), (n * 37).to_string());
        cells(&vm)
    };
    assert_bounded("generic calls", run(200), run(2000));
}

#[test]
fn uneven_allocation_leaves_nothing_behind() {
    // What is live never changes: one dictionary of 60 keys. Each turn
    // makes a little garbage, a different amount each time, and then one
    // step, (dict/keys d), that needs 60 cells at once: more than the
    // machine keeps in hand. When the free list ran out in that step the
    // heap used to grow by half, with no collection to follow, and it did
    // so again whenever a collection happened to fall badly: 71,442 cells
    // after 16,000 turns, with 306 live. An even loop never showed it,
    // because its collections always fall in the same place. How far it
    // had grown went up and down with the number of turns, so each length
    // is compared with a machine that builds the dictionary and does no
    // turns, not with a shorter run.
    let run = |n: u32| {
        let mut vm = Vm::with_prelude();
        let v = vm
            .eval_str(&format!(
                "(defun build (i d) (if (== i 60) d (build (+ i 1) (dict/put d i i))))
                 (define d (build 0 ()))
                 (defun junk (k acc) (if (== k 0) acc (junk (- k 1) (cons k acc))))
                 (defun turn (n acc)
                     (if (== n 0) acc
                         (do (junk (% (* n n) 23) ())
                             (turn (- n 1) (car (dict/keys d))))))
                 (turn {n} 0)"
            ))
            .unwrap();
        assert_eq!(vm.show(v), "0");
        cells(&vm)
    };
    // The size of the heap is compared with the idle machine's, and what
    // is live with the shortest run's: the idle machine never collects.
    let (idle, short) = (run(0).0, run(1000));
    assert_bounded("1000 uneven turns", (idle, short.1), short);
    for turns in [4000, 16000] {
        assert_bounded(&format!("{turns} uneven turns"), (idle, short.1), run(turns));
    }
}

#[test]
fn a_large_step_grows_the_heap_once() {
    // One step that needs 3,000 cells: splitting a text into its words. The
    // heap has to grow to let the first one finish. After that the machine
    // keeps that much in hand, so the same step never grows it again.
    let run = |n: u32| {
        let mut vm = Vm::with_prelude();
        let v = vm
            .eval_str(&format!(
                "(define text (str/repeat \"word \" 3000))
                 (defun turn (n acc) (if (== n 0) acc (turn (- n 1) (list/length (str/split text \" \")))))
                 (turn {n} 0)"
            ))
            .unwrap();
        assert_eq!(vm.show(v), "3001");
        assert!(vm.reserve >= 3000, "the reserve is {} cells", vm.reserve);
        cells(&vm)
    };
    assert_bounded("large steps", run(4), run(40));
}
