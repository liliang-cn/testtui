#[cfg(feature = "ai")]
mod ai;
mod cli;
#[cfg(feature = "mcp")]
mod mcp;
mod dur;
mod keys;
mod matcher;
mod model;
mod report;
mod runner;
mod screen;
mod session;
mod snapshot;

use clap::Parser;
use cli::{Cli, Command, Format};

fn main() {
    let cli = Cli::parse();
    match cli.command {
        Command::Run(args) => {
            let files = cli::discover(&args.paths);
            if files.is_empty() {
                eprintln!("no .tui.yaml files found");
                std::process::exit(2);
            }

            let opts_update = args.update;
            let opts_scale = args.timeout_scale;
            let filter = args.filter.clone();

            // Parse + run. Parallelism via a simple scoped thread pool.
            let jobs = args.jobs.unwrap_or_else(|| std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1));
            let outcomes = run_all(&files, jobs, opts_update, opts_scale, filter.as_deref());

            match args.format {
                Format::Human => report::print_human(&outcomes, !args.no_color),
                Format::Json => report::print_json(&outcomes),
            }
            #[cfg(feature = "ai")]
            if args.heal && report::exit_code(&outcomes) == 1 {
                match ai::provider::resolve(args.provider.as_deref(), None, None) {
                    Ok(cfg) => {
                        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
                        match rt.block_on(ai::heal::heal(&cfg, &outcomes)) {
                            Ok(rep) => { println!("\n=== heal triage ===\n{rep}"); }
                            Err(e) => eprintln!("heal failed: {e}"),
                        }
                    }
                    Err(e) => eprintln!("heal config error: {e}"),
                }
            }
            std::process::exit(report::exit_code(&outcomes));
        }
        #[cfg(feature = "ai")]
        Command::Gen(args) => {
            let cfg = match ai::provider::resolve(args.provider.as_deref(), args.base_url.as_deref(), args.model.as_deref()) {
                Ok(c) => c,
                Err(e) => { eprintln!("config error: {e}"); std::process::exit(2); }
            };
            let params = ai::gen::GenParams {
                cmd: args.cmd.clone(),
                size: parse_size(&args.size),
                goal: args.goal.clone(),
                name: args.name.clone(),
                out_dir: std::path::PathBuf::from(&args.out),
                max_steps: args.max_steps,
            };
            let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
            match rt.block_on(ai::gen::gen(&cfg, params)) {
                Ok(path) => {
                    println!("wrote {}", path.display());
                    println!("{}", ai::gen::dry_run(&path));
                }
                Err(e) => { eprintln!("gen failed: {e}"); std::process::exit(1); }
            }
        }
        #[cfg(feature = "ai")]
        Command::Explore(args) => {
            let cfg = match ai::provider::resolve(args.provider.as_deref(), args.base_url.as_deref(), args.model.as_deref()) {
                Ok(c) => c, Err(e) => { eprintln!("config error: {e}"); std::process::exit(2); }
            };
            let params = ai::explore::ExploreParams {
                cmd: args.cmd.clone(), size: parse_size(&args.size),
                out: std::path::PathBuf::from(&args.out), max_steps: args.max_steps,
            };
            let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
            match rt.block_on(ai::explore::explore(&cfg, params)) {
                Ok(path) => println!("wrote {}", path.display()),
                Err(e) => { eprintln!("explore failed: {e}"); std::process::exit(1); }
            }
        }
        #[cfg(feature = "mcp")]
        Command::Mcp(args) => {
            let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
            if let Err(e) = rt.block_on(mcp::serve::run(std::path::PathBuf::from(&args.snap_dir))) {
                eprintln!("mcp server error: {e}");
                std::process::exit(1);
            }
        }
    }
}

#[cfg(feature = "ai")]
fn parse_size(s: &str) -> [u16; 2] {
    let mut it = s.split(',').filter_map(|x| x.trim().parse().ok());
    [it.next().unwrap_or(80), it.next().unwrap_or(24)]
}

fn run_all(
    files: &[std::path::PathBuf], jobs: usize, update: bool, scale: f64, filter: Option<&str>,
) -> Vec<report::FileOutcome> {
    use std::sync::{Arc, Mutex};
    let queue = Arc::new(Mutex::new(files.to_vec()));
    let results = Arc::new(Mutex::new(Vec::new()));
    let mut handles = Vec::new();
    let filter = filter.map(|s| s.to_string());

    for _ in 0..jobs.max(1) {
        let queue = Arc::clone(&queue);
        let results = Arc::clone(&results);
        let filter = filter.clone();
        handles.push(std::thread::spawn(move || loop {
            let next = { queue.lock().unwrap().pop() };
            let Some(path) = next else { break };
            let text = match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(e) => {
                    results.lock().unwrap().push(report::FileOutcome {
                        name: path.display().to_string(), path: path.display().to_string(),
                        status: report::Status::Error,
                        steps: vec![report::StepOutcome { index: 0, kind: "read".into(), status: report::Status::Error, message: Some(format!("{e}")), screen: None, diff: None }],
                    });
                    continue;
                }
            };
            let test = match model::parse_file(&text) {
                Ok(t) => t,
                Err(e) => {
                    results.lock().unwrap().push(report::FileOutcome {
                        name: path.display().to_string(), path: path.display().to_string(),
                        status: report::Status::Error,
                        steps: vec![report::StepOutcome { index: 0, kind: "parse".into(), status: report::Status::Error, message: Some(format!("{e}")), screen: None, diff: None }],
                    });
                    continue;
                }
            };
            if let Some(f) = &filter {
                if !test.name.contains(f.as_str()) { continue; }
            }
            // A panic in run_file must not vanish (phantom pass): catch it and
            // surface it as an Error outcome (exit 2).
            let outcome = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                runner::run_file(&test, &path, &runner::RunOpts { update, timeout_scale: scale })
            })) {
                Ok(o) => o,
                Err(info) => {
                    let msg = info
                        .downcast_ref::<&str>().map(|s| s.to_string())
                        .or_else(|| info.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "unknown panic".to_string());
                    report::FileOutcome {
                        name: test.name.clone(), path: path.display().to_string(),
                        status: report::Status::Error,
                        steps: vec![report::StepOutcome {
                            index: 0, kind: "panic".into(), status: report::Status::Error,
                            message: Some(format!("run_file panicked: {msg}")),
                            screen: None, diff: None,
                        }],
                    }
                }
            };
            results.lock().unwrap().push(outcome);
        }));
    }
    for h in handles { let _ = h.join(); }
    Arc::try_unwrap(results).unwrap().into_inner().unwrap()
}
