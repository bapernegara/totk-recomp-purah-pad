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
use tokio::time::{Interval, MissedTickBehavior, interval};

const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(1);

/// Broadcasts pre-serialized JSON live state frames to `/api/stream` subscribers.
#[derive(Clone)]
pub struct SseHub {
    tx: watch::Sender<Arc<String>>,
}

impl SseHub {
    pub fn new(initial_json: String) -> Self {
        let (tx, _) = watch::channel(Arc::new(initial_json));
        Self { tx }
    }

    pub fn publish(&self, json_str: String) {
        // send_replace updates the stored snapshot even when zero SSE clients are connected.
        self.tx.send_replace(Arc::new(json_str));
    }

    pub fn subscribe(&self) -> Sse<WatchSseStream> {
        let rx = self.tx.subscribe();
        let mut tick = interval(KEEPALIVE_INTERVAL);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let stream = WatchSseStream {
            rx,
            tick,
            sent_initial: false,
            wait_fut: None,
        };
        Sse::new(stream)
    }
}

type ChangeFut =
    Pin<Box<dyn std::future::Future<Output = Result<(), watch::error::RecvError>> + Send>>;

pub struct WatchSseStream {
    rx: watch::Receiver<Arc<String>>,
    tick: Interval,
    sent_initial: bool,
    wait_fut: Option<ChangeFut>,
}

impl Stream for WatchSseStream {
    type Item = Result<Event, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if !self.sent_initial {
            self.sent_initial = true;
            let payload = (*self.rx.borrow_and_update()).clone();
            let _ = self.tick.poll_tick(cx);
            return Poll::Ready(Some(Ok(Event::default().data(payload.as_str()))));
        }

        // Poll keepalive timer first so clients get a periodic full payload every 1s.
        if self.tick.poll_tick(cx).is_ready() {
            let payload = (*self.rx.borrow_and_update()).clone();
            return Poll::Ready(Some(Ok(Event::default().data(payload.as_str()))));
        }

        if self.wait_fut.is_none() {
            let mut rx_clone = self.rx.clone();
            self.wait_fut = Some(Box::pin(async move { rx_clone.changed().await }));
        }
        let fut = self.wait_fut.as_mut().unwrap();
        match fut.as_mut().poll(cx) {
            Poll::Ready(Ok(())) => {
                self.wait_fut = None;
                let payload = (*self.rx.borrow_and_update()).clone();
                Poll::Ready(Some(Ok(Event::default().data(payload.as_str()))))
            }
            Poll::Ready(Err(_)) => {
                self.wait_fut = None;
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }
}
