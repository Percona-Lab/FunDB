//! Answers requests over HTTP.

use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode, header};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::convert::Infallible;
use std::time::Duration;
use tokio::net::TcpListener;

pub type Answer = Response<Full<Bytes>>;

/// How long a client has for the head of a request.
const PATIENCE: Duration = Duration::from_secs(10);

/// Returns an answer that is a text.
pub fn text(status: StatusCode, kind: &'static str, text: String) -> Answer {
    let mut a = Response::new(Full::new(Bytes::from(text)));
    *a.status_mut() = status;
    let kind = header::HeaderValue::from_static(kind);
    a.headers_mut().insert(header::CONTENT_TYPE, kind);
    a
}

/// Lets `answer` answer all requests of all clients.
pub async fn serve<A>(
    listener: TcpListener,
    answer: impl Fn(Request<Incoming>) -> A + Clone + Send + 'static,
) where
    A: Future<Output = Answer> + Send + 'static,
{
    loop {
        // Such as too many open files, or a client that has left again.
        let Ok((stream, _)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        let answer = answer.clone();
        tokio::spawn(async move {
            let service = service_fn(move |r| {
                let a = answer(r);
                async { Ok::<_, Infallible>(a.await) }
            });
            // An error here is that of a client that has gone away.
            let _ = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(PATIENCE)
                .serve_connection(TokioIo::new(stream), service)
                .await;
        });
    }
}
