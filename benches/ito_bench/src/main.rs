mod axum_bench;
mod capnp_bench;
mod http_client;
mod ito_bench;
mod ntex_bench;
mod stats;
mod tonic_bench;
mod volo_bench;

use std::collections::BTreeSet;
use std::process::ExitCode;

use futures::future::BoxFuture;
use stats::{BenchConfig, BenchResult, HTTP_HARNESS, TCP_HARNESS, print_table};

type BoxError = Box<dyn std::error::Error + Send + Sync>;
type Runner = fn(&BenchConfig) -> BoxFuture<'_, Result<BenchResult, BoxError>>;

const HARNESSES: &[(&str, Runner)] = &[
    (TCP_HARNESS, |cfg| Box::pin(ito_bench::run_tcp(cfg))),
    ("axum", |cfg| Box::pin(axum_bench::run(cfg))),
    ("ntex", |cfg| Box::pin(ntex_bench::run(cfg))),
    ("volo-http", |cfg| Box::pin(volo_bench::run(cfg))),
    ("capnp-rpc", |cfg| Box::pin(capnp_bench::run(cfg))),
    ("tonic", |cfg| Box::pin(tonic_bench::run(cfg))),
    (HTTP_HARNESS, |cfg| Box::pin(ito_bench::run_http(cfg))),
];

struct Cli {
    config: BenchConfig,
    only: Option<BTreeSet<String>>,
}

fn parse_cli() -> Result<Cli, String> {
    let mut config = BenchConfig::default();
    let mut only = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--duration-ms" => {
                let val = args.next().ok_or("--duration-ms requires a value")?;
                config.duration_ms = val.parse().map_err(|_| format!("invalid --duration-ms: {val}"))?;
            }
            "--concurrency" => {
                let val = args.next().ok_or("--concurrency requires a value")?;
                config.concurrency = val.parse().map_err(|_| format!("invalid --concurrency: {val}"))?;
            }
            "--payload-bytes" => {
                let val = args.next().ok_or("--payload-bytes requires a value")?;
                config.payload_bytes = val.parse().map_err(|_| format!("invalid --payload-bytes: {val}"))?;
            }
            "--warmup" => {
                let val = args.next().ok_or("--warmup requires a value")?;
                config.warmup_requests = val.parse().map_err(|_| format!("invalid --warmup: {val}"))?;
            }
            "--only" => {
                let val = args.next().ok_or("--only requires a comma-separated list")?;
                let set = val.split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect();
                only = Some(set);
            }
            "--help" | "-h" => {
                print_usage();
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(Cli { config, only })
}

fn should_run(only: &Option<BTreeSet<String>>, name: &str) -> bool {
    match only {
        None => true,
        Some(set) => set.contains(name),
    }
}

fn print_usage() {
    let names: Vec<&str> = HARNESSES.iter().map(|(name, _)| *name).collect();
    eprintln!("usage: cargo xtask bench [--duration-ms N] [--concurrency N] [--payload-bytes N] [--warmup N] [--only {}]", names.join(","));
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = match parse_cli() {
        Ok(cli) => cli,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };

    if let Err(err) = run_all(&cli).await {
        eprintln!("benchmark failed: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

async fn run_all(cli: &Cli) -> Result<(), BoxError> {
    let cfg = &cli.config;
    let mut results: Vec<BenchResult> = Vec::new();
    for (name, runner) in HARNESSES {
        if !should_run(&cli.only, name) {
            continue;
        }
        eprintln!("running {name}...");
        results.push(runner(cfg).await?);
    }
    print_table(cfg, &results)?;
    Ok(())
}
