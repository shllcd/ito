use std::ffi::OsString;
use std::process::{Command, ExitCode};

fn tier_of(name: &str) -> Option<usize> {
    match name {
        "ito_core" => Some(0),
        "ito_idl" => Some(1),
        "ito_build" | "ito_transport" => Some(2),
        "ito" | "bench_schema" => Some(3),
        "notes" | "ito_bench" | "xtask" => Some(4),
        _ => None,
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let passed = match args.get(1).map(String::as_str) {
        Some("ci") => ci(),
        Some("check-deps") => check_deps(),
        Some("bench") => bench(&args[2..]),
        _ => {
            eprintln!("usage: cargo xtask <ci|check-deps|bench>");
            false
        }
    };
    if passed { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn bench(extra: &[String]) -> bool {
    let mut args = vec!["run", "--release", "-p", "ito_bench"];
    let mut json = false;
    let mut bench_args = Vec::new();
    for arg in extra {
        if arg == "--json" {
            json = true;
        } else {
            bench_args.push(arg.as_str());
        }
    }
    if json {
        args.extend(["--features", "json"]);
    }
    args.push("--");
    args.extend(bench_args);
    run(&args)
}

fn ci() -> bool {
    run(&["fmt", "--all", "--check"])
        && clippy(&["--workspace", "--all-targets"])
        && check_deps()
        && run(&["check", "-p", "ito_core", "--locked"])
        && run(&["check", "-p", "ito_transport", "--no-default-features", "--locked"])
        && clippy(&["-p", "ito_transport", "--all-targets", "--features", "http"])
        && clippy_json()
        && run(&["test", "--workspace", "--locked"])
        && run(&["test", "--workspace", "--features", "json", "--locked"])
        && run(&["test", "-p", "ito_transport", "--features", "http", "--locked"])
}

fn clippy_json() -> bool {
    let mut args = vec!["-p", "ito_core", "-p", "notes", "-p", "ito_bench", "--all-targets"];
    args.extend(["--features", "json"]);
    clippy(&args)
}

fn clippy(args: &[&str]) -> bool {
    let mut command = vec!["clippy"];
    command.extend_from_slice(args);
    command.extend_from_slice(&["--locked", "--", "-D", "warnings"]);
    run(&command)
}

fn check_deps() -> bool {
    eprintln!("==> cargo xtask check-deps");
    let output = match cargo(&["metadata", "--format-version", "1", "--no-deps"]).output() {
        Ok(output) if output.status.success() => output.stdout,
        Ok(output) => {
            eprintln!("cargo metadata failed: {}", String::from_utf8_lossy(&output.stderr));
            return false;
        }
        Err(error) => {
            eprintln!("cargo metadata: {error}");
            return false;
        }
    };
    let metadata: serde_json::Value = match serde_json::from_slice(&output) {
        Ok(metadata) => metadata,
        Err(error) => {
            eprintln!("cargo metadata is not JSON: {error}");
            return false;
        }
    };
    let packages = metadata["packages"].as_array().map(Vec::as_slice).unwrap_or_default();
    let mut violations = Vec::new();
    for package in packages {
        let Some(name) = package["name"].as_str() else { continue };
        let Some(tier) = tier_of(name) else {
            violations.push(format!("{name} is not listed in TIERS"));
            continue;
        };
        let deps = package["dependencies"].as_array().map(Vec::as_slice).unwrap_or_default();
        for dep in deps.iter().filter_map(|dep| dep["name"].as_str()) {
            let Some(dep_tier) = tier_of(dep) else { continue };
            if dep_tier >= tier {
                violations.push(format!("{name} (tier {tier}) cannot depend on {dep} (tier {dep_tier})"));
            }
        }
    }
    if violations.is_empty() {
        return true;
    }
    for violation in violations {
        eprintln!("tier violation: {violation}");
    }
    false
}

fn cargo(args: &[&str]) -> Command {
    let mut command = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo")));
    command.args(args);
    command
}

fn run(args: &[&str]) -> bool {
    eprintln!("==> cargo {}", args.join(" "));
    match cargo(args).status() {
        Ok(status) => status.success(),
        Err(error) => {
            eprintln!("{error}");
            false
        }
    }
}
