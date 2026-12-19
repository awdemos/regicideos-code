use std::process::Command;

#[test]
fn demo_runs_three_turn_session_end_to_end() {
    let output = Command::new(env!("CARGO_BIN_EXE_regicideos"))
        .arg("demo")
        .output()
        .expect("demo binary runs");

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).expect("stdout is UTF-8"),
        "Scripted demo complete: two mocked run_code calls; no Python was executed.\n"
    );
}
