//! Its own test binary, because it changes the environment of the whole process.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use keyp_core::{Auth, Secret, Target};
use keyp_proxy::{Proxy, Route};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

#[test]
fn plain_http_targets_bypass_the_system_proxy() {
    let interceptor = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    interceptor.set_nonblocking(true).unwrap();
    let address = format!("http://{}", interceptor.local_addr().unwrap());
    // SAFETY: the only test in this binary, and no other thread exists yet.
    unsafe {
        for variable in ["HTTP_PROXY", "http_proxy", "ALL_PROXY"] {
            std::env::set_var(variable, &address);
        }
        std::env::remove_var("NO_PROXY");
        std::env::remove_var("no_proxy");
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let route = Route {
            target: Target {
                base_url: format!("http://{}", upstream.local_addr().unwrap()),
                auth: Auth::Bearer,
                base_url_env: None,
                base_path: String::new(),
            },
            value: Secret::new("sk-real"),
        };
        tokio::spawn(async move {
            let (mut stream, _) = upstream.accept().await.unwrap();
            let mut buffer = [0; 4096];
            let _ = stream.read(&mut buffer).await.unwrap();
            stream
                .write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
                .await
                .unwrap();
        });
        let routes = HashMap::from([("local".to_owned(), route)]);
        let proxy = Proxy::bind(0, "token".into(), Arc::new(routes))
            .await
            .unwrap();
        let addr = proxy.addr();
        tokio::spawn(proxy.serve());

        let mut client = TcpStream::connect(addr).await.unwrap();
        let request =
            format!("GET /local/x HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer token\r\n\r\n");
        client.write_all(request.as_bytes()).await.unwrap();
        let mut buffer = [0; 12];
        // A request sent through the interceptor is never answered.
        timeout(Duration::from_secs(5), client.read_exact(&mut buffer))
            .await
            .expect("the request did not reach the upstream directly")
            .unwrap();
        assert_eq!(&buffer, b"HTTP/1.1 204");
    });
    assert!(interceptor.accept().is_err(), "the key went to a proxy");
}
