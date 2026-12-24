//! greetd's protocol (greetd-ipc(7)): messages of JSON, each behind its length as
//! a 32-bit number in the machine's byte order, on the socket `GREETD_SOCK` names.
//! greetd checks the password through PAM and starts the session; nothing of that
//! happens here.

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;

use serde_json::{json, Value};

/// The kind of question PAM asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// An answer that must not show: the password, a code.
    Secret,
    /// An answer that may show.
    Visible,
    /// Nothing to answer: something to read.
    Info,
    Error,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Reply {
    Success,
    /// `auth`: the answer was wrong; else something else failed.
    Error { auth: bool, text: String },
    Ask { kind: Ask, text: String },
}

/// An answer to a question. Its bytes are overwritten when dropped.
pub struct Answer(Option<String>);

impl Answer {
    pub fn new(s: &str) -> Answer {
        Answer(Some(s.to_string()))
    }

    pub fn none() -> Answer {
        Answer(None)
    }
}

/// Overwrites a string that held a secret.
pub fn wipe(s: &mut String) {
    // SAFETY: zeros are valid UTF-8, and the length stays within the text.
    for b in unsafe { s.as_bytes_mut() } {
        // SAFETY: a valid, exclusive reference.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

impl Drop for Answer {
    fn drop(&mut self) {
        if let Some(s) = &mut self.0 {
            wipe(s);
        }
    }
}

pub enum Request {
    Create(String),
    Answer(Answer),
    Start { cmd: Vec<String>, env: Vec<String> },
    Cancel,
}

fn body(r: &Request) -> Value {
    match r {
        Request::Create(user) => json!({"type": "create_session", "username": user}),
        Request::Answer(a) => match &a.0 {
            Some(s) => json!({"type": "post_auth_message_response", "response": s}),
            None => json!({"type": "post_auth_message_response"}),
        },
        Request::Start { cmd, env } => json!({"type": "start_session", "cmd": cmd, "env": env}),
        Request::Cancel => json!({"type": "cancel_session"}),
    }
}

fn parse(v: &Value) -> Reply {
    let text = |k: &str| v[k].as_str().unwrap_or("").trim().to_string();
    match v["type"].as_str() {
        Some("success") => Reply::Success,
        Some("auth_message") => {
            let kind = match v["auth_message_type"].as_str() {
                Some("visible") => Ask::Visible,
                Some("info") => Ask::Info,
                Some("error") => Ask::Error,
                _ => Ask::Secret,
            };
            Reply::Ask { kind, text: text("auth_message") }
        }
        _ => Reply::Error { auth: v["error_type"].as_str() == Some("auth_error"), text: text("description") },
    }
}

fn send(s: &mut UnixStream, r: &Request) -> io::Result<()> {
    let mut text = body(r).to_string();
    let mut frame = Vec::with_capacity(text.len() + 4);
    frame.extend_from_slice(&(text.len() as u32).to_ne_bytes());
    frame.extend_from_slice(text.as_bytes());
    let done = s.write_all(&frame);
    wipe(&mut text);
    frame.fill(0);
    std::hint::black_box(&frame);
    done
}

fn receive(s: &mut UnixStream) -> io::Result<Reply> {
    let mut n = [0u8; 4];
    s.read_exact(&mut n)?;
    let n = u32::from_ne_bytes(n) as usize;
    if n > 1 << 20 {
        return Err(io::Error::other("a message too long"));
    }
    let mut b = vec![0u8; n];
    s.read_exact(&mut b)?;
    Ok(parse(&serde_json::from_slice(&b)?))
}

/// One request and its answer. After an error greetd wants the session cancelled
/// before another one: done here.
pub fn talk(s: &mut UnixStream, r: &Request) -> io::Result<Reply> {
    send(s, r)?;
    let reply = receive(s)?;
    if matches!(reply, Reply::Error { .. }) && !matches!(r, Request::Cancel) {
        send(s, &Request::Cancel)?;
        receive(s)?;
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(s: &mut UnixStream) -> Value {
        let mut n = [0u8; 4];
        s.read_exact(&mut n).unwrap();
        let mut b = vec![0u8; u32::from_ne_bytes(n) as usize];
        s.read_exact(&mut b).unwrap();
        serde_json::from_slice(&b).unwrap()
    }

    fn write(s: &mut UnixStream, v: Value) {
        let t = v.to_string();
        s.write_all(&(t.len() as u32).to_ne_bytes()).unwrap();
        s.write_all(t.as_bytes()).unwrap();
    }

    #[test]
    fn a_wrong_password_cancels_the_session() {
        let (mut here, mut greetd) = UnixStream::pair().unwrap();
        let other = std::thread::spawn(move || {
            assert_eq!(read(&mut greetd), json!({"type": "create_session", "username": "ada"}));
            write(&mut greetd, json!({"type": "auth_message", "auth_message_type": "secret", "auth_message": "Password: "}));
            assert_eq!(read(&mut greetd), json!({"type": "post_auth_message_response", "response": "no"}));
            write(&mut greetd, json!({"type": "error", "error_type": "auth_error", "description": "pam"}));
            assert_eq!(read(&mut greetd), json!({"type": "cancel_session"}));
            write(&mut greetd, json!({"type": "success"}));
        });
        assert_eq!(talk(&mut here, &Request::Create("ada".into())).unwrap(), Reply::Ask { kind: Ask::Secret, text: "Password:".into() });
        assert_eq!(talk(&mut here, &Request::Answer(Answer::new("no"))).unwrap(), Reply::Error { auth: true, text: "pam".into() });
        other.join().unwrap();
    }
}
