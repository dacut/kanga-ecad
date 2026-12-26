//! Connections, before there is anything to say on them.

use {
    axum::Router,
    hyper::server::conn::http1,
    hyper_util::{
        rt::{TokioIo, TokioTimer},
        service::TowerToHyperService,
    },
    std::{
        io::{self, ErrorKind, IoSlice},
        pin::Pin,
        sync::Arc,
        task::{Context, Poll, ready},
        time::Duration,
    },
    tokio::{
        io::{AsyncRead, AsyncWrite, ReadBuf},
        net::{TcpListener, TcpStream},
        sync::{OwnedSemaphorePermit, Semaphore},
        time::{Instant, Sleep, sleep, sleep_until},
    },
};

/// How long the other side can let the server wait before it accepts [`MIN_ACCEPTED`] bytes.
const STALL_TIME: Duration = Duration::from_secs(60);

/// How much has to be accepted for the server to wait for another [`STALL_TIME`]. What is not yet sent
/// takes memory, so a few bytes now and then are not enough.
const MIN_ACCEPTED: usize = 64 << 10;

/// How long the other side can take to send the headers of a request, from when the server is ready
/// for it. Otherwise, it could keep its place by sending a byte now and then.
const HEADER_TIME: Duration = Duration::from_secs(30);

/// How long a connection can do nothing at all after that. Pings keep those of WebSockets busy.
const IDLE_TIME: Duration = Duration::from_secs(300);

/// Answers the requests on a limited number of connections at the same time. Others wait until one
/// of them is closed.
pub(crate) async fn serve_connections(listener: TcpListener, connections: usize, router: Router) {
    let places = Arc::new(Semaphore::new(connections));
    let service = TowerToHyperService::new(router);
    let mut http = http1::Builder::new();
    http.timer(TokioTimer::new()).header_read_timeout(HEADER_TIME);
    loop {
        let place = places.clone().acquire_owned().await.expect("this is never closed");
        let stream = accept(&listener).await;
        let connection = TokioIo::new(Connection::new(stream, Some(place)));
        let connection = http.serve_connection(connection, service.clone()).with_upgrades();
        tokio::spawn(async move {
            // This fails if the other side is gone, or gave the server a reason to close it.
            let _ = connection.await;
        });
    }
}

async fn accept(listener: &TcpListener) -> TcpStream {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => return stream,
            // This was only about one connection.
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::ConnectionAborted
                        | ErrorKind::ConnectionRefused
                        | ErrorKind::ConnectionReset
                ) => {}
            // There may be too many open files, for example, until some are closed.
            Err(_) => sleep(Duration::from_secs(1)).await,
        }
    }
}

/// A connection that fails once the other side no longer accepts what it is sent, or does nothing.
/// Otherwise, it would keep what waits to be sent for as long as it likes.
struct Connection<T> {
    stream: T,

    /// How many bytes were accepted since [`Self::waited`] was zero.
    accepted: usize,

    /// How long the server had to wait for that.
    waited: Duration,

    /// Since when the server is waiting, if it is.
    waiting_since: Option<Instant>,

    /// Runs out when it has waited too long.
    stall: Pin<Box<Sleep>>,

    /// When something was last sent or received.
    last_active: Instant,

    /// Runs out when that may be too long ago.
    idle: Pin<Box<Sleep>>,

    _place: Option<OwnedSemaphorePermit>,
}

impl<T: AsyncRead + AsyncWrite + Unpin> Connection<T> {
    fn new(stream: T, place: Option<OwnedSemaphorePermit>) -> Self {
        Self {
            stream,
            accepted: 0,
            waited: Duration::ZERO,
            waiting_since: None,
            stall: Box::pin(sleep(STALL_TIME)),
            last_active: Instant::now(),
            idle: Box::pin(sleep(IDLE_TIME)),
            _place: place,
        }
    }

    /// Writes something, unless the other side has let the server wait for too long.
    fn write_with(
        &mut self,
        cx: &mut Context<'_>,
        write: impl FnOnce(Pin<&mut T>, &mut Context<'_>) -> Poll<io::Result<usize>>,
    ) -> Poll<io::Result<usize>> {
        let result = write(Pin::new(&mut self.stream), cx);
        let now = Instant::now();
        match result {
            Poll::Ready(Ok(bytes)) => {
                self.last_active = now;
                // The time in which there was nothing to send does not count.
                self.waited += self.waiting_since.take().map_or(Duration::ZERO, |then| now - then);
                self.accepted += bytes;
                if self.accepted >= MIN_ACCEPTED {
                    (self.accepted, self.waited) = (0, Duration::ZERO);
                }
            }
            Poll::Ready(Err(_)) => {}
            Poll::Pending => {
                if self.waiting_since.is_none() {
                    self.waiting_since = Some(now);
                    self.stall.as_mut().reset(now + STALL_TIME.saturating_sub(self.waited));
                }
                ready!(self.stall.as_mut().poll(cx));
                return Poll::Ready(Err(ErrorKind::TimedOut.into()));
            }
        }
        result
    }
}

impl<T: AsyncRead + AsyncWrite + Unpin> AsyncRead for Connection<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = &mut *self;
        let result = Pin::new(&mut this.stream).poll_read(cx, buffer);
        if result.is_ready() {
            this.last_active = Instant::now();
            return result;
        }
        while this.idle.as_mut().poll(cx).is_ready() {
            let end = this.last_active + IDLE_TIME;
            if end <= Instant::now() {
                return Poll::Ready(Err(ErrorKind::TimedOut.into()));
            }
            this.idle.set(sleep_until(end));
        }
        Poll::Pending
    }
}

impl<T: AsyncRead + AsyncWrite + Unpin> AsyncWrite for Connection<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.write_with(cx, |stream, cx| stream.poll_write(cx, bytes))
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        parts: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        self.write_with(cx, |stream, cx| stream.poll_write_vectored(cx, parts))
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, duplex},
    };

    /// Time only passes here when there is nothing else to do.
    #[tokio::test(start_paused = true)]
    async fn stalled_connections() {
        for (bytes, pause, is_enough) in [
            // Nothing at all.
            (0, 1, false),
            // A little now and then.
            (100, 10, false),
            // Slow, but not that slow.
            (MIN_ACCEPTED / 4, 10, true),
        ] {
            let (stream, mut other) = duplex(1_000);
            let mut connection = Connection::new(stream, None);
            let start = Instant::now();
            let reader = tokio::spawn(async move {
                let mut buffer = vec![0; bytes];
                while bytes == 0 || other.read_exact(&mut buffer).await.is_ok() {
                    sleep(Duration::from_secs(pause)).await;
                }
            });
            let result = connection.write_all(&vec![1; 20 * MIN_ACCEPTED]).await;
            assert_eq!(result.is_ok(), is_enough, "{bytes}");
            if let Err(error) = result {
                assert_eq!(error.kind(), ErrorKind::TimedOut);
                assert_eq!(start.elapsed().as_secs(), STALL_TIME.as_secs(), "{bytes}");
            } else {
                assert!(start.elapsed() > STALL_TIME * 5);
            }
            reader.abort();
        }
    }

    /// A pause between two things to send is not the other side's fault.
    #[tokio::test(start_paused = true)]
    async fn pauses() {
        let (stream, mut other) = duplex(1_000);
        let mut connection = Connection::new(stream, None);
        for _ in 0..5 {
            let mut buffer = [0; 3_000];
            let read = async {
                sleep(Duration::from_secs(1)).await;
                other.read_exact(&mut buffer).await
            };
            let (written, read) = tokio::join!(connection.write_all(&[1; 3_000]), read);
            assert!(written.is_ok() && read.is_ok());
            sleep(STALL_TIME * 2).await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn idle_connections() {
        let (stream, mut other) = duplex(1_000);
        let mut connection = Connection::new(stream, None);
        // Something either way is enough.
        for turn in 0..4 {
            sleep(IDLE_TIME / 2).await;
            if turn % 2 == 0 {
                other.write_all(&[1]).await.unwrap();
                assert_eq!(connection.read_u8().await.unwrap(), 1);
            } else {
                connection.write_all(&[1]).await.unwrap();
            }
        }
        let start = Instant::now();
        let error = connection.read_u8().await.unwrap_err();
        assert_eq!((error.kind(), start.elapsed().as_secs()), (ErrorKind::TimedOut, 300));
    }
}
