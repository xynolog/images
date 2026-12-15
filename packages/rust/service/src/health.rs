//! The service's health endpoint: `GET /health`, answered with no token
//! asked.
//!
//! What it says is the service's to say, asked afresh for each request: that
//! it is up, and whatever its protocol's page states beside that. Whatever
//! watches the service reads it: an image's health check, a launcher waiting
//! for the service to start, an operator asking how it is doing.
//!
//! It is HTTP/1.1 as far as that one answer needs. A request is read as far
//! as the end of its head, answered, and its connection closed.

use serde_json::{Value, json};
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket};
use tokio::task::JoinHandle;
use xynolog_observability::logging;

/// What the endpoint answers with, asked afresh for each request.
type Health = Arc<dyn Fn() -> Value + Send + Sync>;

/// How long a connection is given to send the head of its request.
pub(crate) const HEAD_WITHIN: Duration = Duration::from_secs(10);

/// How much of a request is read for the end of its head: past it the
/// request is owed no answer.
const HEAD_AT_MOST: usize = 64 * 1024;

/// How many connections wait to be taken while the endpoint answers others.
const WAITING_AT_MOST: u32 = 1024;

/// How long the endpoint waits to take a connection after one could not be
/// taken.
const ACCEPT_AGAIN_AFTER: Duration = Duration::from_secs(1);

/// An endpoint that holds its port and answers nothing yet: a connection to
/// it is refused.
pub struct Bound {
    socket: TcpSocket,
    port: u16,
    health: Health,
}

/// An endpoint that answers, until it is closed.
pub struct Serving {
    port: u16,
    accepting: JoinHandle<()>,
}

/// Take `port`, on every IPv4 address of the machine, for an endpoint that
/// answers each request from `health`. Port 0 is any port: `port` says
/// which.
pub fn bind_health(
    port: u16,
    health: impl Fn() -> Value + Send + Sync + 'static,
) -> io::Result<Bound> {
    let socket = TcpSocket::new_v4()?;
    socket.set_reuseaddr(true)?;
    socket.bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)))?;
    let port = socket.local_addr()?.port();
    Ok(Bound {
        socket,
        port,
        health: Arc::new(health),
    })
}

impl Bound {
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Answer from now until closed.
    pub fn serve(self) -> io::Result<Serving> {
        let listener = self.socket.listen(WAITING_AT_MOST)?;
        Ok(Serving {
            port: self.port,
            accepting: tokio::spawn(accept(listener, self.health)),
        })
    }
}

impl Serving {
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Answer no more: the port is let go, and a connection to it is
    /// refused.
    pub async fn close(self) {
        self.accepting.abort();
        // Given up on purpose: its end says nothing.
        let _ = self.accepting.await;
    }
}

async fn accept(listener: TcpListener, health: Health) {
    loop {
        match listener.accept().await {
            Ok((connection, _)) => {
                tokio::spawn(answer(connection, health.clone()));
            }
            Err(failure) => {
                // As asyncio's server does: a machine out of what a connection
                // takes has some back before the next is taken.
                logging::error(
                    "The health endpoint could not take a connection: it takes the next in a second",
                    json!({"error": logging::chain(&failure)}),
                );
                tokio::time::sleep(ACCEPT_AGAIN_AFTER).await;
            }
        }
    }
}

/// Answer a connection's request, and close it. A connection that sent no
/// request is owed no answer.
async fn answer(mut connection: impl AsyncRead + AsyncWrite + Unpin, health: Health) {
    if let Ok(Some(head)) = tokio::time::timeout(HEAD_WITHIN, head_of(&mut connection)).await {
        let request_line = head
            .windows(2)
            .position(|two| two == b"\r\n")
            .map_or(head.as_slice(), |end| &head[..end]);
        let answered = answer_to(request_line, &health);
        // A client that left before its answer is owed nothing more.
        let _ = connection.write_all(&answered).await;
    }
    let _ = connection.shutdown().await;
}

/// The head of a request, as far as the blank line that ends it. None where
/// the connection ends, or sends too much, before it.
async fn head_of(connection: &mut (impl AsyncRead + Unpin)) -> Option<Vec<u8>> {
    let mut read = Vec::new();
    let mut chunk = [0; 1024];
    loop {
        let more = connection.read(&mut chunk).await.ok()?;
        if more == 0 {
            return None;
        }
        read.extend_from_slice(&chunk[..more]);
        if let Some(end) = read.windows(4).position(|four| four == b"\r\n\r\n") {
            read.truncate(end);
            return Some(read);
        }
        if read.len() > HEAD_AT_MOST {
            return None;
        }
    }
}

/// The answer to a request, by its first line.
///
/// The path is matched without its query string, and answered to `GET`
/// alone. Anything else, and anything that is no request line at all, is
/// answered `404` with no body.
fn answer_to(request_line: &[u8], health: &Health) -> Vec<u8> {
    let asked: Vec<&[u8]> = request_line
        .split(u8::is_ascii_whitespace)
        .filter(|part| !part.is_empty())
        .collect();
    let health_asked = matches!(asked.as_slice(), [b"GET", path, _]
        if path.split(|byte| *byte == b'?').next() == Some(b"/health".as_slice()));
    if health_asked {
        let said = serde_json::to_vec(&health()).expect("a JSON value is written as JSON");
        return answered("200 OK", &said, Some("application/json"));
    }
    answered("404 Not Found", b"", None)
}

/// A whole response: its status line, what describes its body, and the body.
fn answered(status: &str, body: &[u8], content_type: Option<&str>) -> Vec<u8> {
    let mut head = vec![
        format!("HTTP/1.1 {status}"),
        format!("Content-Length: {}", body.len()),
        "Connection: close".to_owned(),
    ];
    if let Some(content_type) = content_type {
        head.push(format!("Content-Type: {content_type}"));
    }
    head.push(String::new());
    head.push(String::new());
    let mut whole = head.join("\r\n").into_bytes();
    whole.extend_from_slice(body);
    whole
}

#[cfg(test)]
mod tests {
    use super::{Health, answer};
    use futures::FutureExt;
    use serde_json::json;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Give every task that can go on its turns.
    async fn turns() {
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }

    /// Move the paused clock `seconds` ahead, a second at a time, giving
    /// what came due at each its turns.
    async fn pass_seconds(seconds: u64) {
        for _ in 0..seconds {
            tokio::time::advance(Duration::from_secs(1)).await;
            turns().await;
        }
    }

    // On a connection of memory, with the clock paused: a paused clock moves
    // on by itself while the runtime waits on a socket.
    #[tokio::test(start_paused = true)]
    async fn a_connection_that_does_not_finish_its_request_s_head_in_ten_seconds_is_closed() {
        let (mut client, connection) = tokio::io::duplex(1024);
        let health: Health = Arc::new(|| json!({"status": "ok"}));
        let answering = tokio::spawn(answer(connection, health));
        client
            .write_all(b"GET /health HTTP/1.1\r\n")
            .await
            .expect("the request is written");
        // The endpoint has the connection, and its ten seconds start.
        turns().await;
        let mut read = [0; 64];
        // Short of ten seconds the endpoint is still waiting for the rest.
        pass_seconds(9).await;
        assert!(client.read(&mut read).now_or_never().is_none());
        pass_seconds(2).await;
        // Then it has given the connection up, having answered nothing. Read
        // without waiting: a wait would move the paused clock on to whatever
        // deadline there is.
        assert!(matches!(client.read(&mut read).now_or_never(), Some(Ok(0))));
        answering.await.expect("the answering ends");
    }
}
