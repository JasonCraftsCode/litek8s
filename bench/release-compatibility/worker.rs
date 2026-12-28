use anyhow::{Result, ensure};
use litek8s::kube::{
    agent::protocol::{Frame, Message, read_frame, write_frame},
    join::Client,
};
use serde_json::json;
use std::{path::Path, time::Duration};
#[tokio::main]
async fn main() -> Result<()> {
    let root = std::env::var("LITEK8S_HOME")?;
    let mut client = Client::new(
        &std::env::var("FIXTURE_URL")?,
        &std::env::var("LITEK8S_TOKEN")?,
        "old",
        Path::new(&root),
    )?;
    let joined = client.join().await?;
    let mut io = client.connect().await?;
    let node = json!({"metadata":{"name":"old"}, "spec":{"podCIDR":joined.pod_cidr}, "status":{}});
    write_frame(
        &mut io,
        &Frame::Control(Message::Hello {
            node,
            features: vec!["pod-events".into()],
        }),
    )
    .await?;
    ensure!(
        matches!(
            read_frame(&mut io).await?,
            Some(Frame::Control(Message::Welcome { .. }))
        ),
        "no welcome"
    );
    write_frame(&mut io, &Frame::Control(Message::Heartbeat)).await?;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match read_frame(&mut io).await? {
                Some(Frame::Control(Message::HeartbeatAck)) => return Ok::<_, anyhow::Error>(()),
                None => anyhow::bail!("server dropped the old client"),
                _ => {}
            }
        }
    })
    .await??;
    println!("release 0.2.28 client joined, decoded Welcome, received HeartbeatAck");
    Ok(())
}
