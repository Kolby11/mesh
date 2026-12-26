use mesh_mcp::ipc::{Client, default_socket_path};
use mesh_mcp::server::Server;
use mesh_mcp::token::valid_client_name;
use std::path::PathBuf;
use std::time::Duration;

const USAGE: &str = "\
mesh-mcp: Model Context Protocol server for the MESH desktop shell (stdio)

usage: mesh-mcp [--read-only] [--client-name <name>] [--socket <path>]

  --read-only           offer no tool that acts and never ask for that access
  --client-name <name>  the name the user grants access to (default: mesh-mcp);
                        give each agent its own
  --socket <path>       automation socket of the shell to talk to

An MCP host starts it; see docs/guides/mcp.md.";

/// A call returns before common MCP hosts give up on it, so the agent is told
/// that the user has to answer.
const CONSENT_WAIT: Duration = Duration::from_secs(20);

fn main() {
    let mut read_only = false;
    let mut name = "mesh-mcp".to_string();
    let mut socket = default_socket_path();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .unwrap_or_else(|| fail(&format!("{arg} needs a value")))
        };
        match arg.as_str() {
            "--read-only" => read_only = true,
            "--client-name" => name = value(),
            "--socket" => socket = PathBuf::from(value()),
            "--help" | "-h" => {
                println!("{USAGE}");
                return;
            }
            "--version" => {
                println!("mesh-mcp {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            other => fail(&format!("unknown argument {other}")),
        }
    }
    if !valid_client_name(&name) {
        fail(
            "a client name is 1 to 64 letters, digits, '.', '_' or '-', starting with a letter or digit",
        );
    }
    let client = Client::new(name, socket, read_only, CONSENT_WAIT);
    let served = Server::new(client).run(std::io::stdin().lock(), std::io::stdout().lock());
    if let Err(error) = served {
        eprintln!("mesh-mcp: {error}");
        std::process::exit(1);
    }
}

fn fail(message: &str) -> ! {
    eprintln!("mesh-mcp: {message}\n\n{USAGE}");
    std::process::exit(2);
}
