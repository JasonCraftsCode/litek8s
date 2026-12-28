//! Client-only kube-rs, matching the runner's pooled raw request interface.
mod client_trial;

use anyhow::Result;
use client_trial::{Reply, reply};
use http::Request;
use std::{net::SocketAddr, time::Duration};

struct Client(kube::Client);

impl Client {
    const NAME: &str = "kube";

    fn new(address: SocketAddr, ca: Vec<u8>) -> Result<Self> {
        // Deliberately avoid inferring user credentials or cluster settings.
        let mut config = kube::Config::new(format!("https://{address}").parse()?);
        config.root_cert = Some(vec![ca]);
        config.default_retry = false;
        config.connect_timeout = Some(Duration::from_secs(3));
        Ok(Self(kube::Client::try_from(config)?))
    }

    async fn send(&self, req: Request<Vec<u8>>) -> Result<Reply> {
        reply(self.0.send(req.map(kube::client::Body::from)).await?).await
    }
}

fn main() -> Result<()> {
    client_trial::run()
}
