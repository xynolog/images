//! A service as a process: started with its arguments and its environment,
//! and judged by what it wrote and how it exited.

use std::path::PathBuf;
use std::process::{Output, Stdio};
use std::time::Duration;
use tokio::process::Command;
use xynolog::service_texts::service_environment_boot_refusals_line;

/// How long a service is given to get as far as it gets, and exit.
const ENDS_WITHIN: Duration = Duration::from_secs(20);

/// The service whose program is `binary`, to be started with `arguments` and
/// nothing in its environment but `environment`. It is killed when what
/// holds it lets it go.
pub fn service(binary: &str, arguments: &[&str], environment: &[(&str, &str)]) -> Command {
    let mut service = Command::new(binary);
    service
        .args(arguments)
        .env_clear()
        .envs(environment.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    service
}

/// A file of its own for each document a test of `service` writes, named
/// for the test.
pub fn written(service: &str, name: &str, document: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "xynolog-{service}-boot-{}-{name}.json",
        std::process::id()
    ));
    std::fs::write(&path, document).expect("the document is written");
    path
}

/// What a service wrote and how it exited, once it has.
pub async fn exited(ending: impl Future<Output = std::io::Result<Output>>) -> Output {
    tokio::time::timeout(ENDS_WITHIN, ending)
        .await
        .expect("it ends within the time given")
        .expect("it is started")
}

/// What `service` wrote on stderr, having written nothing on stdout and
/// exited with status 1.
pub async fn refused(mut service: Command) -> String {
    let ended = exited(service.output()).await;
    assert_eq!(ended.status.code(), Some(1), "{service:?}");
    assert_eq!(String::from_utf8_lossy(&ended.stdout), "", "{service:?}");
    String::from_utf8(ended.stderr).expect("UTF-8")
}

/// What is written for a refusal: its line, once.
pub fn said(refusal: &str) -> String {
    format!("{}\n", service_environment_boot_refusals_line(refusal))
}

/// SIGTERM to the process `service`, as a supervisor stops it.
pub async fn tell_to_stop(service: u32) {
    let told = Command::new("kill")
        .args(["-TERM", &service.to_string()])
        .status()
        .await
        .expect("kill runs");
    assert!(told.success(), "{told}");
}
