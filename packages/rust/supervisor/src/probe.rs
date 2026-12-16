//! The probe of the service's health: an HTTP GET of `SUPERVISE_PROBE`, as
//! `wget -q -T 5 -O /dev/null` asks it. An answer of 2xx within five seconds
//! is a success; anything else, a redirect included, is a failure.

use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

/// How long a probe waits for its answer, from the connection to the status line.
const TIMEOUT: Duration = Duration::from_secs(5);

/// Where the service answers for its health.
pub struct Probe {
    host: String,
    port: u16,
    authority: String,
    path: String,
}

impl Probe {
    /// The probe of `url`, an `http://` URL, or `None` for any other text.
    pub fn of(url: &str) -> Option<Probe> {
        let rest = url.strip_prefix("http://")?;
        let (authority, path) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
        let path = if path.starts_with('/') {
            path.to_owned()
        } else {
            format!("/{path}")
        };
        let (host, port) = match authority.strip_prefix('[') {
            Some(bracketed) => {
                let (host, after) = bracketed.split_once(']')?;
                (host, after.strip_prefix(':'))
            }
            None => match authority.rsplit_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (authority, None),
            },
        };
        let port = match port {
            Some(port) => port.parse().ok()?,
            None => 80,
        };
        if host.is_empty() {
            return None;
        }
        Some(Probe {
            host: host.to_owned(),
            port,
            authority: authority.to_owned(),
            path,
        })
    }

    /// Whether the service answered 2xx in time.
    pub async fn answered(&self) -> bool {
        matches!(
            tokio::time::timeout(TIMEOUT, self.ask()).await,
            Ok(Ok(true))
        )
    }

    /// Asks once, at every address the host has, in turn, and reads the status line.
    async fn ask(&self) -> std::io::Result<bool> {
        let mut connection = TcpStream::connect((self.host.as_str(), self.port)).await?;
        let request = format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            self.path, self.authority
        );
        connection.write_all(request.as_bytes()).await?;
        let mut status_line = String::new();
        BufReader::new(connection)
            .read_line(&mut status_line)
            .await?;
        let mut words = status_line.split_ascii_whitespace();
        let answered = matches!(
            (words.next(), words.next()),
            (Some(version), Some(status))
                if version.starts_with("HTTP/1.") && status.len() == 3 && status.starts_with('2')
                    && status.bytes().all(|byte| byte.is_ascii_digit())
        );
        Ok(answered)
    }
}
