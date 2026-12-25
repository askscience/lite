//! The backend on its own thread: probing, checking and installing never hold
//! the window. Answers come back in the order asked; the socket wakes the loop.

use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{channel, Receiver, Sender};

use lite_installer_core::rpc::{Backend, Request, Response};

pub struct Worker {
    requests: Sender<Request>,
    answers: Receiver<Response>,
    wake: UnixStream,
}

impl Worker {
    pub fn start(mut backend: Box<dyn Backend + Send>) -> std::io::Result<Worker> {
        let (requests, incoming) = channel::<Request>();
        let (outgoing, answers) = channel::<Response>();
        let (wake, mut ring) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        std::thread::Builder::new().name("installer".into()).spawn(move || {
            for request in incoming {
                if outgoing.send(backend.handle(request)).is_err() || ring.write_all(&[1]).is_err() {
                    break;
                }
            }
        })?;
        Ok(Worker { requests, answers, wake })
    }

    pub fn send(&self, request: Request) {
        // A dead thread shows as no answer; there is nothing else to tell it.
        let _ = self.requests.send(request);
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    pub fn take(&mut self) -> Vec<Response> {
        let mut bytes = [0u8; 64];
        while matches!(self.wake.read(&mut bytes), Ok(n) if n > 0) {}
        self.answers.try_iter().collect()
    }
}
