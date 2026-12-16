use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;
use tokio::sync::broadcast::error::TryRecvError;

struct ChannelInner<T> {
    queue: Mutex<VecDeque<T>>,
    len: AtomicUsize,
    notify: Notify,
    senders: AtomicUsize,
    receivers: AtomicUsize,
}

pub struct SimpleChannel<T> {
    _inner: Arc<ChannelInner<T>>,
    _capacity: usize,
}

pub struct SimpleSender<T> {
    inner: Arc<ChannelInner<T>>,
    capacity: usize,
}

impl<T> Clone for SimpleSender<T> {
    fn clone(&self) -> Self {
        self.inner.senders.fetch_add(1, Ordering::AcqRel);
        Self {
            inner: Arc::clone(&self.inner),
            capacity: self.capacity,
        }
    }
}

impl<T> Drop for SimpleSender<T> {
    fn drop(&mut self) {
        if self.inner.senders.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.inner.notify.notify_waiters();
        }
    }
}

pub struct SimpleReceiver<T> {
    inner: Arc<ChannelInner<T>>,
}

impl<T> Clone for SimpleReceiver<T> {
    fn clone(&self) -> Self {
        self.inner.receivers.fetch_add(1, Ordering::AcqRel);
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<T> Drop for SimpleReceiver<T> {
    fn drop(&mut self) {
        if self.inner.receivers.fetch_sub(1, Ordering::AcqRel) == 1 {
            let mut queue = self
                .inner
                .queue
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if self.inner.receivers.load(Ordering::Acquire) == 0 {
                queue.clear();
                self.inner.len.store(0, Ordering::Release);
            }
        }
    }
}

impl<T> SimpleChannel<T> {
    pub fn channel(capacity: usize) -> (SimpleSender<T>, SimpleReceiver<T>) {
        let inner = Arc::new(ChannelInner {
            queue: Mutex::new(VecDeque::with_capacity(capacity)),
            len: AtomicUsize::new(0),
            notify: Notify::new(),
            senders: AtomicUsize::new(1),
            receivers: AtomicUsize::new(1),
        });
        let sender = SimpleSender {
            inner: Arc::clone(&inner),
            capacity,
        };
        let receiver = SimpleReceiver { inner };
        (sender, receiver)
    }

    /// Creates a channel that keeps every message until it is received, for events that must
    /// each be handled rather than replaced by a newer snapshot.
    pub fn unbounded() -> (SimpleSender<T>, SimpleReceiver<T>) {
        let (mut sender, receiver) = Self::channel(0);
        // A queue never holds this many messages, so it is never evicted.
        sender.capacity = usize::MAX;
        (sender, receiver)
    }
}

impl<T> SimpleSender<T> {
    pub fn has_receivers(&self) -> bool {
        self.inner.receivers.load(Ordering::Acquire) > 0
    }

    pub fn send(&self, msg: T) {
        if !self.has_receivers() || self.capacity == 0 {
            return;
        }
        {
            let mut queue = self.inner.queue.lock().unwrap();
            if self.inner.receivers.load(Ordering::Acquire) == 0 {
                return;
            }
            if queue.len() >= self.capacity {
                queue.pop_front();
            }
            queue.push_back(msg);
            self.inner.len.store(queue.len(), Ordering::SeqCst);
        }
        self.inner.notify.notify_one();
    }

    pub fn subscribe(&self) -> SimpleReceiver<T> {
        self.inner.receivers.fetch_add(1, Ordering::AcqRel);
        SimpleReceiver {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<T> SimpleReceiver<T> {
    fn try_pop(&self) -> Option<T> {
        let mut queue = self.inner.queue.lock().unwrap();
        let msg = queue.pop_front()?;
        self.inner.len.store(queue.len(), Ordering::SeqCst);
        Some(msg)
    }

    pub async fn recv(&self) -> Result<T, TryRecvError> {
        loop {
            if self.inner.len.load(Ordering::Acquire) > 0
                && let Some(msg) = self.try_pop()
            {
                return Ok(msg);
            }
            if self.inner.senders.load(Ordering::Acquire) == 0 {
                return self.try_pop().ok_or(TryRecvError::Closed);
            }
            let mut notified = std::pin::pin!(self.inner.notify.notified());
            notified.as_mut().enable();
            if self.inner.len.load(Ordering::SeqCst) > 0
                && let Some(msg) = self.try_pop()
            {
                return Ok(msg);
            }
            if self.inner.senders.load(Ordering::Acquire) == 0 {
                return self.try_pop().ok_or(TryRecvError::Closed);
            }
            notified.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::pin::pin;
    use std::task::{Context, Poll, Wake, Waker};
    use std::thread::{self, Thread};
    use std::time::{Duration, Instant};

    struct ThreadWaker(Thread);

    impl Wake for ThreadWaker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }

        fn wake_by_ref(self: &Arc<Self>) {
            self.0.unpark();
        }
    }

    fn block_on_timeout<F: Future>(future: F, timeout: Duration) -> F::Output {
        let mut future = pin!(future);
        let waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
        let mut cx = Context::from_waker(&waker);
        let deadline = Instant::now() + timeout;
        loop {
            match future.as_mut().poll(&mut cx) {
                Poll::Ready(output) => return output,
                Poll::Pending => {
                    let now = Instant::now();
                    assert!(now < deadline, "future timed out (possible lost wakeup)");
                    thread::park_timeout(deadline - now);
                }
            }
        }
    }

    #[test]
    fn receiver_count_tracks_create_subscribe_clone_and_drop() {
        let (tx, rx1) = SimpleChannel::<u32>::channel(4);
        assert!(tx.has_receivers());

        let rx2 = tx.subscribe();
        let rx3 = rx1.clone();
        assert!(tx.has_receivers());

        drop(rx1);
        assert!(tx.has_receivers());
        drop(rx2);
        assert!(tx.has_receivers());
        drop(rx3);
        assert!(!tx.has_receivers());

        let rx4 = tx.subscribe();
        assert!(tx.has_receivers());
        drop(rx4);
        assert!(!tx.has_receivers());
    }

    #[test]
    fn send_without_receivers_drops_immediately() {
        let (tx, rx) = SimpleChannel::<u32>::channel(4);
        drop(rx);
        assert!(!tx.has_receivers());

        tx.send(1);
        tx.send(2);

        let rx = tx.subscribe();
        tx.send(3);
        assert_eq!(
            block_on_timeout(rx.recv(), Duration::from_secs(2)).unwrap(),
            3
        );
    }

    #[test]
    fn bounded_channel_overflow_drops_oldest_only() {
        let (tx, rx) = SimpleChannel::<u32>::channel(3);
        tx.send(1);
        tx.send(2);
        tx.send(3);
        tx.send(4);
        tx.send(5);

        assert_eq!(
            block_on_timeout(rx.recv(), Duration::from_secs(2)).unwrap(),
            3
        );
        assert_eq!(
            block_on_timeout(rx.recv(), Duration::from_secs(2)).unwrap(),
            4
        );
        assert_eq!(
            block_on_timeout(rx.recv(), Duration::from_secs(2)).unwrap(),
            5
        );
    }

    #[test]
    fn dropping_last_receiver_clears_retained_queue() {
        let (tx, rx1) = SimpleChannel::<Arc<()>>::channel(4);
        let rx2 = rx1.clone();
        let token = Arc::new(());
        tx.send(Arc::clone(&token));
        tx.send(Arc::clone(&token));
        assert_eq!(Arc::strong_count(&token), 3);

        // Dropping one of two receivers keeps queued items intact.
        drop(rx1);
        assert_eq!(Arc::strong_count(&token), 3);

        // Dropping the last receiver clears the queue immediately.
        drop(rx2);
        assert_eq!(Arc::strong_count(&token), 1);

        // A later subscriber does not see stale items from before disconnect.
        let rx3 = tx.subscribe();
        let fresh = Arc::new(());
        tx.send(Arc::clone(&fresh));
        let received = block_on_timeout(rx3.recv(), Duration::from_secs(2)).unwrap();
        assert!(Arc::ptr_eq(&received, &fresh));
    }

    #[test]
    fn concurrent_send_and_recv_does_not_lose_wakeups() {
        let (tx, rx) = SimpleChannel::<usize>::unbounded();
        let count = 2_000;
        let producer = thread::spawn(move || {
            for i in 0..count {
                tx.send(i);
                if i % 64 == 0 {
                    thread::yield_now();
                }
            }
        });
        for expected in 0..count {
            let value = block_on_timeout(rx.recv(), Duration::from_secs(5)).unwrap();
            assert_eq!(value, expected);
        }
        producer.join().unwrap();
    }

    #[test]
    fn recv_returns_closed_when_all_senders_already_dropped() {
        let (tx1, rx) = SimpleChannel::<u32>::channel(4);
        let tx2 = tx1.clone();
        tx1.send(42);
        drop(tx1);
        drop(tx2);

        assert_eq!(block_on_timeout(rx.recv(), Duration::from_secs(2)), Ok(42));
        assert_eq!(
            block_on_timeout(rx.recv(), Duration::from_secs(2)),
            Err(TryRecvError::Closed)
        );
    }

    #[test]
    fn recv_returns_closed_when_last_sender_drops_while_awaiting() {
        let (tx1, rx) = SimpleChannel::<u32>::channel(4);
        let tx2 = tx1.clone();
        let dropper = thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            drop(tx1);
            thread::sleep(Duration::from_millis(20));
            drop(tx2);
        });

        assert_eq!(
            block_on_timeout(rx.recv(), Duration::from_secs(2)),
            Err(TryRecvError::Closed)
        );
        dropper.join().unwrap();
    }

    #[test]
    fn recv_drains_message_sent_immediately_before_last_sender_drops() {
        for i in 0..500 {
            let (tx, rx) = SimpleChannel::<usize>::channel(4);
            let producer = thread::spawn(move || {
                tx.send(i);
                drop(tx);
            });
            assert_eq!(block_on_timeout(rx.recv(), Duration::from_secs(2)), Ok(i));
            assert_eq!(
                block_on_timeout(rx.recv(), Duration::from_secs(2)),
                Err(TryRecvError::Closed)
            );
            producer.join().unwrap();
        }
    }

    #[test]
    fn send_does_not_retain_message_when_last_receiver_drops() {
        for _ in 0..200 {
            let (tx, rx) = SimpleChannel::<Arc<()>>::channel(4);
            let token = Arc::new(());
            let tx_token = Arc::clone(&token);
            let sender = thread::spawn(move || {
                tx.send(tx_token);
            });
            drop(rx);
            sender.join().unwrap();
            assert_eq!(Arc::strong_count(&token), 1);
        }
    }
}
