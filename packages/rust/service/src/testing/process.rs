//! A service as a process: started with its arguments and its environment,
//! told a port that is held for it, and judged by what it wrote and how it
//! exited.

use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::process::{Output, Stdio};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::net::TcpSocket;
use tokio::process::{Child, Command};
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

/// A port for a service to be told to take, held until the test program ends:
/// no other test is given it before the service gets there.
///
/// It is bound as `bind_health` binds it, and never listened on. Linux gives
/// such a port to nobody who asks for any port, refuses a connection to it,
/// and lets the service bind it too and listen. macOS does not let the service
/// have it: these tests run on Linux.
pub fn held_port() -> u16 {
    let socket = TcpSocket::new_v4().expect("a socket");
    socket
        .set_reuseaddr(true)
        .expect("the service may bind it too");
    socket
        .bind((Ipv4Addr::UNSPECIFIED, 0).into())
        .expect("a port is taken");
    let port = socket.local_addr().expect("the port taken").port();
    // Closed, it would let the port go.
    std::mem::forget(socket);
    port
}

/// What `asking` answers, which asks `service` again and again until it says
/// what a test waits for. A service that ends first fails the test then, and
/// one that has not said it `within` the time given fails it after: each with
/// what the service wrote.
pub async fn while_it_runs<T>(
    service: &mut Child,
    within: Duration,
    asking: impl Future<Output = T>,
) -> T {
    let why = tokio::select! {
        answer = asking => return answer,
        ended = service.wait() => format!("it ended: {}", ended.expect("it is started")),
        () = tokio::time::sleep(within) => {
            service.kill().await.expect("it is killed");
            format!("it runs, and has not answered so within {within:?}")
        }
    };
    let stderr = written_on(service.stderr.take()).await;
    let stdout = written_on(service.stdout.take()).await;
    panic!("{why}\nstderr:\n{stderr}\nstdout:\n{stdout}");
}

/// Everything a service that has ended wrote on `stream`.
async fn written_on(stream: Option<impl AsyncRead + Unpin>) -> String {
    let mut written = String::new();
    stream
        .expect("it is piped")
        .read_to_string(&mut written)
        .await
        .expect("UTF-8");
    written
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
