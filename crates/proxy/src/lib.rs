mod forward;
mod path;

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use keyp_core::{Secret, Target};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;

use forward::Forwarder;

pub const DEFAULT_PORT: u16 = 47821;

#[derive(Clone)]
pub struct Route {
    pub target: Target,
    pub value: Secret,
}

pub trait Routes: Send + Sync + 'static {
    fn route(&self, name: &str) -> Option<Route>;
}

impl Routes for HashMap<String, Route> {
    fn route(&self, name: &str) -> Option<Route> {
        self.get(name).cloned()
    }
}

pub struct Proxy {
    addr: SocketAddr,
    listener: TcpListener,
    forwarder: Arc<Forwarder>,
}

impl Proxy {
    pub async fn bind(port: u16, token: String, routes: Arc<dyn Routes>) -> std::io::Result<Self> {
        if token.is_empty() {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
        let addr = listener.local_addr()?;
        let forwarder = Forwarder::new(addr, token, routes).map_err(std::io::Error::other)?;
        Ok(Self {
            addr,
            listener,
            forwarder: Arc::new(forwarder),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn url(&self, name: &str) -> String {
        format!("http://{}/{name}", self.addr)
    }

    pub async fn serve(self) -> std::io::Result<()> {
        // Owning the connections makes dropping this future close them too.
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                accepted = self.listener.accept() => match accepted {
                    Ok((stream, _)) => {
                        connections.spawn(connection(stream, self.forwarder.clone()));
                    }
                    // Running out of file descriptors and the like passes; do not spin meanwhile.
                    Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
                },
                Some(_) = connections.join_next() => {}
            }
        }
    }
}

async fn connection(stream: TcpStream, forwarder: Arc<Forwarder>) {
    // Streamed events are small and must leave at once.
    let _ = stream.set_nodelay(true);
    let service = service_fn(move |request| {
        let forwarder = forwarder.clone();
        async move { Ok::<_, Infallible>(forwarder.handle(request).await) }
    });
    // A broken connection concerns only its client, and nothing about it may be logged.
    let _ = http1::Builder::new()
        .serve_connection(TokioIo::new(stream), service)
        .await;
}
