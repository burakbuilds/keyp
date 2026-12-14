use std::collections::HashMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use futures_util::stream;
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::body::{Frame, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{HeaderMap, Request, Response, StatusCode, header};
use hyper_util::rt::TokioIo;
use keyp_core::{Auth, Secret, Target};
use keyp_proxy::{Proxy, Route, Routes};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::time::timeout;

const TOKEN: &str = "keyp-test-token";
const AUTH: &str = "Authorization: Bearer keyp-test-token";
const BEARER_KEY: &str = "sk-bearer-real";
const HEADER_KEY: &str = "sk-header-real";
const GZIPPED: &[u8] = &[0x1f, 0x8b, 0x08, 0x00, 0xff, 0x00];
const PATIENCE: Duration = Duration::from_secs(5);

struct Seen {
    method: String,
    target: String,
    headers: HeaderMap,
    body: Vec<u8>,
}

struct Upstream {
    addr: SocketAddr,
    requests: mpsc::UnboundedReceiver<Seen>,
    chunks: mpsc::UnboundedReceiver<Bytes>,
    events: mpsc::UnboundedSender<Bytes>,
}

#[derive(Clone)]
struct Recorder {
    requests: mpsc::UnboundedSender<Seen>,
    chunks: mpsc::UnboundedSender<Bytes>,
    events: Arc<Mutex<Option<mpsc::UnboundedReceiver<Bytes>>>>,
}

type MockBody = UnsyncBoxBody<Bytes, Infallible>;

/// Records every request and picks the response from the last path segment.
async fn answer(
    request: Request<Incoming>,
    recorder: Recorder,
) -> Result<Response<MockBody>, hyper::Error> {
    let (parts, mut incoming) = request.into_parts();
    let to = parts.headers.get("x-redirect-to").cloned();
    let mut body = Vec::new();
    while let Some(frame) = incoming.frame().await {
        if let Ok(data) = frame?.into_data() {
            body.extend_from_slice(&data);
            let _ = recorder.chunks.send(data);
        }
    }
    let _ = recorder.requests.send(Seen {
        method: parts.method.to_string(),
        target: parts.uri.to_string(),
        headers: parts.headers,
        body,
    });

    let full = |data: &'static [u8]| Full::new(Bytes::from_static(data)).boxed_unsync();
    let mut response = Response::new(full(b"ok"));
    match parts.uri.path().rsplit('/').next() {
        Some("redirect") => {
            *response.status_mut() = StatusCode::FOUND;
            response.headers_mut().insert(
                header::LOCATION,
                "https://elsewhere.example/x".parse().unwrap(),
            );
        }
        Some("gzip") => {
            *response.body_mut() = full(GZIPPED);
            response
                .headers_mut()
                .insert(header::CONTENT_ENCODING, "gzip".parse().unwrap());
        }
        Some("events") => {
            let events = recorder.events.lock().unwrap().take().unwrap();
            let frames = stream::unfold(events, |mut events| async move {
                let data = events.recv().await?;
                Some((Ok::<_, Infallible>(Frame::data(data)), events))
            });
            *response.body_mut() = StreamBody::new(frames).boxed_unsync();
        }
        Some("moved") => {
            *response.status_mut() = StatusCode::TEMPORARY_REDIRECT;
            response.headers_mut().insert(header::LOCATION, to.unwrap());
        }
        _ => {}
    }
    Ok(response)
}

async fn upstream() -> (SocketAddr, Upstream) {
    let (request_sender, requests) = mpsc::unbounded_channel();
    let (chunk_sender, chunks) = mpsc::unbounded_channel();
    let (events, event_receiver) = mpsc::unbounded_channel();
    let recorder = Recorder {
        requests: request_sender,
        chunks: chunk_sender,
        events: Arc::new(Mutex::new(Some(event_receiver))),
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let recorder = recorder.clone();
            let service = service_fn(move |request| answer(request, recorder.clone()));
            tokio::spawn(http1::Builder::new().serve_connection(TokioIo::new(stream), service));
        }
    });
    let upstream = Upstream {
        addr,
        requests,
        chunks,
        events,
    };
    (addr, upstream)
}

fn route(base_url: String, auth: Auth, key: &str) -> Route {
    Route {
        target: Target {
            base_url,
            auth,
            base_url_env: None,
            base_path: String::new(),
        },
        value: Secret::new(key),
    }
}

async fn start(routes: HashMap<String, Route>) -> SocketAddr {
    let proxy = Proxy::bind(0, TOKEN.into(), Arc::new(routes))
        .await
        .unwrap();
    let addr = proxy.addr();
    assert!(addr.ip().is_loopback());
    assert_eq!(proxy.url("openai"), format!("http://{addr}/openai"));
    tokio::spawn(proxy.serve());
    addr
}

/// A proxy with a bearer route under `/api` and an `x-api-key` route at the root.
async fn fixture() -> (SocketAddr, Upstream) {
    let (addr, upstream) = upstream().await;
    let routes = HashMap::from([
        (
            "openai".to_owned(),
            route(format!("http://{addr}/api/"), Auth::Bearer, BEARER_KEY),
        ),
        (
            "anthropic".to_owned(),
            route(
                format!("http://{addr}"),
                Auth::Header("x-api-key".into()),
                HEADER_KEY,
            ),
        ),
    ]);
    (start(routes).await, upstream)
}

struct Reply {
    status: u16,
    head: String,
    body: Vec<u8>,
}

/// Writes the request by hand: a client library would tidy up the paths under test.
async fn raw(proxy: SocketAddr, request: &[u8]) -> Reply {
    let mut stream = TcpStream::connect(proxy).await.unwrap();
    stream.write_all(request).await.unwrap();
    let mut reply = Vec::new();
    timeout(PATIENCE, stream.read_to_end(&mut reply))
        .await
        .unwrap()
        .unwrap();
    let end = reply.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8(reply[..end].to_vec()).unwrap();
    Reply {
        status: head[9..12].parse().unwrap(),
        head,
        body: reply[end + 4..].to_vec(),
    }
}

fn request(proxy: SocketAddr, line: &str, headers: &[&str], body: &str) -> Vec<u8> {
    let mut request = format!("{line} HTTP/1.1\r\n");
    if !headers.iter().any(|header| header.starts_with("Host:")) {
        request += &format!("Host: {proxy}\r\n");
    }
    if !headers
        .iter()
        .any(|header| header.starts_with("Connection:"))
    {
        request += "Connection: close\r\n";
    }
    for header in headers {
        request += &format!("{header}\r\n");
    }
    format!("{request}\r\n{body}").into_bytes()
}

async fn call(proxy: SocketAddr, line: &str, headers: &[&str]) -> Reply {
    raw(proxy, &request(proxy, line, headers, "")).await
}

fn text<'a>(headers: &'a HeaderMap, name: &str) -> Vec<&'a str> {
    headers
        .get_all(name)
        .iter()
        .map(|value| value.to_str().unwrap())
        .collect()
}

fn mentions(headers: &HeaderMap, needle: &str) -> bool {
    headers
        .values()
        .any(|value| value.to_str().is_ok_and(|value| value.contains(needle)))
}

#[tokio::test]
async fn the_real_bearer_key_replaces_the_token() {
    let (proxy, mut upstream) = fixture().await;
    for auth in [AUTH, "authorization: bearer keyp-test-token"] {
        let reply = call(proxy, "GET /openai/v1/models", &[auth]).await;
        assert_eq!((reply.status, reply.body.as_slice()), (200, &b"ok"[..]));

        let seen = upstream.requests.recv().await.unwrap();
        assert_eq!(seen.target, "/api/v1/models");
        assert_eq!(
            text(&seen.headers, "authorization"),
            [format!("Bearer {BEARER_KEY}")]
        );
        assert_ne!(text(&seen.headers, "host"), [proxy.to_string()]);
        assert!(!mentions(&seen.headers, TOKEN));
    }
}

#[tokio::test]
async fn the_real_header_key_replaces_either_token_form() {
    let (proxy, mut upstream) = fixture().await;
    let own = "X-Api-Key: keyp-test-token";
    for headers in [
        &[own][..],
        &[AUTH],
        &[own, "Authorization: Bearer someone-elses"],
        &[AUTH, "x-api-key: stale", "x-api-key: staler"],
    ] {
        assert_eq!(
            call(proxy, "GET /anthropic/v1/messages", headers)
                .await
                .status,
            200
        );
        let seen = upstream.requests.recv().await.unwrap();
        assert_eq!(text(&seen.headers, "x-api-key"), [HEADER_KEY]);
        assert!(!seen.headers.contains_key("authorization"));
        assert!(!mentions(&seen.headers, TOKEN));
    }
}

#[tokio::test]
async fn bad_tokens_get_one_answer_whether_or_not_the_key_exists() {
    let (proxy, mut upstream) = fixture().await;
    let without_date = |reply: Reply| {
        let head: Vec<_> = reply
            .head
            .lines()
            .filter(|line| !line.starts_with("date:"))
            .map(str::to_owned)
            .collect();
        (reply.status, head, reply.body)
    };
    for headers in [
        &[][..],
        &["Authorization: Bearer wrong"],
        &["Authorization: keyp-test-token"],
        &["Authorization: Basic keyp-test-token"],
        &["Authorization: Bearer keyp-test-token-and-more"],
        &["Authorization: Bearer keyp-test-toke"],
        &["x-api-key: wrong"],
        &["x-api-key: Bearer wrong"],
    ] {
        for path in ["openai/x", "anthropic/x", "missing/x"] {
            let reply = without_date(call(proxy, &format!("GET /{path}"), headers).await);
            let reference = without_date(call(proxy, "GET /missing", &[]).await);
            assert_eq!(reply.0, 401, "{path} {headers:?}");
            assert_eq!(reply, reference, "{path} {headers:?}");
        }
    }
    // The token in another route's header form does not open a bearer route.
    let reply = call(proxy, "GET /openai/x", &["x-api-key: keyp-test-token"]).await;
    assert_eq!(reply.status, 401);
    assert_eq!(call(proxy, "GET /missing/x", &[AUTH]).await.status, 404);
    assert_eq!(call(proxy, "GET /", &[AUTH]).await.status, 404);
    // Without the token not even a hostile path is told apart.
    assert_eq!(call(proxy, "GET /openai/../x", &[]).await.status, 401);
    assert!(upstream.requests.try_recv().is_err());
}

#[derive(Default, Clone)]
struct Counted(Arc<AtomicUsize>);

impl Routes for Counted {
    fn route(&self, _: &str) -> Option<Route> {
        self.0.fetch_add(1, Ordering::SeqCst);
        None
    }
}

#[tokio::test]
async fn strangers_never_trigger_a_route_lookup() {
    let lookups = Counted::default();
    let proxy = Proxy::bind(0, TOKEN.into(), Arc::new(lookups.clone()))
        .await
        .unwrap();
    let addr = proxy.addr();
    tokio::spawn(proxy.serve());

    call(addr, "GET /openai/x", &[]).await;
    call(addr, "GET /openai/x", &["Authorization: Bearer wrong"]).await;
    call(addr, "GET /openai/x", &["Host: evil.example", AUTH]).await;
    assert_eq!(lookups.0.load(Ordering::SeqCst), 0);
    call(addr, "GET /openai/x", &[AUTH]).await;
    assert_eq!(lookups.0.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn only_loopback_host_names_are_served() {
    let (proxy, mut upstream) = fixture().await;
    let port = proxy.port();
    for host in [
        "Host: evil.example".to_owned(),
        format!("Host: evil.example:{port}"),
        format!("Host: 127.0.0.1.evil.example:{port}"),
        format!("Host: 0.0.0.0:{port}"),
        format!("Host: [::1]:{port}"),
        "Host: 127.0.0.1".to_owned(),
        "Host: localhost:1".to_owned(),
        "Host:".to_owned(),
    ] {
        let reply = call(proxy, "GET /openai/x", &[&host, AUTH]).await;
        assert_eq!(reply.status, 403, "{host}");
    }
    let twice = [&format!("Host: {proxy}"), "Host: evil.example", AUTH];
    assert_eq!(call(proxy, "GET /openai/x", &twice).await.status, 403);
    let none = format!("GET /openai/x HTTP/1.0\r\n{AUTH}\r\n\r\n");
    assert_eq!(raw(proxy, none.as_bytes()).await.status, 403);
    assert!(upstream.requests.try_recv().is_err());

    let localhost = format!("Host: LocalHost:{port}");
    let reply = call(proxy, "GET /openai/x", &[&localhost, AUTH]).await;
    assert_eq!(reply.status, 200);
}

#[tokio::test]
async fn escapes_and_echoing_methods_never_reach_the_upstream() {
    let (proxy, mut upstream) = fixture().await;
    for target in [
        "//evil.example/x",
        "//openai/x",
        "/openai//evil.example",
        "/openai/%2F%2Fevil.example",
        "/openai@evil.example",
        "/openai/@evil.example",
        "/openai/%40evil.example",
        "/openai/..",
        "/openai/../x",
        "/openai/v1/../../x",
        "/openai/%2e%2e/x",
        "/openai/.%2E/x",
        "/openai/%252e%252e/x",
        "/openai/..%2fx",
        "/openai/a%2f..%2fx",
        "/openai/..%5cx",
        "/openai/..\\x",
        "/openai/..;/x",
        "/../openai/x",
        "/anthropic/../openai/x",
        "http://evil.example/openai/x",
        "http://evil.example@127.0.0.1/openai/x",
    ] {
        let reply = call(proxy, &format!("GET {target}"), &[AUTH]).await;
        assert_eq!(reply.status, 400, "{target}");
    }
    assert_eq!(call(proxy, "OPTIONS *", &[AUTH]).await.status, 400);
    for line in [
        "TRACE /openai/x",
        "trace /openai/x",
        "TRACK /openai/x",
        "CONNECT evil.example:443",
    ] {
        assert_eq!(call(proxy, line, &[AUTH]).await.status, 405, "{line}");
    }
    assert!(upstream.requests.try_recv().is_err());
}

#[tokio::test]
async fn requests_keep_their_path_query_headers_and_body() {
    let (proxy, mut upstream) = fixture().await;
    let query = "a=1&a=2&b=%2F..%2F&c&d=x+y&next=//evil.example/@x";
    let line = format!("PATCH /openai/v1/files/a%2Fb/m@1?{query}");
    let headers = [
        AUTH,
        "Content-Type: application/json",
        "Content-Length: 7",
        "Accept-Encoding: br",
        "X-Custom: kept",
        "Connection: close, x-named-hop",
        "X-Named-Hop: dropped",
        "Keep-Alive: timeout=5",
        "TE: trailers",
        "Trailer: x-checksum",
        "Upgrade: websocket",
        "Proxy-Authorization: Basic cHJveHk=",
        "Proxy-Connection: keep-alive",
    ];
    let reply = raw(proxy, &request(proxy, &line, &headers, r#"{"a":1}"#)).await;
    assert_eq!(reply.status, 200);

    let seen = upstream.requests.recv().await.unwrap();
    assert_eq!(seen.method, "PATCH");
    assert_eq!(seen.target, format!("/api/v1/files/a%2Fb/m@1?{query}"));
    assert_eq!(seen.body, br#"{"a":1}"#);
    assert_eq!(text(&seen.headers, "content-length"), ["7"]);
    assert_eq!(text(&seen.headers, "content-type"), ["application/json"]);
    assert_eq!(text(&seen.headers, "accept-encoding"), ["br"]);
    assert_eq!(text(&seen.headers, "x-custom"), ["kept"]);
    for dropped in [
        "connection",
        "x-named-hop",
        "keep-alive",
        "te",
        "trailer",
        "upgrade",
        "proxy-authorization",
        "proxy-connection",
        "transfer-encoding",
    ] {
        assert!(!seen.headers.contains_key(dropped), "{dropped}");
    }

    let empty = [AUTH, "Content-Length: 0"];
    assert_eq!(call(proxy, "POST /openai/x", &empty).await.status, 200);
    let seen = upstream.requests.recv().await.unwrap();
    assert_eq!(text(&seen.headers, "content-length"), ["0"]);

    // A client cannot make the proxy drop the key by naming its header as hop-by-hop.
    let named = [AUTH, "Connection: close, x-api-key, authorization"];
    assert_eq!(call(proxy, "GET /anthropic/x", &named).await.status, 200);
    let seen = upstream.requests.recv().await.unwrap();
    assert_eq!(text(&seen.headers, "x-api-key"), [HEADER_KEY]);
    assert!(!seen.headers.contains_key("transfer-encoding"));
    assert!(!seen.headers.contains_key("content-length"));
}

#[tokio::test]
async fn request_bodies_are_streamed_up() {
    let (proxy, mut upstream) = fixture().await;
    let mut stream = TcpStream::connect(proxy).await.unwrap();
    let headers = [AUTH, "Transfer-Encoding: chunked"];
    let start = request(proxy, "POST /openai/upload", &headers, "5\r\nfirst\r\n");
    stream.write_all(&start).await.unwrap();

    let chunk = timeout(PATIENCE, upstream.chunks.recv()).await.unwrap();
    assert_eq!(chunk.unwrap(), "first");

    stream.write_all(b"4\r\nlast\r\n0\r\n\r\n").await.unwrap();
    let mut reply = Vec::new();
    timeout(PATIENCE, stream.read_to_end(&mut reply))
        .await
        .unwrap()
        .unwrap();
    assert!(reply.starts_with(b"HTTP/1.1 200"));
    assert_eq!(upstream.requests.recv().await.unwrap().body, b"firstlast");
}

async fn read_until(stream: &mut TcpStream, received: &mut String, needle: &str) {
    let mut buffer = [0; 1024];
    while !received.contains(needle) {
        let length = timeout(PATIENCE, stream.read(&mut buffer))
            .await
            .unwrap_or_else(|_| panic!("{needle} did not arrive"))
            .unwrap();
        assert_ne!(length, 0, "closed before {needle}");
        received.push_str(std::str::from_utf8(&buffer[..length]).unwrap());
    }
}

#[tokio::test]
async fn responses_stream_and_hanging_up_releases_the_upstream() {
    let (proxy, upstream) = fixture().await;
    let mut stream = TcpStream::connect(proxy).await.unwrap();
    let start = request(proxy, "GET /openai/events", &[AUTH], "");
    stream.write_all(&start).await.unwrap();

    let mut received = String::new();
    for event in ["data: one\n\n", "data: two\n\n"] {
        upstream.events.send(Bytes::from(event)).unwrap();
        read_until(&mut stream, &mut received, event).await;
    }

    drop(stream);
    timeout(PATIENCE, upstream.events.closed()).await.unwrap();
}

#[tokio::test]
async fn responses_are_relayed_as_they_are() {
    let (proxy, mut upstream) = fixture().await;

    let reply = call(proxy, "GET /openai/redirect", &[AUTH]).await;
    assert_eq!(reply.status, 302);
    assert!(reply.head.contains("location: https://elsewhere.example/x"));

    let reply = call(proxy, "GET /openai/gzip", &[AUTH]).await;
    assert!(reply.head.contains("content-encoding: gzip"));
    assert_eq!(reply.body, GZIPPED);

    let reply = call(proxy, "HEAD /openai/x", &[AUTH]).await;
    assert_eq!(reply.status, 200);
    assert!(reply.head.contains("content-length: 2"));
    assert!(reply.body.is_empty());

    for expected in ["GET", "GET", "HEAD"] {
        assert_eq!(upstream.requests.recv().await.unwrap().method, expected);
    }
    assert!(upstream.requests.try_recv().is_err());
}

#[tokio::test]
async fn redirects_back_to_the_upstream_stay_on_the_proxy() {
    let (proxy, mut upstream) = fixture().await;
    let origin = format!("http://{}", upstream.addr);
    let location = async |to: &str| {
        let headers = [AUTH, &format!("x-redirect-to: {to}")];
        let reply = call(proxy, "GET /openai/moved", &headers).await;
        assert_eq!(reply.status, 307, "{to}");
        reply
            .head
            .lines()
            .find_map(|line| line.strip_prefix("location: "))
            .map(str::to_owned)
    };

    for to in ["/api/v1/files?a=b", &format!("{origin}/api/v1/files?a=b")] {
        assert_eq!(location(to).await.unwrap(), "/openai/v1/files?a=b", "{to}");
    }
    // Other origins, a different port included, are left alone.
    for to in [
        "https://elsewhere.example/api/x",
        "//elsewhere.example/api/x",
        "http://127.0.0.1:1/api/x",
        &format!("{origin}/outside"),
    ] {
        assert_eq!(location(to).await.unwrap(), to);
    }
    // Neither form may lead a client onto another key's route.
    assert_eq!(
        location("/anthropic/x").await.unwrap(),
        format!("{origin}/anthropic/x")
    );
    assert_eq!(location(&format!("http://{proxy}/anthropic/x")).await, None);

    // Nothing was followed, and following the rewritten form reaches the same resource.
    while upstream.requests.try_recv().is_ok() {}
    let next = location("/api/v1/files/1").await.unwrap();
    upstream.requests.recv().await.unwrap();
    assert_eq!(
        call(proxy, &format!("GET {next}"), &[AUTH]).await.status,
        200
    );
    let seen = upstream.requests.recv().await.unwrap();
    assert_eq!(seen.target, "/api/v1/files/1");
    assert!(upstream.requests.try_recv().is_err());
}

#[tokio::test]
async fn upstream_and_key_failures_are_502_without_the_key() {
    let closed = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap();
    let base = format!("http://{closed}");
    let routes = HashMap::from([
        (
            "down".to_owned(),
            route(base.clone(), Auth::Bearer, BEARER_KEY),
        ),
        (
            "multiline".to_owned(),
            route(base, Auth::Bearer, "sk-line\nsk-next"),
        ),
        (
            "plain".to_owned(),
            route("http://example.com".into(), Auth::Bearer, BEARER_KEY),
        ),
    ]);
    let proxy = start(routes).await;
    for name in ["down", "multiline", "plain"] {
        let reply = call(proxy, &format!("GET /{name}/x"), &[AUTH]).await;
        assert_eq!(reply.status, 502, "{name}");
        let body = String::from_utf8(reply.body).unwrap();
        assert!(
            body.starts_with("keyp: ") && !body.contains("sk-"),
            "{body}"
        );
    }
}

#[tokio::test]
async fn dropping_the_serve_future_closes_everything() {
    let proxy = Proxy::bind(0, TOKEN.into(), Arc::new(HashMap::new()))
        .await
        .unwrap();
    let addr = proxy.addr();
    let server = tokio::spawn(proxy.serve());

    let mut stream = TcpStream::connect(addr).await.unwrap();
    let keep_alive = format!("GET /x HTTP/1.1\r\nHost: {addr}\r\n\r\n");
    stream.write_all(keep_alive.as_bytes()).await.unwrap();
    let mut received = String::new();
    read_until(&mut stream, &mut received, "proxy token\n").await;

    server.abort();
    // The connection may end with a clean close or a reset, but it must end.
    let mut rest = Vec::new();
    let _ = timeout(PATIENCE, stream.read_to_end(&mut rest))
        .await
        .unwrap();
    assert!(TcpStream::connect(addr).await.is_err());
}

#[tokio::test]
async fn an_empty_token_is_refused() {
    let proxy = Proxy::bind(0, String::new(), Arc::new(HashMap::new())).await;
    assert!(proxy.is_err());
}
