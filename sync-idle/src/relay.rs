//! A relay on 127.0.0.1 with a certificate of its own, for measurements on one machine.

fn main() {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let (_map, url, server) = iroh::test_utils::run_relay_server().await.expect("relay");
        println!("{url} {}", server.quic_addr().expect("quic").port());
        std::future::pending::<()>().await
    });
}
