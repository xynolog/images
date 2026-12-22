//! A panic ends the process, wherever it is: in a task, which tokio would let
//! the rest outlive, no less than on the main thread.

use std::process::Command;

use xynolog_observability::telemetry;

/// The test runs itself again in a process of its own, for the panic to end:
/// the one whose telemetry is written to its stdout, as this variable asks.
#[test]
fn a_panic_in_a_task_is_counted_and_said_and_ends_the_process() {
    const CONSOLE: &str = "OTEL_CONSOLE_EXPORTER";
    if std::env::var(CONSOLE).is_ok_and(|asked| asked == "true") {
        telemetry::initialize("librarian", "0.0.0", None).expect("telemetry starts");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a runtime starts");
        let ended = runtime.block_on(async { tokio::spawn(async { panic!("a bug") }).await });
        // Reached only where the panic did not end the process, which then ends as one that passed.
        assert!(ended.is_err());
        return;
    }
    let ran = Command::new(std::env::current_exe().expect("this program"))
        .args([
            "a_panic_in_a_task_is_counted_and_said_and_ends_the_process",
            "--exact",
            "--nocapture",
        ])
        .env(CONSOLE, "true")
        .env_remove("OTEL_SDK_DISABLED")
        .env_remove("OTEL_EXPORTER_OTLP_ENDPOINT")
        .output()
        .expect("this program runs");
    let (exported, said) = (
        String::from_utf8_lossy(&ran.stdout),
        String::from_utf8_lossy(&ran.stderr),
    );
    // A test that fails ends its process with 101.
    assert_eq!(ran.status.code(), Some(1), "{exported}\n{said}");
    assert!(
        said.contains("[fatal] uncaughtException: ") && said.contains("a bug"),
        "{said}"
    );
    assert!(
        exported.contains("xynolog.process.abnormal_exit")
            && exported.contains("uncaughtException"),
        "{exported}"
    );
}
