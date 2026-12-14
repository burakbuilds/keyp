use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{Either, Full};
use hyper::body::{Body as _, Incoming};
use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
use hyper::{Method, Request, Response, StatusCode};
use keyp_core::{Auth, Zeroizing};
use reqwest::{Client, ClientBuilder, Url, redirect};
use subtle::ConstantTimeEq;

use crate::{Route, Routes, path};

pub(crate) type Body = Either<Full<Bytes>, reqwest::Body>;

type Refusal = (StatusCode, &'static str);

const HOP_BY_HOP: [&str; 9] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

pub(crate) struct Forwarder {
    hosts: [String; 2],
    token: Zeroizing<String>,
    routes: Arc<dyn Routes>,
    https: Client,
    http: Client,
}

impl Forwarder {
    pub(crate) fn new(
        addr: SocketAddr,
        token: String,
        routes: Arc<dyn Routes>,
    ) -> reqwest::Result<Self> {
        Ok(Self {
            hosts: [addr.to_string(), format!("localhost:{}", addr.port())],
            token: Zeroizing::new(token),
            routes,
            https: client().build()?,
            // Plain http targets are loopback only; a system proxy would get the key in clear.
            http: client().no_proxy().build()?,
        })
    }

    pub(crate) async fn handle(&self, request: Request<Incoming>) -> Response<Body> {
        self.forward(request)
            .await
            .unwrap_or_else(|(status, message)| {
                let body = Full::new(Bytes::from(format!("keyp: {message}\n")));
                let mut response = Response::new(Either::Left(body));
                *response.status_mut() = status;
                response.headers_mut().insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("text/plain; charset=utf-8"),
                );
                response
            })
    }

    async fn forward(&self, request: Request<Incoming>) -> Result<Response<Body>, Refusal> {
        let (parts, body) = request.into_parts();
        let mut headers = parts.headers;

        if !self.is_addressed_to_us(&headers) {
            return Err((StatusCode::FORBIDDEN, "unexpected Host header"));
        }
        // TRACE makes the upstream echo the request, real key included.
        let method = parts.method;
        if method == Method::CONNECT
            || ["TRACE", "TRACK"]
                .iter()
                .any(|echo| method.as_str().eq_ignore_ascii_case(echo))
        {
            return Err((StatusCode::METHOD_NOT_ALLOWED, "method not allowed"));
        }
        if parts.uri.scheme().is_some() || parts.uri.authority().is_some() {
            return Err((StatusCode::BAD_REQUEST, "invalid request path"));
        }

        const UNAUTHORIZED: Refusal = (StatusCode::UNAUTHORIZED, "missing or wrong proxy token");
        let bearer = headers
            .get_all(header::AUTHORIZATION)
            .iter()
            .any(|value| self.is_bearer_token(value));
        // Requests without the token never reach the routes, so they learn nothing about them.
        if !bearer
            && !headers
                .values()
                .any(|value| self.is_token(value.as_bytes()))
        {
            return Err(UNAUTHORIZED);
        }

        let (name, rest) =
            path::split(parts.uri.path()).ok_or((StatusCode::BAD_REQUEST, "invalid path"))?;
        let Some(Route { target, value }) = self.routes.route(name) else {
            return Err(if bearer {
                (StatusCode::NOT_FOUND, "unknown key name")
            } else {
                UNAUTHORIZED
            });
        };
        let own_header = match &target.auth {
            Auth::Bearer => false,
            Auth::Header(header) => headers
                .get_all(header.as_str())
                .iter()
                .any(|value| self.is_token(value.as_bytes())),
        };
        if !bearer && !own_header {
            return Err(UNAUTHORIZED);
        }

        const BAD_TARGET: Refusal = (StatusCode::BAD_GATEWAY, "this key has an invalid target");
        let base = target.url().map_err(|_| BAD_TARGET)?;
        let auth_header =
            HeaderName::from_bytes(target.auth.header().as_bytes()).map_err(|_| BAD_TARGET)?;
        let auth_value = Zeroizing::new(target.auth.value(value.expose()));
        let mut auth_value = HeaderValue::from_str(&auth_value).map_err(|_| {
            (
                StatusCode::BAD_GATEWAY,
                "this key cannot be sent in an HTTP header",
            )
        })?;
        auth_value.set_sensitive(true);

        strip_hop_by_hop(&mut headers);
        headers.remove(header::HOST);
        headers.remove(header::AUTHORIZATION);
        // Already answered by our own server.
        headers.remove(header::EXPECT);
        headers.insert(auth_header, auth_value);

        let client = match base.scheme() {
            "https" => &self.https,
            _ => &self.http,
        };
        let url = path::join(base.clone(), rest, parts.uri.query());
        let mut upstream = client.request(method, url).headers(headers);
        if !body.is_end_stream() {
            upstream = upstream.body(reqwest::Body::wrap(body));
        }
        let upstream = upstream
            .send()
            .await
            .map_err(|_| (StatusCode::BAD_GATEWAY, "could not reach the upstream"))?;
        let sent = upstream.url().clone();

        let (answer, body) = hyper::http::Response::from(upstream).into_parts();
        let mut response = Response::new(Either::Right(body));
        *response.status_mut() = answer.status;
        *response.headers_mut() = answer.headers;
        strip_hop_by_hop(response.headers_mut());
        self.relocate(response.headers_mut(), &sent, &base, name);
        Ok(response)
    }

    /// Redirects are never followed here; this keeps a client that follows them on the same key.
    fn relocate(&self, headers: &mut HeaderMap, sent: &Url, base: &Url, name: &str) {
        let locations: Vec<HeaderValue> = headers
            .get_all(header::LOCATION)
            .iter()
            .filter_map(|value| {
                let location = String::from_utf8_lossy(value.as_bytes());
                match path::relocate(&location, sent, base, name, &self.hosts) {
                    path::Location::Keep => Some(value.clone()),
                    path::Location::Replace(location) => HeaderValue::try_from(location).ok(),
                    path::Location::Withhold => None,
                }
            })
            .collect();
        headers.remove(header::LOCATION);
        for location in locations {
            headers.append(header::LOCATION, location);
        }
    }

    fn is_addressed_to_us(&self, headers: &HeaderMap) -> bool {
        let mut hosts = headers.get_all(header::HOST).iter();
        match (hosts.next(), hosts.next()) {
            (Some(host), None) => self
                .hosts
                .iter()
                .any(|ours| host.as_bytes().eq_ignore_ascii_case(ours.as_bytes())),
            _ => false,
        }
    }

    fn is_token(&self, candidate: &[u8]) -> bool {
        candidate.ct_eq(self.token.as_bytes()).into()
    }

    fn is_bearer_token(&self, value: &HeaderValue) -> bool {
        value
            .as_bytes()
            .split_at_checked("Bearer ".len())
            .is_some_and(|(scheme, token)| {
                scheme.eq_ignore_ascii_case(b"Bearer ") && self.is_token(token)
            })
    }
}

/// A client that relays bytes as they are: no redirects, no decompression, no total timeout.
fn client() -> ClientBuilder {
    Client::builder()
        .redirect(redirect::Policy::none())
        .referer(false)
        .no_gzip()
        .no_brotli()
        .no_zstd()
        .no_deflate()
        .connect_timeout(Duration::from_secs(30))
}

fn strip_hop_by_hop(headers: &mut HeaderMap) {
    let named: Vec<HeaderName> = headers
        .get_all(header::CONNECTION)
        .iter()
        .flat_map(|value| value.as_bytes().split(|&byte| byte == b','))
        .filter_map(|name| HeaderName::from_bytes(name.trim_ascii()).ok())
        .collect();
    for name in named {
        headers.remove(name);
    }
    for name in HOP_BY_HOP {
        headers.remove(name);
    }
}
