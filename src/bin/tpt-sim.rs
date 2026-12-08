//! The `tpt-sim` command. It runs a script against the simulated network, which is also
//! a replay: the same seed and script print the same transcript and the same log root.
//! It can also print a report from an audit log file.
//!
//! Usage:
//!   tpt-sim [--seed N] [--script FILE] [--log FILE] [--faults REQUEST RESPONSE]
//!   tpt-sim report LOG_FILE
//!
//! Without --script, commands are read from stdin. See `src/script.rs` for the commands.
//! --log writes the audit log to a new file as the run goes; an existing file is never
//! overwritten. `report` opens the file to read it, which also trims a torn final
//! record left by a crash.
//!
//! Build with: `cargo run --features cli --bin tpt-sim -- ...`

use std::fs;
use std::io::{self, Read};
use std::path::Path;
use std::process::ExitCode;

use tpt_mnemosyne_store::FileStore;
use tpt_payments_sim::network::Faults;
use tpt_payments_sim::{default_policy, report, script, Simulation};

const USAGE: &str = "usage:\n  tpt-sim [--seed N] [--script FILE] [--log FILE] [--faults REQUEST RESPONSE]\n  tpt-sim report LOG_FILE";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("report") {
        return report_command(&args[1..]);
    }
    run_command(&args)
}

fn report_command(args: &[String]) -> ExitCode {
    let [path] = args else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    if !Path::new(path).exists() {
        eprintln!("no such log file: {path}");
        return ExitCode::from(1);
    }
    match FileStore::open(path) {
        Ok((store, _)) => {
            print!("{}", report::render(store.log()));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("cannot read {path}: {e}");
            ExitCode::from(1)
        }
    }
}

/// The next value after a flag, or an error naming the flag.
fn value<'a>(it: &mut impl Iterator<Item = &'a String>, flag: &str) -> Result<&'a str, String> {
    it.next()
        .map(String::as_str)
        .ok_or_else(|| format!("{flag} needs a value"))
}

fn parse<T: std::str::FromStr>(text: &str, flag: &str) -> Result<T, String> {
    text.parse()
        .map_err(|_| format!("{flag}: cannot read {text:?}"))
}

fn run_command(args: &[String]) -> ExitCode {
    let mut seed: u64 = 42;
    let mut script_path: Option<String> = None;
    let mut log_path: Option<String> = None;
    let mut faults = Faults::default();

    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let parsed = match flag.as_str() {
            "--seed" => value(&mut it, flag).and_then(|v| parse(v, flag)).map(|v| seed = v),
            "--script" => value(&mut it, flag).map(|v| script_path = Some(v.to_string())),
            "--log" => value(&mut it, flag).map(|v| log_path = Some(v.to_string())),
            "--faults" => value(&mut it, flag).and_then(|req| {
                let request = parse(req, flag)?;
                let response = parse(value(&mut it, flag)?, flag)?;
                faults = Faults {
                    drop_request_permille: request,
                    drop_response_permille: response,
                };
                Ok(())
            }),
            _ => Err(format!("unknown argument {flag:?}")),
        };
        if let Err(message) = parsed {
            eprintln!("{message}\n{USAGE}");
            return ExitCode::from(2);
        }
    }

    let source = match &script_path {
        Some(path) => fs::read_to_string(path).map_err(|e| format!("cannot read {path}: {e}")),
        None => {
            let mut text = String::new();
            io::stdin()
                .read_to_string(&mut text)
                .map(|_| text)
                .map_err(|e| format!("cannot read stdin: {e}"))
        }
    };
    let source = match source {
        Ok(text) => text,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };

    let mut sim = Simulation::new(seed, faults, default_policy());
    if let Some(path) = &log_path {
        if Path::new(path).exists() {
            eprintln!("{path} already exists; choose a new path or remove it first");
            return ExitCode::from(1);
        }
        let attached = FileStore::open(path)
            .map_err(|e| e.to_string())
            .and_then(|(store, _)| sim.attach_store(store).map_err(|e| e.to_string()));
        if let Err(message) = attached {
            eprintln!("cannot write {path}: {message}");
            return ExitCode::from(1);
        }
    }

    match script::run(&mut sim, &source) {
        Ok(transcript) => {
            print!("{transcript}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(1)
        }
    }
}
