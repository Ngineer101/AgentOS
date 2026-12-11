//! The client sends an upload as small pieces with several unanswered at
//! once; the host must put them together in order. In process, no socket.

mod common;

use agenthost_client::Client;
use agenthost_host::api::{serve_connection, Principal};
use agenthost_host::Host;
use common::*;
use tokio::sync::mpsc;

#[tokio::test]
async fn pipelined_pieces_arrive_whole_and_in_order() {
    let dir = short_tempdir();
    let host = Host::open(test_config(dir.path())).unwrap();
    let (tx, rx) = mpsc::channel(64);
    let (otx, orx) = mpsc::channel(256);
    tokio::spawn(serve_connection(host.clone(), Principal::local(), rx, otx));
    let (c, _n) = Client::over(tx, orx, "test").await.unwrap();

    // Many pieces, the last one short, every byte telling its position.
    let data: Vec<u8> = (0..1_000_003u32).map(|i| (i % 251) as u8).collect();
    let mut seen = vec![];
    let a = c.upload("big.bin", None, &data, |sent, total| seen.push((sent, total))).await.unwrap();
    assert_eq!(a.size, data.len() as u64);
    // Progress only ever counts pieces the host has answered, in order.
    assert!(seen.len() > 5, "{} progress steps", seen.len());
    assert!(seen.windows(2).all(|w| w[0].0 < w[1].0));
    assert_eq!(seen.last(), Some(&(data.len() as u64, data.len() as u64)));

    let stored = std::fs::read(host.ctx.cfg.data_dir.join("uploads").join(&a.attachment_id).join("data")).unwrap();
    assert!(stored == data, "the stored file differs from what was sent");
}
