//! lite-login: the login screen, in front of greetd.
//!
//! greetd runs it (through `lite-greeter`, inside a small sway) as the greeter's
//! user. It asks for the user and the password, hands them to greetd
//! ([`greetd`]) and ends once greetd agrees to start the session.

mod greetd;
mod screen;
mod who;

fn main() {
    let Some(socket) = std::env::var_os("GREETD_SOCK") else {
        eprintln!("lite-login: GREETD_SOCK is not set; greetd starts this program (docs/session.md)");
        std::process::exit(2);
    };
    std::process::exit(screen::run(socket.into()));
}
