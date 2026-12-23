//! A relay on 127.0.0.1 without TLS, for measurements on one machine.
use iroh_relay::server::{RelayConfig, Server, ServerConfig};

fn main() {
    let port = std::env::args().nth(1).and_then(|p| p.parse().ok()).unwrap_or(0u16);
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let mut c = ServerConfig::default();
        c.relay = Some(RelayConfig::new((std::net::Ipv4Addr::LOCALHOST, port)));
        let s = Server::spawn(c).await.expect("relay");
        println!("http://{}", s.http_addr().expect("address"));
        std::future::pending::<()>().await
    });
}
