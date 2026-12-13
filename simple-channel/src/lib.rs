use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;
use tokio::sync::broadcast::error::TryRecvError;

pub struct SimpleChannel<T> {
    _queue: Arc<Mutex<VecDeque<T>>>,
    _capacity: usize,
    _notify: Arc<Notify>,
    _receivers: Arc<AtomicUsize>,
}

#[derive(Clone)]
pub struct SimpleSender<T> {
    queue: Arc<Mutex<VecDeque<T>>>,
    capacity: usize,
    notify: Arc<Notify>,
    receivers: Arc<AtomicUsize>,
}

pub struct SimpleReceiver<T> {
    queue: Arc<Mutex<VecDeque<T>>>,
    notify: Arc<Notify>,
    receivers: Arc<AtomicUsize>,
}

impl<T> Clone for SimpleReceiver<T> {
    fn clone(&self) -> Self {
        self.receivers.fetch_add(1, Ordering::Relaxed);
        Self {
            queue: self.queue.clone(),
            notify: self.notify.clone(),
            receivers: self.receivers.clone(),
        }
    }
}

impl<T> Drop for SimpleReceiver<T> {
    fn drop(&mut self) {
        self.receivers.fetch_sub(1, Ordering::Relaxed);
    }
}

impl<T> SimpleChannel<T> {
    pub fn channel(capacity: usize) -> (SimpleSender<T>, SimpleReceiver<T>) {
        let queue = Arc::new(Mutex::new(VecDeque::with_capacity(capacity)));
        let notify = Arc::new(Notify::new());
        let receivers = Arc::new(AtomicUsize::new(1));
        let sender = SimpleSender {
            queue: queue.clone(),
            capacity,
            notify: notify.clone(),
            receivers: receivers.clone(),
        };
        let receiver = SimpleReceiver {
            queue,
            notify,
            receivers,
        };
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
        self.receivers.load(Ordering::Relaxed) > 0
    }

    pub fn send(&self, msg: T) {
        if !self.has_receivers() || self.capacity == 0 {
            return;
        }
        {
            let mut queue = self.queue.lock().unwrap();
            if queue.len() >= self.capacity {
                queue.pop_front();
            }
            queue.push_back(msg);
        }
        self.notify.notify_one();
    }

    pub fn subscribe(&self) -> SimpleReceiver<T> {
        self.receivers.fetch_add(1, Ordering::Relaxed);
        SimpleReceiver {
            queue: self.queue.clone(),
            notify: self.notify.clone(),
            receivers: self.receivers.clone(),
        }
    }
}

impl<T> SimpleReceiver<T> {
    pub async fn recv(&self) -> Result<T, TryRecvError> {
        loop {
            let mut notified = std::pin::pin!(self.notify.notified());
            {
                let mut queue = self.queue.lock().unwrap();
                if let Some(msg) = queue.pop_front() {
                    return Ok(msg);
                }
                notified.as_mut().enable();
            }
            notified.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[tokio::test]
    async fn send_without_receivers_drops_immediately() {
        let (tx, rx) = SimpleChannel::<u32>::channel(4);
        drop(rx);
        assert!(!tx.has_receivers());

        tx.send(1);
        tx.send(2);

        let rx = tx.subscribe();
        tx.send(3);
        assert_eq!(rx.recv().await.unwrap(), 3);
    }

    #[tokio::test]
    async fn bounded_channel_overflow_drops_oldest_only() {
        let (tx, rx) = SimpleChannel::<u32>::channel(3);
        tx.send(1);
        tx.send(2);
        tx.send(3);
        tx.send(4);
        tx.send(5);

        assert_eq!(rx.recv().await.unwrap(), 3);
        assert_eq!(rx.recv().await.unwrap(), 4);
        assert_eq!(rx.recv().await.unwrap(), 5);
    }
}
