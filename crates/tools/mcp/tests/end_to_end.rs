//! The binary against a scripted automation socket: what an MCP host sees.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};

type Requests = Arc<Mutex<Vec<Value>>>;
type Answer = Result<Value, (&'static str, &'static str)>;

/// Serve `path` with `answer(method, params, how often it was asked)`.
fn fake_shell(
    path: &Path,
    answer: impl Fn(&str, &Value, usize) -> Answer + Send + Sync + 'static,
) -> Requests {
    let listener = UnixListener::bind(path).unwrap();
    let requests = Requests::default();
    let seen = requests.clone();
    let answer = Arc::new(answer);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let (mut stream, seen, answer) = (stream.unwrap(), seen.clone(), answer.clone());
            std::thread::spawn(move || {
                for line in BufReader::new(stream.try_clone().unwrap()).lines() {
                    let Ok(line) = line else { return };
                    let request: Value = serde_json::from_str(&line).unwrap();
                    let method = request["method"].as_str().unwrap().to_string();
                    let count = {
                        let mut seen = seen.lock().unwrap();
                        let count = seen.iter().filter(|one| one["method"] == method).count();
                        seen.push(request.clone());
                        count
                    };
                    let mut reply = json!({ "jsonrpc": "2.0", "id": request["id"] });
                    match answer(&method, &request["params"], count) {
                        Ok(result) => reply["result"] = result,
                        Err((kind, message)) => {
                            reply["error"] = json!({ "code": -32000, "message": message, "data": { "kind": kind } });
                        }
                    }
                    let notice =
                        json!({ "jsonrpc": "2.0", "method": "automation.event", "params": {} });
                    if writeln!(stream, "{notice}\n{reply}").is_err() {
                        return;
                    }
                }
            });
        }
    });
    requests
}

fn hello(granted: &[&str], status: &str) -> Value {
    json!({
        "protocol": "1.0", "client": "tester", "status": status, "granted": granted,
        "consent": { "waiting": status == "pending", "prompt": true, "command": "mesh-shell automation grant tester" },
    })
}

struct Host {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    id: u64,
}

impl Host {
    fn start(dir: &Path, extra: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_mesh-mcp"))
            .args(["--client-name", "tester", "--socket"])
            .arg(dir.join("automation.sock"))
            .args(extra)
            .env("MESH_AUTOMATION_TOKEN_DIR", dir.join("tokens"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        Self {
            input: child.stdin.take().unwrap(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
            id: 0,
        }
    }

    fn initialized(dir: &Path, extra: &[&str]) -> Self {
        let mut host = Self::start(dir, extra);
        let answer = host.request(
            "initialize",
            json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } }),
        );
        assert_eq!(answer["result"]["protocolVersion"], "2025-06-18");
        writeln!(
            host.input,
            "{}",
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
        )
        .unwrap();
        host
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let request =
            json!({ "jsonrpc": "2.0", "id": self.id, "method": method, "params": params });
        writeln!(self.input, "{request}").unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        let answer: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(answer["id"], self.id, "{answer}");
        answer
    }

    fn call(&mut self, tool: &str, arguments: Value) -> Value {
        self.request(
            "tools/call",
            json!({ "name": tool, "arguments": arguments }),
        )["result"]
            .take()
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn text(result: &Value) -> &str {
    result["content"][0]["text"].as_str().unwrap()
}

#[test]
fn the_first_call_waits_for_consent_and_keeps_the_token() {
    let dir = tempfile::tempdir().unwrap();
    let requests = fake_shell(
        &dir.path().join("automation.sock"),
        |method, params, count| {
            Ok(match method {
                "automation.hello" if params["token"] == "secret" => {
                    hello(&["automation.read", "automation.act"], "granted")
                }
                "automation.hello" if count == 0 => hello(&[], "pending"),
                "automation.hello" => {
                    let mut answer = hello(&["automation.read", "automation.act"], "granted");
                    answer["token"] = "secret".into();
                    answer
                }
                _ => {
                    json!({ "truncated": false, "surfaces": [{ "surface": "@mesh/bar", "children": [
                { "role": "button", "name": "Mute", "actions": ["click"], "node_ref": "@mesh/bar::root/0" }
            ] }] })
                }
            })
        },
    );
    let mut host = Host::initialized(dir.path(), &[]);
    assert!(requests.lock().unwrap().is_empty(), "connects on first use");
    let result = host.call("mesh_tree", json!({}));
    assert_eq!(
        text(&result),
        "surface @mesh/bar\n  - button \"Mute\" (click) ref=@mesh/bar::root/0\n"
    );
    assert_eq!(result["isError"], false);

    use std::os::unix::fs::PermissionsExt;
    let stored = dir.path().join("tokens/tester.token");
    assert_eq!(std::fs::read_to_string(&stored).unwrap().trim(), "secret");
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&stored), 0o600);
    assert_eq!(mode(stored.parent().unwrap()), 0o700);

    drop(host);
    let mut again = Host::initialized(dir.path(), &[]);
    assert_eq!(again.call("mesh_tree", json!({}))["isError"], false);
}

#[test]
fn a_denied_client_is_told_who_can_change_it() {
    let dir = tempfile::tempdir().unwrap();
    fake_shell(&dir.path().join("automation.sock"), |_, _, _| {
        Ok(hello(&[], "denied"))
    });
    let mut host = Host::initialized(dir.path(), &[]);
    let result = host.call("mesh_surfaces", json!({}));
    assert_eq!(result["isError"], true);
    assert_eq!(result["structuredContent"]["error"], "no_grant");
    assert!(
        text(&result).contains("mesh-shell automation grant tester"),
        "{result}"
    );
}

#[test]
fn a_shell_that_is_not_running_is_named_as_the_reason() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = Host::initialized(dir.path(), &[]);
    let result = host.call("mesh_tree", json!({}));
    assert_eq!(result["isError"], true);
    assert!(text(&result).contains("not running"), "{result}");
}

#[test]
fn a_stale_reference_comes_with_the_way_out() {
    let dir = tempfile::tempdir().unwrap();
    fake_shell(
        &dir.path().join("automation.sock"),
        |method, _, _| match method {
            "automation.hello" => Ok(hello(&["automation.read", "automation.act"], "granted")),
            _ => Err(("stale_node", "gone.")),
        },
    );
    let mut host = Host::initialized(dir.path(), &[]);
    let result = host.call("mesh_click", json!({ "node_ref": "x::y" }));
    assert_eq!(result["isError"], true);
    assert!(text(&result).contains("Re-run mesh_tree"), "{result}");
}

#[test]
fn read_only_neither_offers_nor_asks_for_control() {
    let dir = tempfile::tempdir().unwrap();
    let requests = fake_shell(
        &dir.path().join("automation.sock"),
        |method, _, _| match method {
            "automation.hello" => Ok(hello(&["automation.read"], "granted")),
            _ => Ok(json!({ "surfaces": [] })),
        },
    );
    let mut host = Host::initialized(dir.path(), &["--read-only"]);
    let tools = host.request("tools/list", json!({}));
    assert!(!tools.to_string().contains("mesh_click"));
    let refused = host.request(
        "tools/call",
        json!({ "name": "mesh_click", "arguments": {} }),
    );
    assert_eq!(refused["error"]["code"], -32602);
    host.call("mesh_surfaces", json!({}));
    let asked = requests.lock().unwrap()[0]["params"]["scopes"].clone();
    assert_eq!(asked, json!(["automation.read"]));
}

#[test]
fn stateless_requests_need_no_handshake() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = Host::start(dir.path(), &[]);
    let meta = |version: &str| {
        json!({ "_meta": {
            "io.modelcontextprotocol/protocolVersion": version,
            "io.modelcontextprotocol/clientCapabilities": {},
        } })
    };
    let discovered = host.request("server/discover", meta("2026-07-28"));
    assert_eq!(
        discovered["result"]["supportedVersions"],
        json!(["2026-07-28"])
    );
    let listed = host.request("tools/list", meta("2026-07-28"));
    assert_eq!(listed["result"]["resultType"], "complete");
    assert!(listed["result"]["ttlMs"].is_u64());
    let future = host.request("tools/list", meta("2030-01-01"));
    assert_eq!(future["error"]["code"], -32022);
    assert_eq!(
        host.request("tools/list", json!({}))["error"]["code"],
        -32602
    );
}

#[test]
fn malformed_input_is_answered_and_survived() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = Host::start(dir.path(), &[]);
    writeln!(host.input, "{{not json").unwrap();
    let mut line = String::new();
    host.output.read_line(&mut line).unwrap();
    assert!(line.contains("-32700"), "{line}");
    assert!(host.request("no/such", json!({})).get("error").is_some());
}
