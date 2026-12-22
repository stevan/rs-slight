//! The examples that use records and generic functions are run, and what
//! they print is checked: an example that no longer does what its comments
//! say is worse than none.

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

fn printed_by(name: &str, stress: bool) -> String {
    let path = format!("{}/examples/{name}.slight", env!("CARGO_MANIFEST_DIR"));
    let source = std::fs::read_to_string(&path).unwrap();
    let capture = Capture::default();
    let mut vm = Vm::with_prelude();
    vm.gc_stress = stress;
    vm.out = Box::new(capture.clone());
    vm.eval_file(&path, &source).unwrap_or_else(|e| panic!("{name}: {e}"));
    let output = capture.0.borrow().clone();
    String::from_utf8(output).unwrap()
}

/// Run an example, and again collecting before every step: both must
/// print the same, and it must be this.
fn check(name: &str, expected: &str) {
    let printed = printed_by(name, false);
    assert_eq!(printed, expected, "examples/{name}.slight");
    assert_eq!(printed_by(name, true), printed, "examples/{name}.slight changed under gc stress");
}

#[test]
fn shapes() {
    check("shapes", SHAPES);
}

#[test]
fn collide() {
    check("collide", COLLIDE);
}

#[test]
fn expr() {
    check("expr", EXPR);
}

#[test]
fn account() {
    check("account", ACCOUNT);
}

const SHAPES: &str = concat!(
    "dot: a shape/circle of area 3\n",
    "door: a shape/rect of area 6\n",
    "tile: a shape/square of area 4, which is also a shape/rect\n",
    "three times the size:\n",
    "dot: a shape/circle of area 28\n",
    "door: a shape/rect of area 54\n",
    "tile: a shape/square of area 36, which is also a shape/rect\n",
    "and the first is still #<shape/circle \"dot\" 1>\n",
);

const COLLIDE: &str = concat!(
    "rock into rock      both shatter\n",
    "rock into dock      they bounce apart\n",
    "rock into scout     the ship is holed\n",
    "rock into hauler    the ship is holed\n",
    "dock into rock      they bounce apart\n",
    "dock into dock      they bounce apart\n",
    "dock into scout     they bounce apart\n",
    "dock into hauler    they bounce apart\n",
    "scout into rock     the ship is holed\n",
    "scout into dock     the ship docks\n",
    "scout into scout    they bounce apart\n",
    "scout into hauler   they bounce apart\n",
    "hauler into rock    the ship is holed\n",
    "hauler into dock    the ship docks and unloads\n",
    "hauler into scout   they bounce apart\n",
    "hauler into hauler  they bounce apart\n",
    "\n",
    "the methods are for:\n",
    "    (any any)\n",
    "    (thing/asteroid thing/asteroid)\n",
    "    (thing/ship thing/asteroid)\n",
    "    (thing/ship thing/station)\n",
    "    (thing/freighter thing/station)\n",
    "    (thing/asteroid any)\n",
);

const EXPR: &str = concat!(
    "f(x)   = ((3 * x * x + 2 * x) + 7)\n",
    "f(5)   = 92\n",
    "f'(x)  = (3 * (x + x) + 2)\n",
    "f'(5)  = 32\n",
    "f''(x) = 6\n",
    "f has 11 nodes, and f' has 7\n",
    "g(x)   = (-x * x + 1)\n",
    "g(5)   = -24\n",
    "g'(x)  = -(x + x)\n",
    "g''(x) = -2\n",
    "g has 3 nodes, counting what is under the minus as none\n",
);

const ACCOUNT: &str = concat!(
    "Ada pays in 50:        (ok 150)\n",
    "Ada takes out 500:     (refused 150)\n",
    "Ada is paid interest:  (ok 158)\n",
    "Bo takes out 60:       (ok -40)\n",
    "Bo takes out 60 more:  (refused -40)\n",
    "Bo is paid interest:   (not-understood msg/interest)\n",
    "Bo pays in 100:        (ok 60)\n",
    "balances:              (158 60)\n",
    "after twenty more:     368\n",
);
