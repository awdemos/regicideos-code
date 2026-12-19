use std::{num::NonZeroUsize, sync::Arc};

use anyhow::Context;
use clap::{Parser, Subcommand};
use regicideos_core::{Agent, MockModel, ModelResponse};
use regicideos_runtime::{MockRuntime, RunOutput};
use regicideos_tools::NoopHost;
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
    }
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
    println!("{}", session.final_response());
    Ok(())
}
