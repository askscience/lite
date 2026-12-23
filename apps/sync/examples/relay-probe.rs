//! Temporary: two passing endpoints on one machine meet through iroh's public relays.
//! Prints times and whether the way is direct, never an address.
use std::time::{Duration, Instant};

use iroh::{EndpointAddr, Watcher};
use lite_sync::net::{self, Way};
use lite_sync_core::config::Net;
use lite_sync_core::crypto::random;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    for relay_only in [false, true] {
        println!("-- {}", if relay_only { "relay only" } else { "any way" });
        let way = Way { net: Net::Public, relay_only, ..Way::default() };
        let t = Instant::now();
        let a = net::bind(&random(), 0, Some(net::SYNC), &way, None).await.unwrap();
        let b = net::bind(&random(), 0, None, &way, None).await.unwrap();
        for (n, e) in [("a", &a), ("b", &b)] {
            let ok = tokio::time::timeout(Duration::from_secs(20), e.online()).await.is_ok();
            println!("{n}: at its relay {ok}, {} ms after the start", t.elapsed().as_millis());
        }
        let Some(url) = a.watch_addr().get().relay_urls().next().cloned() else { return println!("no relay") };
        let e = a.clone();
        let accept = tokio::spawn(async move {
            let c = e.accept().await.unwrap().await.unwrap();
            let (mut tx, mut rx) = c.accept_bi().await.unwrap();
            let b = rx.read_to_end(100_000).await.unwrap();
            tx.write_all(&b).await.unwrap();
            tx.finish().unwrap();
            c.closed().await;
        });
        let t = Instant::now();
        let c = b.connect(EndpointAddr::new(a.id()).with_relay_url(url), net::SYNC).await.unwrap();
        println!("connected in {} ms", t.elapsed().as_millis());
        let (mut tx, mut rx) = c.open_bi().await.unwrap();
        tx.write_all(&[7; 4000]).await.unwrap();
        tx.finish().unwrap();
        println!("4000 bytes there and back: {} at {} ms", rx.read_to_end(100_000).await.unwrap().len(), t.elapsed().as_millis());
        let mut was = None;
        while t.elapsed() < Duration::from_secs(12) {
            let now: Vec<bool> = c.paths().iter().filter(|p| p.is_selected()).map(|p| p.is_relay()).collect();
            if was.as_ref() != Some(&now) {
                println!("{} ms: the way in use goes through a relay: {now:?}", t.elapsed().as_millis());
                was = Some(now);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        c.close(0u32.into(), b"");
        let _ = accept.await;
        a.close().await;
        b.close().await;
    }
}
