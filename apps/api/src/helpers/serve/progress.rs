//! Only time spent waiting for the client counts. A transfer can last as
//! long as necessary, and processing an already received import keeps its
//! own deadline. A successful socket write counts even for vectored output.

use std::io::{self, IoSlice};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::{Body, Bytes, HttpBody};
use hyper::body::{Frame, Incoming, SizeHint};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::{Instant, sleep_until};

#[derive(Clone, Default)]
pub(super) struct Activity(Arc<Mutex<Option<Instant>>>);

impl Activity {
    pub fn progress(&self) {
        *self.0.lock().expect("last progress") = Some(Instant::now());
    }

    fn processing(&self) {
        *self.0.lock().expect("last progress") = None;
    }

    pub fn receive(&self, incoming: Incoming) -> Body {
        // Waiting for a worker or another request by this account belongs
        // to the handler. Input becomes idle only once it is polled.
        self.processing();
        Body::new(Input {
            incoming,
            activity: self.clone(),
            started: false,
        })
    }

    pub async fn idle(&self, limit: Duration) {
        let mut next = Instant::now() + limit;
        loop {
            sleep_until(next).await;
            let now = Instant::now();
            let last = *self.0.lock().expect("last progress");
            next = last.unwrap_or(now) + limit;
            if next <= now {
                return;
            }
        }
    }
}

struct Input {
    started: bool,
    incoming: Incoming,
    activity: Activity,
}

impl HttpBody for Input {
    type Data = Bytes;
    type Error = hyper::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, hyper::Error>>> {
        // Start after the route deadline, so an ordinary timeout can still
        // send its 408 response before the transport drops the connection.
        if !self.started {
            self.activity.progress();
            self.started = true;
        }
        let result = Pin::new(&mut self.incoming).poll_frame(cx);
        if self.incoming.is_end_stream() || matches!(result, Poll::Ready(None)) {
            self.activity.processing();
        } else if let Poll::Ready(Some(Ok(frame))) = &result
            && frame.data_ref().is_some_and(|bytes| !bytes.is_empty())
        {
            self.activity.progress();
        }
        result
    }

    fn is_end_stream(&self) -> bool {
        self.incoming.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.incoming.size_hint()
    }
}

pub(super) struct Socket<T> {
    pub io: T,
    pub activity: Activity,
}

impl<T: AsyncRead + Unpin> AsyncRead for Socket<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Socket<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.io).poll_write(cx, bytes);
        if matches!(result, Poll::Ready(Ok(n)) if n > 0) {
            self.activity.progress();
        }
        result
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffers: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.io).poll_write_vectored(cx, buffers);
        if matches!(result, Poll::Ready(Ok(n)) if n > 0) {
            self.activity.progress();
        }
        result
    }

    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}
