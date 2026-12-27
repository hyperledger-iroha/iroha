//! Accepts connections for as long as the relay runs.
use std::{future::Future, io, time::Duration};
use tokio::{
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time::sleep,
};
use tracing::debug;

/// First pause after a failed accept. Each further failure doubles it.
const FIRST_PAUSE: Duration = Duration::from_millis(10);
/// Longest pause. The listener comes back this soon after the fault is gone.
const LONGEST_PAUSE: Duration = Duration::from_secs(1);

/// A source of connections.
pub(super) trait Accept {
    type Stream;
    fn accept(&mut self) -> impl Future<Output = io::Result<Self::Stream>> + Send;
}

impl Accept for TcpListener {
    type Stream = TcpStream;

    async fn accept(&mut self) -> io::Result<TcpStream> {
        TcpListener::accept(self)
            .await
            .map(|(stream, _peer)| stream)
    }
}

/// Serve at most `limit` connections at a time. Drop those above the limit.
///
/// No accept error ends this. Most come from one connection that is already
/// gone or from exhausted file descriptors, and a listener that gives up would
/// hide the relay from its operator until a restart. `failed` gets every error.
///
/// Cancelling this also cancels the connections that it serves.
pub(super) async fn serve<A, F>(
    mut listener: A,
    limit: usize,
    failed: impl Fn(&io::Error),
    connection: impl Fn(A::Stream) -> F,
) where
    A: Accept,
    F: Future<Output = ()> + Send + 'static,
{
    let mut connections = JoinSet::new();
    let mut pause = FIRST_PAUSE;
    loop {
        match listener.accept().await {
            Ok(stream) => {
                pause = FIRST_PAUSE;
                while connections.try_join_next().is_some() {}
                if connections.len() < limit {
                    connections.spawn(connection(stream));
                } else {
                    debug!(limit, "dropping a connection above the limit");
                }
            }
            Err(error) => {
                failed(&error);
                sleep(pause).await;
                pause = (2 * pause).min(LONGEST_PAUSE);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::sync::{Notify, mpsc};

    /// Accepts what the test sends.
    struct Script(mpsc::UnboundedReceiver<io::Result<u32>>);
    impl Accept for Script {
        type Stream = u32;
        async fn accept(&mut self) -> io::Result<u32> {
            match self.0.recv().await {
                Some(accepted) => accepted,
                None => std::future::pending().await,
            }
        }
    }
    fn script(accepted: impl IntoIterator<Item = io::Result<u32>>) -> Script {
        let (sender, receiver) = mpsc::unbounded_channel();
        for next in accepted {
            sender.send(next).expect("script is open");
        }
        Script(receiver)
    }

    #[tokio::test]
    async fn accept_errors_do_not_end_the_listener() {
        let errors = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&errors);
        let (served, mut serving) = mpsc::unbounded_channel();
        let listener = script([
            Err(io::ErrorKind::ConnectionAborted.into()),
            Ok(1),
            Err(io::Error::from_raw_os_error(24)),
            Err(io::ErrorKind::Other.into()),
            Ok(2),
        ]);
        let task = tokio::spawn(serve(
            listener,
            8,
            move |_| {
                counted.fetch_add(1, Ordering::SeqCst);
            },
            move |stream| {
                let served = served.clone();
                async move { served.send(stream).expect("test is running") }
            },
        ));
        assert_eq!(serving.recv().await, Some(1));
        assert_eq!(serving.recv().await, Some(2));
        assert_eq!(errors.load(Ordering::SeqCst), 3);
        task.abort();
    }

    #[tokio::test]
    async fn connections_are_bounded_and_end_with_the_listener() {
        let open = Arc::new(AtomicUsize::new(0));
        let changed = Arc::new(Notify::new());
        struct Open(Arc<AtomicUsize>, Arc<Notify>);
        impl Drop for Open {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
                self.1.notify_one();
            }
        }
        let (sender, receiver) = mpsc::unbounded_channel();
        let (served, mut serving) = mpsc::unbounded_channel();
        let (count, notify) = (Arc::clone(&open), Arc::clone(&changed));
        let task = tokio::spawn(serve(
            Script(receiver),
            2,
            |_| {},
            move |stream| {
                count.fetch_add(1, Ordering::SeqCst);
                let guard = Open(Arc::clone(&count), Arc::clone(&notify));
                let served = served.clone();
                async move {
                    let _guard = guard;
                    served.send(stream).expect("test is running");
                    // The first connection ends, the others stay.
                    if stream != 1 {
                        std::future::pending::<()>().await;
                    }
                }
            },
        ));
        let connect = |stream| sender.send(Ok(stream)).expect("listener is open");
        connect(1);
        assert_eq!(serving.recv().await, Some(1));
        while open.load(Ordering::SeqCst) != 0 {
            changed.notified().await;
        }
        for stream in 2..=5 {
            connect(stream);
        }
        assert_eq!(serving.recv().await, Some(2));
        assert_eq!(serving.recv().await, Some(3));
        assert!(
            tokio::time::timeout(Duration::from_millis(30), serving.recv())
                .await
                .is_err(),
            "connections above the limit are dropped"
        );
        assert_eq!(open.load(Ordering::SeqCst), 2);
        task.abort();
        while open.load(Ordering::SeqCst) != 0 {
            changed.notified().await;
        }
    }

    #[tokio::test]
    async fn a_tcp_listener_hands_over_its_connections() {
        use tokio::io::AsyncWriteExt as _;
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bind");
        let address = listener.local_addr().expect("address");
        let (served, mut serving) = mpsc::unbounded_channel();
        let task = tokio::spawn(serve(
            listener,
            1,
            |_| {},
            move |mut stream: TcpStream| {
                let served = served.clone();
                async move {
                    stream.shutdown().await.expect("close");
                    served.send(()).expect("test is running");
                }
            },
        ));
        let _client = TcpStream::connect(address).await.expect("connect");
        assert_eq!(serving.recv().await, Some(()));
        task.abort();
    }
}
