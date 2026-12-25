//! The connections of the HTTP surface. A request that has arrived whole is
//! handled to its end, though its caller goes away before the answer: cut off,
//! an upload would leave a file half written in the working tree, or a
//! resource without some of its files.

use axum::Router;
use axum::serve::Listener;
use hyper::server::conn::http1;
use hyper_util::rt::TokioIo;
use hyper_util::server::graceful::GracefulShutdown;
use hyper_util::service::TowerToHyperService;
use tokio::net::TcpListener;

/// Serve `router` on `listener` until `stop` resolves. Then accept nothing
/// more, and return once every request already taken is handled.
pub async fn serve(mut listener: TcpListener, router: Router, stop: impl Future<Output = ()>) {
    let mut http = http1::Builder::new();
    // Without it, hyper drops a request's handler on reading that the caller
    // has closed the connection, a handler that has not begun among them.
    http.half_close(true);
    let open = GracefulShutdown::new();
    tokio::pin!(stop);
    loop {
        tokio::select! {
            (stream, _) = Listener::accept(&mut listener) => {
                let service = TowerToHyperService::new(router.clone());
                tokio::spawn(open.watch(http.serve_connection(TokioIo::new(stream), service)));
            }
            () = &mut stop => break,
        }
    }
    drop(listener);
    open.shutdown().await;
}

#[cfg(test)]
mod tests;
