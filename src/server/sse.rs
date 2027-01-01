//! SSE broadcast hub backed by `tokio::sync::watch<Arc<String>>`.
//!
//! Each state update is serialized **once** outside the poll lock and shared across
//! all connected clients with zero per-client lock contention.

use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::response::sse::{Event, Sse};
use futures_core::Stream;
use tokio::sync::watch;
use tokio::time::{Instant, Interval, MissedTickBehavior, interval_at};

const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);

/// Broadcasts pre-serialized JSON live state frames to `/api/stream` subscribers.
#[derive(Clone)]
pub struct SseHub {
    tx: watch::Sender<Arc<String>>,
    shutdown_tx: watch::Sender<bool>,
}

impl SseHub {
    pub fn new(initial_json: String) -> Self {
        let (tx, _) = watch::channel(Arc::new(initial_json));
        let (shutdown_tx, _) = watch::channel(false);
        Self { tx, shutdown_tx }
    }

    pub fn publish(&self, json_str: String) {
        // send_replace updates the stored snapshot even when zero SSE clients are connected.
        self.tx.send_replace(Arc::new(json_str));
    }

    /// Close all active SSE streams so Axum graceful shutdown can complete promptly.
    pub fn close(&self) {
        let _ = self.shutdown_tx.send(true);
    }

    pub fn subscribe(&self) -> Sse<WatchSseStream> {
        let rx = self.tx.subscribe();
        let shutdown_rx = self.shutdown_tx.subscribe();
        let mut tick = interval_at(Instant::now() + KEEPALIVE_INTERVAL, KEEPALIVE_INTERVAL);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let stream = WatchSseStream {
            rx,
            shutdown_rx,
            tick,
            sent_initial: false,
            wait_fut: None,
        };
        Sse::new(stream)
    }
}

enum StreamWake {
    Data(Result<(), watch::error::RecvError>),
    Shutdown,
}

type ChangeFut = Pin<Box<dyn std::future::Future<Output = StreamWake> + Send>>;

pub struct WatchSseStream {
    rx: watch::Receiver<Arc<String>>,
    shutdown_rx: watch::Receiver<bool>,
    tick: Interval,
    sent_initial: bool,
    wait_fut: Option<ChangeFut>,
}

impl Stream for WatchSseStream {
    type Item = Result<Event, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if *self.shutdown_rx.borrow() {
            self.wait_fut = None;
            return Poll::Ready(None);
        }

        if !self.sent_initial {
            self.sent_initial = true;
            let payload = (*self.rx.borrow_and_update()).clone();
            return Poll::Ready(Some(Ok(Event::default().data(payload.as_str()))));
        }

        // Send a lightweight SSE comment ping when idle so mobile clients don't receive redundant JSON.
        if self.tick.poll_tick(cx).is_ready() {
            return Poll::Ready(Some(Ok(Event::default().comment("ping"))));
        }

        if self.wait_fut.is_none() {
            let mut rx_clone = self.rx.clone();
            let mut shut_clone = self.shutdown_rx.clone();
            self.wait_fut = Some(Box::pin(async move {
                tokio::select! {
                    res = rx_clone.changed() => StreamWake::Data(res),
                    _ = shut_clone.changed() => StreamWake::Shutdown,
                }
            }));
        }
        let fut = self.wait_fut.as_mut().unwrap();
        match fut.as_mut().poll(cx) {
            Poll::Ready(StreamWake::Data(Ok(()))) => {
                self.wait_fut = None;
                let payload = (*self.rx.borrow_and_update()).clone();
                Poll::Ready(Some(Ok(Event::default().data(payload.as_str()))))
            }
            Poll::Ready(StreamWake::Data(Err(_))) | Poll::Ready(StreamWake::Shutdown) => {
                self.wait_fut = None;
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::poll_fn;

    #[tokio::test]
    async fn keepalive_emits_ping_comment_instead_of_full_payload() {
        let hub = SseHub::new(r#"{"mode":"live"}"#.into());
        let period = Duration::from_millis(15);
        let mut tick = interval_at(Instant::now() + period, period);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut stream = WatchSseStream {
            rx: hub.tx.subscribe(),
            shutdown_rx: hub.shutdown_tx.subscribe(),
            tick,
            sent_initial: false,
            wait_fut: None,
        };

        let first = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx))
            .await
            .unwrap()
            .unwrap();
        let first_dbg = format!("{first:?}");
        assert!(
            first_dbg.contains(r#"{\"mode\":\"live\"}"#)
                || first_dbg.contains(r#"{"mode":"live"}"#),
            "initial frame should contain JSON payload: {first_dbg}"
        );

        let ping = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx))
            .await
            .unwrap()
            .unwrap();
        let ping_dbg = format!("{ping:?}");
        assert!(
            ping_dbg.contains("ping") && !ping_dbg.contains("mode"),
            "keepalive should emit comment ping without full JSON: {ping_dbg}"
        );
    }

    #[tokio::test]
    async fn close_terminates_idle_stream_immediately() {
        let hub = SseHub::new(r#"{"mode":"live"}"#.into());
        let period = Duration::from_secs(60);
        let mut tick = interval_at(Instant::now() + period, period);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut stream = WatchSseStream {
            rx: hub.tx.subscribe(),
            shutdown_rx: hub.shutdown_tx.subscribe(),
            tick,
            sent_initial: false,
            wait_fut: None,
        };

        let _first = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx))
            .await
            .unwrap()
            .unwrap();

        let close_hub = hub.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(15)).await;
            close_hub.close();
        });

        let next = tokio::time::timeout(
            Duration::from_secs(1),
            poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)),
        )
        .await
        .expect("stream should close promptly after hub.close()");
        assert!(next.is_none(), "expected None, got: {next:?}");
    }
}
