mod bench;
mod monty_worker;

use std::{num::NonZeroUsize, sync::Arc};

#[global_allocator]
static ALLOC: monty_alloc::LimitedAllocator = monty_alloc::LimitedAllocator;

use anyhow::Context;
use clap::{Parser, Subcommand};
use regicideos_core::{Agent, CacheStats, MockModel, ModelResponse, openai::OpenAIClient};
use regicideos_runtime::{ExecutionPolicy, MockRuntime, MontyRuntime, RunOutput, Workspace};
use regicideos_tools::{NoopHost, WorkspaceHost};
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(name = "regicideos", about = "RegicideOS code-mode agent harness")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Runs the deterministic Phase 1 three-turn session.
    Demo,
    /// Runs a prompt through the configured provider and local Monty runtime.
    Run {
        /// User task for the agent.
        prompt: String,
        /// Maximum number of model requests.
        #[arg(long, default_value = "32")]
        max_turns: NonZeroUsize,
    },
    /// Runs a YAML benchmark task list.
    Bench {
        /// YAML file containing prompt, setup, and checker entries.
        tasks: std::path::PathBuf,
        /// Expose primitives as separate tools instead of code mode.
        #[arg(long)]
        baseline: bool,
        /// Use deterministic local model scripts.
        #[arg(long)]
        mock: bool,
    },
    /// Prints accumulated provider token and cache statistics.
    Stats,
    #[command(hide = true)]
    Subprocess,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .init();

    match Cli::parse().command {
        Command::Demo => demo().await,
        Command::Run { prompt, max_turns } => run(prompt, max_turns).await,
        Command::Bench {
            tasks,
            baseline,
            mock,
        } => bench::run(tasks, baseline, mock).await,
        Command::Stats => show_stats(),
        Command::Subprocess => {
            let code = monty_worker::run(false);
            if code != std::process::ExitCode::SUCCESS {
                std::process::exit(1);
            }
            Ok(())
        }
    }
}

async fn run(prompt: String, max_turns: NonZeroUsize) -> anyhow::Result<()> {
    let model = Arc::new(OpenAIClient::from_env()?);
    let workspace = Workspace::new(std::env::current_dir()?)?;
    let runtime = Arc::new(MontyRuntime::new(workspace.clone(), ExecutionPolicy::default()).await?);
    let host = Arc::new(WorkspaceHost::new(workspace.clone())?);
    let mut agent = Agent::new(model, runtime, host, max_turns);
    let session = agent.run(&prompt).await?;
    let response = session.final_response().to_owned();
    drop(session);
    let stats = agent.stats().clone();
    persist_stats(&workspace, &stats)?;
    writeln_stdout(&response)
}

fn stats_file(workspace: &Workspace) -> std::path::PathBuf {
    workspace.root().join(".regicideos").join("stats.json")
}

fn read_stats(workspace: &Workspace) -> CacheStats {
    std::fs::read_to_string(stats_file(workspace))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn persist_stats(workspace: &Workspace, latest: &CacheStats) -> anyhow::Result<()> {
    let path = stats_file(workspace);
    std::fs::create_dir_all(path.parent().context("stats path has a parent")?)?;
    let mut stats = read_stats(workspace);
    stats.merge(latest);
    std::fs::write(path, serde_json::to_string_pretty(&stats)?)?;
    Ok(())
}

fn show_stats() -> anyhow::Result<()> {
    let workspace = Workspace::new(std::env::current_dir()?)?;
    let stats = read_stats(&workspace);
    writeln_stdout(&serde_json::to_string_pretty(&stats)?)
}

async fn demo() -> anyhow::Result<()> {
    let model = Arc::new(MockModel::new([
        ModelResponse::run_code("call-1", "inspect()"),
        ModelResponse::run_code("call-2", "summarize()"),
        ModelResponse::text("Fixed the parser and verified the tests."),
    ]));
    let runtime = Arc::new(MockRuntime::new([
        RunOutput::string("3 findings"),
        RunOutput::string("summary ready"),
    ]));
    let mut agent = Agent::new(
        model,
        runtime,
        Arc::new(NoopHost),
        NonZeroUsize::new(3).context("three is nonzero")?,
    );
    let session = agent.run("Fix the parser").await?;
    debug_assert_eq!(
        session.final_response(),
        "Fixed the parser and verified the tests."
    );
    writeln_stdout("Scripted demo complete: two mocked run_code calls; no Python was executed.")
}

fn writeln_stdout(message: &str) -> anyhow::Result<()> {
    use std::io::Write;
    writeln!(std::io::stdout().lock(), "{message}")?;
    Ok(())
}
