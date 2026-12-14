use percent_encoding::percent_decode;
use reqwest::Url;

const MAX_ENCODING_DEPTH: usize = 4;

/// Splits `/<name>/<rest>`, or `None` when an upstream could read the path as leaving the base URL.
pub(crate) fn split(path: &str) -> Option<(&str, Option<&str>)> {
    let path = path.strip_prefix('/')?;
    if path.contains('\\') || !path.split('/').all(is_safe_segment) {
        return None;
    }
    let (name, rest) = match path.split_once('/') {
        Some((name, rest)) => (name, Some(rest)),
        None => (path, None),
    };
    if name.contains('@') || (name.is_empty() && rest.is_some()) {
        return None;
    }
    // A rest that begins like a network path or like userinfo is an attempt to change the host.
    if let Some(rest) = rest
        && matches!(decode(rest)?.first(), Some(b'/' | b'\\' | b'@'))
    {
        return None;
    }
    Some((name, rest))
}

/// Only the path and query of `base` change, so the scheme, host and port cannot.
pub(crate) fn join(mut base: Url, rest: Option<&str>, query: Option<&str>) -> Url {
    if let Some(rest) = rest {
        let path = format!("{}/{rest}", base.path().trim_end_matches('/'));
        base.set_path(&path);
    }
    base.set_query(query);
    base
}

#[derive(Debug, PartialEq)]
pub(crate) enum Location {
    Keep,
    Replace(String),
    Withhold,
}

/// What to do with a `Location` answering the request for `sent`. A client that follows it
/// must stay on the same key: `ours` are the authorities that lead back into the proxy.
pub(crate) fn relocate(
    location: &str,
    sent: &Url,
    base: &Url,
    name: &str,
    ours: &[String],
) -> Location {
    let Ok(target) = sent.join(location) else {
        return Location::Keep;
    };
    if target.origin() != base.origin() {
        let authority = target
            .host_str()
            .zip(target.port_or_known_default())
            .map(|(host, port)| format!("{host}:{port}"));
        return match authority {
            Some(authority) if ours.contains(&authority) => Location::Withhold,
            _ => Location::Keep,
        };
    }
    let below = target
        .path()
        .strip_prefix(base.path().trim_end_matches('/'))
        .filter(|rest| rest.is_empty() || rest.starts_with('/'));
    let Some(rest) = below else {
        // Left relative, it would resolve against the proxy and could name another key.
        return if location.starts_with("https://") || location.starts_with("http://") {
            Location::Keep
        } else {
            Location::Replace(target.into())
        };
    };
    let mut moved = format!("/{name}{rest}");
    for (separator, part) in [('?', target.query()), ('#', target.fragment())] {
        if let Some(part) = part {
            moved.push(separator);
            moved.push_str(part);
        }
    }
    Location::Replace(moved)
}

fn is_safe_segment(segment: &str) -> bool {
    decode(segment).is_some_and(|decoded| {
        !decoded.iter().any(u8::is_ascii_control)
            && decoded
                .split(|&byte| byte == b'/' || byte == b'\\')
                .all(|piece| {
                    // Some servers drop `;params` and blanks before they resolve dot segments.
                    let piece = piece.split(|&byte| byte == b';').next().unwrap_or_default();
                    !matches!(piece.trim_ascii(), b"." | b"..")
                })
    })
}

/// Decodes until nothing changes, so that an upstream which decodes twice sees nothing new.
fn decode(text: &str) -> Option<Vec<u8>> {
    let mut bytes = text.as_bytes().to_vec();
    for _ in 0..MAX_ENCODING_DEPTH {
        let next: Vec<u8> = percent_decode(&bytes).collect();
        if next == bytes {
            return Some(bytes);
        }
        bytes = next;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_are_refused() {
        for path in [
            "",
            "*",
            "//evil.com",
            "//evil.com/x",
            "/openai//evil.com",
            "/openai/%2fevil.com",
            "/openai/%2F%2Fevil.com",
            "/openai/%252f%252fevil.com",
            "/openai/%5cevil.com",
            "/openai@evil.com",
            "/openai%40evil.com/..",
            "/openai/@evil.com",
            "/openai/%40evil.com",
            "/..",
            "/../openai",
            "/openai/..",
            "/openai/.",
            "/openai/../admin",
            "/openai/v1/../../admin",
            "/openai/v1/..",
            "/openai/%2e%2e/admin",
            "/openai/%2E%2E/admin",
            "/openai/.%2e/admin",
            "/openai/%2e./admin",
            "/openai/%252e%252e/admin",
            "/openai/%25252e%25252e/admin",
            "/openai/%2525252525252e/admin",
            "/openai/..%2fadmin",
            "/openai/a%2F..%2Fadmin",
            "/openai/v1%2f%2e%2e",
            "/openai/..%5cadmin",
            "/openai/..\\admin",
            "/openai/\\evil.com",
            "/openai/..;/admin",
            "/openai/..%3bx/admin",
            "/openai/..%20/admin",
            "/openai/..%00/admin",
            "/openai/%0d%0aHost:%20evil.com",
        ] {
            assert_eq!(split(path), None, "{path}");
        }
    }

    #[test]
    fn ordinary_paths_are_split() {
        assert_eq!(split("/openai"), Some(("openai", None)));
        assert_eq!(split("/openai/"), Some(("openai", Some(""))));
        for rest in [
            "v1/chat/completions",
            "v1//models",
            "v1/models/...",
            "v1/files/a%2Fb",
            "v1/models/claude@20240620:rawPredict",
            "v1/names/caf%C3%A9%20au%20lait",
            "v1/100%25",
        ] {
            let path = format!("/openai/{rest}");
            assert_eq!(split(&path), Some(("openai", Some(rest))), "{path}");
        }
    }

    #[test]
    fn redirects_stay_on_the_same_key() {
        let base: Url = "https://api.example.com/api/".parse().unwrap();
        let sent: Url = "https://api.example.com/api/v1/x?y".parse().unwrap();
        let ours = ["127.0.0.1:5000".to_owned(), "localhost:5000".to_owned()];
        let relocated = |location| relocate(location, &sent, &base, "one", &ours);

        for (location, expected) in [
            (
                "/api/files/1?sig=a%2Fb&c#part",
                "/one/files/1?sig=a%2Fb&c#part",
            ),
            ("https://api.example.com/api/a", "/one/a"),
            ("https://API.example.com:443/api/a", "/one/a"),
            ("//api.example.com/api/a", "/one/a"),
            ("next", "/one/v1/next"),
            ("?page=2", "/one/v1/x?page=2"),
            ("../v2", "/one/v2"),
            ("/api", "/one"),
            ("/api/", "/one/"),
        ] {
            assert_eq!(
                relocated(location),
                Location::Replace(expected.into()),
                "{location}"
            );
        }
        // Same origin but outside the base path: it goes where the upstream meant, not to a key.
        for (location, meant) in [
            ("/other/x", "other/x"),
            ("/apix", "apix"),
            ("../../other/x", "other/x"),
            ("/api/%2e%2e/other", "other"),
            ("\\other", "other"),
        ] {
            let expected = format!("https://api.example.com/{meant}");
            assert_eq!(
                relocated(location),
                Location::Replace(expected),
                "{location}"
            );
        }
        for location in [
            "https://api.example.com/other",
            "https://elsewhere.example/api/x",
            "//elsewhere.example/api/x",
            "http://api.example.com/api/x",
            "https://api.example.com:8443/api/x",
            "https://api.example.com.elsewhere.example/api/x",
            "https://api.example.com@elsewhere.example/api/x",
            "http://127.0.0.1:5001/one/x",
            "custom-app://callback",
        ] {
            assert_eq!(relocated(location), Location::Keep, "{location}");
        }
        for location in [
            "http://127.0.0.1:5000/two/x",
            "http://localhost:5000/two/x",
            "http://LOCALHOST:5000/two",
            "http://127.1:5000/two",
            "//127.0.0.1:5000/two",
            "http://someone@127.0.0.1:5000/two",
        ] {
            assert_eq!(relocated(location), Location::Withhold, "{location}");
        }

        let root: Url = "https://api.example.com".parse().unwrap();
        for (location, expected) in [("/", "/one/"), ("/two/x", "/one/two/x")] {
            assert_eq!(
                relocate(location, &root, &root, "one", &ours),
                Location::Replace(expected.into())
            );
        }
    }

    #[test]
    fn the_base_url_keeps_its_origin_and_prefix() {
        let joined = |base: &str, rest, query| join(base.parse().unwrap(), rest, query).to_string();
        let host = "https://api.example.com";
        assert_eq!(joined(host, None, None), format!("{host}/"));
        assert_eq!(joined(host, Some("v1/a"), None), format!("{host}/v1/a"));
        for base in [format!("{host}/api"), format!("{host}/api/")] {
            assert_eq!(joined(&base, Some(""), None), format!("{host}/api/"));
            assert_eq!(
                joined(&base, Some("a%2Fb"), Some("q=%2F..&x&y=a+b")),
                format!("{host}/api/a%2Fb?q=%2F..&x&y=a+b")
            );
            assert_eq!(
                joined(&base, Some("http://evil.com:81/x"), None),
                format!("{host}/api/http://evil.com:81/x")
            );
        }
    }
}
