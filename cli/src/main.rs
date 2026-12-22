use std::io::{BufRead, Write};

use slight::Vm;
use slight_cli::tty;

fn main() {
    let mut stats = false;
    let mut stress = false;
    let mut prelude = true;
    let mut profile = false;
    let mut browse = false;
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
            "--profile" => profile = true,
            "--browse" => browse = true,
            _ => files.push(arg),
        }
    }
    let mut vm = if prelude { Vm::with_prelude() } else { Vm::new() };
    vm.gc_stress = stress;
    tty::install(&mut vm, tty::Mode::Real);
    #[cfg(feature = "net")]
    slight_cli::net::install(&mut vm);
    // Whatever goes wrong, give the terminal back before saying so.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tty::restore();
        default_hook(info);
    }));
    vm.set_argv(&script_args);
    if profile {
        vm.profile = Some(Default::default());
    }

    let mut failed = false;
    if files.is_empty() && !browse {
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
        let result = vm.eval_file(file, &source);
        tty::shutdown(&mut vm);
        if let Err(message) = result {
            eprintln!("{file}: {message}");
            failed = true;
            break;
        }
    }

    // --browse: with the files loaded, open the documentation browser on them
    if browse && !failed {
        let result = vm.eval_named("<browse>", "(browser/run)");
        tty::shutdown(&mut vm);
        if let Err(message) = result {
            eprintln!("{message}");
            failed = true;
        }
    }

    if let Some(counts) = vm.profile.take() {
        let total: u64 = counts.values().sum();
        let mut rows: Vec<_> = counts.into_iter().collect();
        rows.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        eprintln!("steps by function ({total} in all):");
        for (name, n) in rows.iter().take(25) {
            eprintln!("  {:5.1}%  {:>12}  {}", *n as f64 * 100.0 / total as f64, n, name);
        }
    }
    if stats {
        let (collections, collect_time, marked) = (vm.heap.collections, vm.heap.collect_time, vm.heap.cells_marked);
        vm.collect();
        let heap = &vm.heap;
        eprintln!(
            "collector: {} runs, {:.2} s, {} cells marked in all, peak live {} cells, reserve {} cells",
            collections,
            collect_time.as_secs_f64(),
            marked,
            heap.peak_live,
            vm.reserve,
        );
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
