use slight::Vm;

fn run_with(src: &str, stress: bool) -> Result<String, String> {
    let mut vm = Vm::with_prelude();
    vm.gc_stress = stress;
    vm.out = Box::new(std::io::sink());
    // keep the message, drop the stack trace
    let value = vm.eval_str(src).map_err(|e| e.lines().next().unwrap_or("").to_string())?;
    Ok(vm.show(value))
}

/// Run normally and again collecting before every step; both must agree.
pub fn run(src: &str) -> Result<String, String> {
    let normal = run_with(src, false);
    let stressed = run_with(src, true);
    assert_eq!(normal, stressed, "result changed under gc stress");
    normal
}

/// For programs too large to collect on every step.
pub fn ok_fast(src: &str) -> String {
    run_with(src, false).expect("program failed")
}

pub fn ok(src: &str) -> String {
    run(src).expect("program failed")
}
