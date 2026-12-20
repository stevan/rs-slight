//! The examples in docs/language.md are run: every `; => value` comment in
//! a ```lisp block is checked against what the code before it evaluates to.

use slight::Vm;

#[test]
fn the_examples_in_the_language_guide_are_true() {
    let guide = include_str!("../docs/language.md");
    let mut checked = 0;
    let mut in_block = false;
    let mut vm = Vm::with_prelude();
    vm.out = Box::new(std::io::sink());
    let mut pending = String::new();
    for (number, line) in guide.lines().enumerate() {
        if line.starts_with("```") {
            // each block is checked in a machine of its own
            in_block = line.trim() == "```lisp";
            vm = Vm::with_prelude();
            vm.out = Box::new(std::io::sink());
            pending.clear();
            continue;
        }
        if !in_block {
            continue;
        }
        pending.push_str(line);
        pending.push('\n');
        let Some((_, expected)) = line.split_once("; => ") else { continue };
        let value = vm
            .eval_named("guide", &pending)
            .unwrap_or_else(|e| panic!("docs/language.md:{}: {e}\n{pending}", number + 1));
        assert_eq!(vm.show(value), expected.trim(), "docs/language.md:{}\n{pending}", number + 1);
        pending.clear();
        checked += 1;
    }
    assert!(checked > 80, "only {checked} examples were checked");
}
