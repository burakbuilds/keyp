#![cfg(unix)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStdout, Command, ExitStatus, Output, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use tempfile::TempDir;

struct Home(TempDir);

impl Home {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn keyp(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_keyp"));
        command
            .args(args)
            .env("KEYP_HOME", self.0.path().join("vault"))
            .env("KEYP_PASSPHRASE", "test-passphrase")
            .env("NO_PROXY", "127.0.0.1,localhost");
        command
    }

    fn output(&self, args: &[&str]) -> Output {
        self.keyp(args).output().unwrap()
    }

    fn store(&self, args: &[&str], value: &str) {
        let mut command = self.keyp(args);
        command.arg("--stdin");
        let output = feed(command, value);
        assert!(output.status.success(), "{}", text(&output.stderr));
    }
}

fn feed(mut command: Command, input: &str) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

/// A mock API on loopback that records every request it receives.
struct Upstream {
    url: String,
    requests: Receiver<String>,
}

impl Upstream {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (sender, requests) = channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                sender.send(answer(stream.unwrap())).unwrap();
            }
        });
        Self { url, requests }
    }

    fn request(&self) -> String {
        self.requests.recv_timeout(Duration::from_secs(10)).unwrap()
    }
}

fn answer(stream: TcpStream) -> String {
    let mut reader = BufReader::new(stream);
    let mut request = String::new();
    let mut length = 0;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
        request.push_str(&line);
        if line == "\r\n" || line.is_empty() {
            break;
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    request.push_str(&String::from_utf8(body).unwrap());
    let status = if request.starts_with("GET /missing") {
        "404 Not Found"
    } else {
        "200 OK"
    };
    write!(
        reader.get_mut(),
        "HTTP/1.1 {status}\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
    )
    .unwrap();
    request
}

/// A running keyp that does not outlive a failing test.
struct Running(Child);

impl Running {
    fn start(mut command: Command) -> (Self, BufReader<ChildStdout>) {
        let mut child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        (Self(child), stdout)
    }

    fn signal(&self, signal: &str) {
        kill(signal, &self.0.id().to_string());
    }

    /// What a terminal does on Ctrl-C; keyp must have been started in its own process group.
    fn interrupt_group(&self) {
        kill("INT", &format!("-{}", self.0.id()));
    }

    fn wait(&mut self) -> ExitStatus {
        self.0.wait().unwrap()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn kill(signal: &str, target: &str) {
    let status = Command::new("kill")
        .args(["-s", signal, "--", target])
        .status()
        .unwrap();
    assert!(status.success());
}

fn line(reader: &mut impl BufRead) -> String {
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    line.trim_end().to_owned()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

fn assert_refused(output: Output, message: &str) {
    assert!(!output.status.success());
    assert_eq!(text(&output.stdout), "");
    let stderr = text(&output.stderr);
    assert!(stderr.contains(message), "{stderr}");
}

#[test]
fn real_keys_reach_the_command_and_the_passphrase_does_not() {
    let home = Home::new();
    home.store(&["add", "one"], "value-one");
    home.store(&["add", "two"], "value-two");
    home.store(&["add", "three"], "value-three");
    let env_file = home.0.path().join(".env");
    std::fs::write(
        &env_file,
        "PLAIN=hello\nRENAMED=keyp://three\nONE_API_KEY=overridden\n",
    )
    .unwrap();

    let script = r#"echo "$PLAIN $RENAMED $ONE_API_KEY $TWO_API_KEY ${THREE_API_KEY-unset} ${KEYP_PASSPHRASE-unset}""#;
    let output = home.output(&[
        "serve",
        "one,two",
        "--real-keys",
        "--env-file",
        env_file.to_str().unwrap(),
        "--",
        "sh",
        "-c",
        script,
    ]);

    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        "hello value-three value-one value-two unset unset\n"
    );
}

#[test]
fn serve_exits_with_the_status_of_the_command() {
    let home = Home::new();
    home.store(&["add", "one"], "value-one");
    for (script, code) in [("exit 7", 7), ("kill -TERM $$", 143)] {
        let output = home.output(&["serve", "one", "--real-keys", "--", "sh", "-c", script]);
        assert_eq!(output.status.code(), Some(code), "{script}");
    }
}

#[test]
fn serve_leaves_ctrl_c_to_the_command_and_forwards_sigterm() {
    let home = Home::new();
    home.store(&["add", "one"], "value-one");
    let script = r#"trap "echo interrupted" INT; trap "exit 42" TERM; echo ready
        i=0; while [ $i -lt 100 ]; do sleep 0.1; i=$((i+1)); done"#;
    let mut command = home.keyp(&["serve", "one", "--real-keys", "--", "sh", "-c", script]);
    command.process_group(0);
    let (mut keyp, mut stdout) = Running::start(command);
    assert_eq!(line(&mut stdout), "ready");

    keyp.interrupt_group();
    assert_eq!(line(&mut stdout), "interrupted");
    keyp.signal("TERM");

    assert_eq!(keyp.wait().code(), Some(42));
}

#[test]
fn serve_refuses_before_starting_the_command() {
    let home = Home::new();
    home.store(&["add", "one"], "value-one");
    home.store(&["add", "same", "--env", "ONE_API_KEY"], "value-same");
    for (flags, message) in [
        (&["nope", "--real-keys"][..], "no key named `nope`"),
        (&["one,same", "--real-keys"], "both set ONE_API_KEY"),
        (&["one"], "`one` has no API address"),
    ] {
        let mut args = vec!["serve"];
        args.extend(flags);
        args.extend(["--", "echo", "ran"]);
        assert_refused(home.output(&args), message);
    }
}

#[test]
fn serve_without_names_gives_the_command_every_key_with_an_address() {
    let home = Home::new();
    home.store(&["add", "one"], "value-one");
    home.store(
        &["add", "mock", "--url", "http://127.0.0.1:9"],
        "sk-mock-real",
    );

    let output = home.output(&["serve", "--", "env"]);

    assert!(output.status.success(), "{}", text(&output.stderr));
    let stdout = text(&output.stdout);
    assert!(stdout.contains("MOCK_API_KEY=keyp-"), "{stdout}");
    assert!(
        stdout.contains("MOCK_BASE_URL=http://127.0.0.1:"),
        "{stdout}"
    );
    assert!(!stdout.contains("ONE_API_KEY"), "{stdout}");
    assert!(!stdout.contains("sk-mock-real"), "{stdout}");
    assert!(text(&output.stderr).contains("skipping one"));
}

#[test]
fn serve_gives_the_command_a_token_and_local_urls() {
    let home = Home::new();
    let upstream = Upstream::start();
    let url = upstream.url.as_str();
    home.store(
        &["add", "mock", "--url", url, "--base-path", "/v1"],
        "sk-mock-real",
    );
    home.store(
        &["add", "other", "--url", url, "--header", "x-api-key"],
        "sk-other-real",
    );
    let env_file = home.0.path().join(".env");
    std::fs::write(
        &env_file,
        "RENAMED=keyp://other\nOTHER_BASE_URL=http://replaced.invalid\nno_proxy=corp.example\n",
    )
    .unwrap();

    let script = r#"
        curl -s --noproxy '*' -H "Authorization: Bearer $MOCK_API_KEY" "$MOCK_BASE_URL/hello"
        curl -s --noproxy '*' -H "x-api-key: $RENAMED" "$OTHER_BASE_URL/world"
        echo
        echo "$MOCK_API_KEY"
        echo "$RENAMED"
        env
    "#;
    let output = home.output(&[
        "serve",
        "mock",
        "--env-file",
        env_file.to_str().unwrap(),
        "--",
        "sh",
        "-c",
        script,
    ]);

    assert!(output.status.success(), "{}", text(&output.stderr));
    let first = upstream.request();
    assert!(first.starts_with("GET /v1/hello "), "{first}");
    assert!(
        first.contains("authorization: Bearer sk-mock-real"),
        "{first}"
    );
    let second = upstream.request();
    assert!(second.starts_with("GET /world "), "{second}");
    assert!(second.contains("x-api-key: sk-other-real"), "{second}");

    let stdout = text(&output.stdout);
    let mut lines = stdout.lines();
    assert_eq!(lines.next(), Some("okok"));
    let token = lines.next().unwrap();
    assert!(token.starts_with("keyp-"), "{token}");
    assert_eq!(lines.next(), Some(token));
    assert!(!stdout.contains("-real"), "{stdout}");
    for var in ["NO_PROXY", "no_proxy"] {
        let expected = format!("{var}=corp.example,127.0.0.1,localhost\n");
        assert!(stdout.contains(&expected), "{stdout}");
    }
}

#[test]
fn run_adds_the_key_and_curl_only_sees_the_token() {
    let home = Home::new();
    let upstream = Upstream::start();
    home.store(&["add", "mock", "--url", &upstream.url], "sk-mock-real");

    let url = format!("{}/v1/models?x=1", upstream.url);
    let command = home.keyp(&[
        "run",
        "curl",
        &url,
        "-s",
        "-v",
        "-H",
        "x-extra: 1",
        "-d",
        "@-",
    ]);
    let output = feed(command, r#"{"a":1}"#);

    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), "ok");
    let request = upstream.request();
    assert!(request.starts_with("POST /v1/models?x=1 "), "{request}");
    assert!(
        request.contains("authorization: Bearer sk-mock-real"),
        "{request}"
    );
    assert!(request.contains("x-extra: 1"), "{request}");
    assert!(request.ends_with(r#"{"a":1}"#), "{request}");
    assert!(!request.contains("keyp-"), "{request}");
    let stderr = text(&output.stderr);
    assert!(stderr.contains("Bearer keyp-"), "{stderr}");
    assert!(!stderr.contains("sk-mock-real"), "{stderr}");
}

#[test]
fn run_keeps_every_secret_out_of_arguments_and_environment() {
    let home = Home::new();
    home.store(
        &["add", "mock", "--url", "http://127.0.0.1:9"],
        "sk-mock-real",
    );
    let fake = home.0.path().join("curl");
    // Stands in for curl: shows what it was given, then the header file behind `-H @file`.
    let script = r#"#!/bin/sh
printf '%s\n' "$@"
env
echo ----
ls -l "${5#@}"
cat "${5#@}"
"#;
    std::fs::write(&fake, script).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        home.0.path().display(),
        std::env::var("PATH").unwrap()
    );

    let output = home
        .keyp(&["run", "curl", "http://127.0.0.1:9/x"])
        .env("PATH", path)
        .output()
        .unwrap();

    let stdout = text(&output.stdout);
    let (given, file) = stdout.split_once("----\n").unwrap();
    assert!(
        given.starts_with("--noproxy\n127.0.0.1\n-sS\n-H\n@"),
        "{given}"
    );
    let (mode, header) = file.split_once('\n').unwrap();
    assert!(mode.starts_with("-rw-------"), "{mode}");
    let token = header
        .trim_end()
        .strip_prefix("authorization: Bearer ")
        .unwrap();
    assert!(token.starts_with("keyp-"), "{header}");
    for secret in [token, "sk-mock-real", "test-passphrase"] {
        assert!(!given.contains(secret), "{given}");
    }
    let header_file = given.lines().nth(4).unwrap().trim_start_matches('@');
    assert!(!Path::new(header_file).exists(), "{header_file}");
}

#[test]
fn run_only_sends_a_key_under_its_own_address() {
    let home = Home::new();
    let upstream = Upstream::start();
    let base = format!("{}/api", upstream.url);
    home.store(
        &["add", "mock", "--url", &base, "--header", "x-api-key"],
        "sk-mock-real",
    );

    for url in [
        format!("{}/other", upstream.url),
        format!("{base}x"),
        format!("{base}/../other"),
        "http://127.0.0.1:1/api".to_owned(),
        "https://example.com/api".to_owned(),
    ] {
        assert_refused(home.output(&["run", &url]), "no saved key for");
        assert_refused(
            home.output(&["run", "--key", "mock", &url]),
            "can only be sent to",
        );
    }
    assert_refused(
        home.output(&["run", "node", "app.js"]),
        "keyp serve -- node",
    );
    assert_refused(
        home.output(&["run", "mock", "--", "node", "app.js"]),
        "keyp serve -- node",
    );
    assert_refused(home.output(&["run", "curl", "api/models"]), "full URL");

    for (url, path) in [
        (format!("{base}/models?q=1"), "/api/models?q=1"),
        (base.clone(), "/api"),
    ] {
        let output = home.output(&["run", "curl", &url]);
        assert!(output.status.success(), "{}", text(&output.stderr));
        let request = upstream.request();
        assert!(request.starts_with(&format!("GET {path} ")), "{request}");
        assert!(request.contains("x-api-key: sk-mock-real"), "{request}");
    }
    assert!(upstream.requests.try_recv().is_err());
}

#[test]
fn run_asks_which_key_when_two_share_an_address() {
    let home = Home::new();
    let upstream = Upstream::start();
    home.store(&["add", "work", "--url", &upstream.url], "sk-work");
    home.store(&["add", "home", "--url", &upstream.url], "sk-home");
    let url = format!("{}/x", upstream.url);

    assert_refused(home.output(&["run", &url]), "choose with --key");
    let output = home.output(&["run", "--key", "work", "curl", &url]);

    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(upstream.request().contains("Bearer sk-work"));
}

#[test]
fn run_exits_with_the_status_of_curl() {
    let home = Home::new();
    let upstream = Upstream::start();
    home.store(&["add", "mock", "--url", &upstream.url], "sk-mock-real");
    let url = format!("{}/missing", upstream.url);

    let output = home.output(&["run", "curl", "-f", &url]);

    assert_eq!(output.status.code(), Some(22));
}

#[test]
fn serve_prints_the_same_variables_every_time() {
    let home = Home::new();
    home.store(
        &[
            "add",
            "mock",
            "--url",
            "http://127.0.0.1:9",
            "--base-path",
            "/v1",
        ],
        "sk-mock-real",
    );
    home.store(&["add", "bare"], "value-bare");

    let print = || {
        let output = home.output(&["serve", "--print-env", "--port", "4321"]);
        assert!(output.status.success(), "{}", text(&output.stderr));
        text(&output.stdout)
    };
    let first = print();
    let token = first.lines().nth(1).unwrap();
    assert!(token.starts_with("MOCK_API_KEY=keyp-"), "{first}");
    assert_eq!(
        first,
        format!("MOCK_BASE_URL=http://127.0.0.1:4321/mock/v1\n{token}\n")
    );
    assert_eq!(print(), first);

    assert_refused(
        home.output(&["serve", "bare", "--print-env"]),
        "`bare` has no API address",
    );
}

/// Reads the two variables `serve` prints for a key: the proxy address and the token.
fn served(stdout: &mut impl BufRead, name: &str) -> (String, String) {
    let url = line(stdout);
    let address = url
        .split_once("=http://")
        .and_then(|(_, rest)| rest.strip_suffix(&format!("/{name}")))
        .unwrap()
        .to_owned();
    let token = line(stdout).split_once('=').unwrap().1.to_owned();
    (address, token)
}

fn get(address: &str, path: &str, token: &str) -> String {
    let mut stream = TcpStream::connect(address).unwrap();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

#[test]
fn serve_follows_the_vault_and_stops_on_sigterm() {
    let home = Home::new();
    let upstream = Upstream::start();
    home.store(&["add", "mock", "--url", &upstream.url], "sk-first");
    let (mut keyp, mut stdout) = Running::start(home.keyp(&["serve", "--port", "0"]));
    let (address, token) = served(&mut stdout, "mock");

    assert!(get(&address, "/mock/a", &token).ends_with("ok"));
    assert!(upstream.request().contains("Bearer sk-first"));

    home.store(&["edit", "mock"], "sk-second");
    assert!(get(&address, "/mock/b", &token).ends_with("ok"));
    assert!(upstream.request().contains("Bearer sk-second"));

    home.store(&["add", "later", "--url", &upstream.url], "sk-later");
    assert!(get(&address, "/later/c", &token).ends_with("ok"));
    assert!(upstream.request().contains("Bearer sk-later"));

    keyp.signal("TERM");
    assert!(keyp.wait().success());
}

#[test]
fn serve_with_names_serves_only_those_and_stops_on_ctrl_c() {
    let home = Home::new();
    let upstream = Upstream::start();
    home.store(&["add", "mock", "--url", &upstream.url], "sk-mock-real");
    home.store(&["add", "other", "--url", &upstream.url], "sk-other-real");
    let (mut keyp, mut stdout) = Running::start(home.keyp(&["serve", "mock", "--port", "0"]));
    let (address, token) = served(&mut stdout, "mock");

    let response = get(&address, "/other/a", &token);
    assert!(response.starts_with("HTTP/1.1 404"), "{response}");
    assert!(upstream.requests.try_recv().is_err());

    keyp.signal("INT");
    assert!(keyp.wait().success());
    assert_eq!(line(&mut stdout), "");
}
