use std::{num::NonZeroUsize, path::PathBuf, sync::Arc};

use anyhow::Context;
use regicideos_core::{
    Agent, BaselineAgent, CacheStats, MockModel, ModelClient, ModelResponse, ToolCall, Usage,
    openai::OpenAIClient,
};
use regicideos_runtime::{ExecutionPolicy, HostArguments, HostFns, MontyRuntime, Workspace};
use regicideos_tools::WorkspaceHost;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Deserialize)]
struct BenchTask {
    name: String,
    prompt: String,
    setup: String,
    checker: String,
}

#[derive(Debug, Serialize)]
struct TaskMetrics {
    name: String,
    passed: bool,
    cost_usd: f64,
    model_round_trips: u64,
    input_tokens: u64,
    cache_hit_rate: f64,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct BenchReport {
    mode: String,
    tasks: Vec<TaskMetrics>,
    pass_rate: f64,
    mean_cost_usd: f64,
    mean_model_round_trips: f64,
    total_input_tokens: u64,
    mean_cache_hit_rate: f64,
}

pub async fn run(path: PathBuf, baseline: bool, mock: bool) -> anyhow::Result<()> {
    let tasks: Vec<BenchTask> = serde_yaml::from_str(&std::fs::read_to_string(path)?)?;
    let mut metrics = Vec::new();
    for task in tasks {
        metrics.push(run_task(task, baseline, mock).await?);
    }
    let passed = metrics.iter().filter(|task| task.passed).count();
    let count = metrics.len();
    let report = BenchReport {
        mode: if baseline { "baseline" } else { "code" }.to_owned(),
        pass_rate: count_as_f64(passed) / count_as_f64(count.max(1)),
        mean_cost_usd: metrics.iter().map(|task| task.cost_usd).sum::<f64>()
            / count_as_f64(count.max(1)),
        mean_model_round_trips: metrics
            .iter()
            .map(|task| u64_as_f64(task.model_round_trips))
            .sum::<f64>()
            / count_as_f64(count.max(1)),
        total_input_tokens: metrics.iter().map(|task| task.input_tokens).sum(),
        mean_cache_hit_rate: metrics.iter().map(|task| task.cache_hit_rate).sum::<f64>()
            / count_as_f64(count.max(1)),
        tasks: metrics,
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

async fn run_task(task: BenchTask, baseline: bool, mock: bool) -> anyhow::Result<TaskMetrics> {
    let temp = tempfile::tempdir()?;
    let workspace = Workspace::new(temp.path())?;
    let host = Arc::new(WorkspaceHost::new(workspace.clone())?);
    run_script(&host, &task.setup).await?;
    let runtime = Arc::new(MontyRuntime::new(workspace.clone(), ExecutionPolicy::default()).await?);
    let model: Arc<dyn ModelClient> = if mock {
        Arc::new(MockModel::new(mock_responses(&task.name, baseline)))
    } else {
        Arc::new(OpenAIClient::from_env()?)
    };
    let max_turns = NonZeroUsize::new(8).context("eight is nonzero")?;
    let mut error = None;
    let stats = if baseline {
        let mut agent = BaselineAgent::new(model, host.clone(), max_turns);
        match agent.run(&task.prompt).await {
            Ok(_) => agent.stats().clone(),
            Err(cause) => {
                error = Some(cause.to_string());
                CacheStats::default()
            }
        }
    } else {
        let mut agent = Agent::new(model, runtime, host.clone(), max_turns);
        match agent.run(&task.prompt).await {
            Ok(_) => agent.stats().clone(),
            Err(cause) => {
                error = Some(cause.to_string());
                CacheStats::default()
            }
        }
    };
    let passed = match run_script(&host, &task.checker).await {
        Ok(()) => error.is_none(),
        Err(cause) => {
            error.get_or_insert_with(|| cause.to_string());
            false
        }
    };
    let (input_rate, output_rate) = cost_rates();
    let cost = (u64_as_f64(stats.input_tokens) * input_rate
        + u64_as_f64(stats.output_tokens) * output_rate)
        / 1_000_000.0;
    Ok(TaskMetrics {
        name: task.name,
        passed,
        cost_usd: cost,
        model_round_trips: stats.requests,
        input_tokens: stats.input_tokens,
        cache_hit_rate: stats.hit_rate(),
        error,
    })
}

async fn run_script(host: &Arc<WorkspaceHost>, script: &str) -> anyhow::Result<()> {
    let output = host
        .call(
            "bash",
            HostArguments::positional([Value::String(script.to_owned()), Value::from(60)]),
        )
        .await?;
    if output["exit_code"] != 0 {
        anyhow::bail!("script failed: {}", output["stderr"]);
    }
    Ok(())
}

fn cost_rates() -> (f64, f64) {
    let input = std::env::var("REGICIDEOS_INPUT_COST_PER_MILLION")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0.0);
    let output = std::env::var("REGICIDEOS_OUTPUT_COST_PER_MILLION")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0.0);
    (input, output)
}

fn count_as_f64(value: usize) -> f64 {
    f64::from(u32::try_from(value).unwrap_or(u32::MAX))
}

fn u64_as_f64(value: u64) -> f64 {
    f64::from(u32::try_from(value).unwrap_or(u32::MAX))
}

fn usage() -> Usage {
    Usage {
        input_tokens: 100,
        output_tokens: 5,
        cached_input_tokens: 80,
    }
}

fn mock_responses(name: &str, baseline: bool) -> Vec<ModelResponse> {
    if baseline {
        let mut responses = Vec::new();
        let (tool, arguments) = match name {
            "find-and-fix" => ("read", serde_json::json!(["bug.txt"])),
            "bisect-build" => ("bash", serde_json::json!(["./bisect.sh"])),
            "migration-scan" => ("grep", serde_json::json!(["old_dep", "."])),
            "long-command" => ("exec_start", serde_json::json!(["sleep 0.1; printf done"])),
            _ => ("grep", serde_json::json!(["ERROR", "app.log"])),
        };
        responses.push(ModelResponse {
            content: String::new(),
            tool_calls: vec![ToolCall {
                id: "call-1".to_owned(),
                name: tool.to_owned(),
                arguments: serde_json::json!({"positional": arguments}).to_string(),
            }],
            usage: Some(usage()),
        });
        match name {
            "find-and-fix" => responses.push(baseline_call(
                "write",
                &serde_json::json!(["bug.txt", "fixed"]),
            )),
            "long-command" => {
                responses.push(baseline_call("exec_wait", &serde_json::json!(["1", 5])));
            }
            _ => {}
        }
        responses.push(ModelResponse::text("done").with_usage(usage()));
        responses
    } else {
        let code = match name {
            "find-and-fix" => {
                "import asyncio\nasync def main():\n    content = await read(\"bug.txt\")\n    await write(\"bug.txt\", \"fixed\")\n    return \"fixed\"\nasyncio.run(main())"
            }
            "bisect-build" => {
                "import asyncio\nasync def main():\n    return await bash(\"./bisect.sh\")\nasyncio.run(main())"
            }
            "migration-scan" => {
                "import asyncio\nasync def main():\n    return await grep(\"old_dep\", \".\")\nasyncio.run(main())"
            }
            "long-command" => {
                "import asyncio\nasync def main():\n    process = await exec_start(\"sleep 0.1; printf done\")\n    return await exec_wait(process, 5)\nasyncio.run(main())"
            }
            _ => {
                "import asyncio\nasync def main():\n    return await grep(\"ERROR\", \"app.log\")\nasyncio.run(main())"
            }
        };
        vec![
            ModelResponse::run_code("call-1", code).with_usage(usage()),
            ModelResponse::text("done").with_usage(usage()),
        ]
    }
}

fn baseline_call(name: &str, arguments: &Value) -> ModelResponse {
    ModelResponse {
        content: String::new(),
        tool_calls: vec![ToolCall {
            id: "call-2".to_owned(),
            name: name.to_owned(),
            arguments: serde_json::json!({"positional": arguments}).to_string(),
        }],
        usage: Some(usage()),
    }
}
