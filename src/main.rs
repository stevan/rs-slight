use std::io::{BufRead, Write};

use slight::Vm;

fn main() {
    let mut stats = false;
    let mut stress = false;
    let mut prelude = true;
    let mut files = Vec::new();
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--stats" => stats = true,
            "--gc-stress" => stress = true,
            "--no-prelude" => prelude = false,
            _ => files.push(arg),
        }
    }
    let mut vm = if prelude { Vm::with_prelude() } else { Vm::new() };
    vm.gc_stress = stress;

    let mut failed = false;
    if files.is_empty() {
        let stdin = std::io::stdin();
        print!("> ");
        let _ = std::io::stdout().flush();
        for line in stdin.lock().lines() {
            let Ok(line) = line else { break };
            match vm.eval_str(&line) {
                Ok(value) => println!("{}", vm.show(value)),
                Err(message) => println!("error: {message}"),
            }
            print!("> ");
            let _ = std::io::stdout().flush();
        }
        println!();
    }
    for file in &files {
        let source = match std::fs::read_to_string(file) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("{file}: {e}");
                std::process::exit(2);
            }
        };
        if let Err(message) = vm.eval_str(&source) {
            eprintln!("{file}: {message}");
            failed = true;
            break;
        }
    }

    if stats {
        vm.collect();
        let heap = &vm.heap;
        eprintln!(
            "steps {}  collections {}  heap {} cells + {} text bytes ({} KB)  live {} cells",
            vm.steps,
            heap.collections,
            heap.capacity(),
            heap.text_bytes(),
            heap.bytes() / 1024,
            heap.capacity() - heap.free_count(),
        );
    }
    if failed {
        std::process::exit(1);
    }
}
