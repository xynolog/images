//! A server a test plays over real HTTP: what it answers each request, and
//! the requests it was sent.

use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

/// What the server does with a request it has read.
pub enum Reply {
    Answer(u16, String),
    /// Close the connection without a word.
    HangUp,
}

#[derive(Clone)]
pub struct Request {
    /// `POST /gremlin HTTP/1.1`.
    pub line: String,
    pub body: String,
}

pub struct Played {
    pub port: u16,
    requests: Arc<Mutex<Vec<Request>>>,
    serving: JoinHandle<()>,
}

impl Played {
    /// A server on this host that does with each request what `reply` says,
    /// told how many came before it.
    pub async fn new(reply: impl Fn(usize, &Request) -> Reply + Send + 'static) -> Played {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("a port");
        let port = listener.local_addr().expect("the port taken").port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let serving = tokio::spawn({
            let requests = Arc::clone(&requests);
            async move {
                loop {
                    let (connection, _) = listener.accept().await.expect("a connection");
                    let mut connection = BufReader::new(connection);
                    let request = request(&mut connection).await;
                    let replied = {
                        let mut requests = requests.lock().expect("the requests");
                        let replied = reply(requests.len(), &request);
                        requests.push(request);
                        replied
                    };
                    if let Reply::Answer(status, body) = replied {
                        let answer = format!(
                            "HTTP/1.1 {status} Played\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        connection
                            .write_all(answer.as_bytes())
                            .await
                            .expect("answered");
                    }
                }
            }
        });
        Played {
            port,
            requests,
            serving,
        }
    }

    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().expect("the requests").clone()
    }
}

impl Drop for Played {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

/// One request, read whole.
async fn request(connection: &mut BufReader<TcpStream>) -> Request {
    let mut line = String::new();
    connection.read_line(&mut line).await.expect("a request");
    let mut length = 0;
    loop {
        let mut header = String::new();
        connection.read_line(&mut header).await.expect("a header");
        if header == "\r\n" {
            break;
        }
        if let Some((name, stated)) = header.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = stated.trim().parse().expect("a length");
        }
    }
    let mut body = vec![0; length];
    connection.read_exact(&mut body).await.expect("a body");
    Request {
        line: line.trim_end().to_owned(),
        body: String::from_utf8(body).expect("text"),
    }
}
