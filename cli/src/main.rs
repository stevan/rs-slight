use std::io::{BufRead, Write};

use slight::Vm;
use slight_cli::tty;

fn main() {
    let mut stats = false;
    let mut stress = false;
    let mut prelude = true;
    let mut files = Vec::new();
    let mut script_args = Vec::new();
    let mut rest = false;
    for arg in std::env::args().skip(1) {
        if rest {
            script_args.push(arg);
            continue;
        }
        match arg.as_str() {
            "--" => rest = true,
            "--stats" => stats = true,
            "--gc-stress" => stress = true,
            "--no-prelude" => prelude = false,
            _ => files.push(arg),
        }
    }
    let mut vm = if prelude { Vm::with_prelude() } else { Vm::new() };
    vm.gc_stress = stress;
    tty::install(&mut vm, tty::Mode::Real);
    // Whatever goes wrong, give the terminal back before saying so.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tty::restore();
        default_hook(info);
    }));
    vm.set_argv(&script_args);

    let mut failed = false;
    if files.is_empty() {
        let stdin = std::io::stdin();
        print!("> ");
        let _ = std::io::stdout().flush();
        for line in stdin.lock().lines() {
            let Ok(line) = line else { break };
            match vm.eval_named("<repl>", &line) {
                Ok(value) => println!("{}", vm.show(value)),
                Err(message) => {
                    tty::shutdown(&mut vm);
                    println!("error: {message}")
                }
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
        let result = vm.eval_named(file, &source);
        tty::shutdown(&mut vm);
        if let Err(message) = result {
            eprintln!("{file}: {message}");
            failed = true;
            break;
        }
    }

    if stats {
        vm.collect();
        let heap = &vm.heap;
        eprintln!(
            "steps {}  collections {}  heap {} cells + {} text bytes ({} KB)  live {} cells  debug tables {} bytes",
            vm.steps,
            heap.collections,
            heap.capacity(),
            heap.text_bytes(),
            heap.bytes() / 1024,
            heap.capacity() - heap.free_count(),
            vm.debug_bytes(),
        );
    }
    if failed {
        std::process::exit(1);
    }
}
