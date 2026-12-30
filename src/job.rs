//! Work on a thread of its own, so the window never waits for it.

use std::io::{PipeReader, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

pub struct Job<T> {
    result: Receiver<T>,
    /// Readable once there is a result.
    ready: PipeReader,
}

impl<T: Send + 'static> Job<T> {
    /// `work` hands its result to the function it gets.
    pub fn start(work: impl FnOnce(&dyn Fn(T)) + Send + 'static) -> std::io::Result<Self> {
        let (send, result) = channel();
        let (ready, wake) = std::io::pipe()?;
        std::thread::Builder::new().spawn(move || {
            work(&|value| {
                // Nobody listens any more when the job was dropped.
                if send.send(value).is_ok() {
                    let _ = (&wake).write_all(b".");
                }
            })
        })?;
        Ok(Self { result, ready })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.ready.as_fd()
    }

    pub fn poll(&self) -> Option<T> {
        self.result.try_recv().ok()
    }

    /// Waits for the result, at most this long when there is a limit.
    pub fn wait(&self, limit: Option<Duration>) -> Option<T> {
        match limit {
            Some(limit) => self.result.recv_timeout(limit).ok(),
            None => self.result.recv().ok(),
        }
    }
}
