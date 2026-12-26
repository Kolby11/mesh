//! `mesh-mcp` translates the Model Context Protocol on stdio to the MESH
//! automation socket (docs/spec/12-mcp.md). It knows nothing about the shell:
//! what the socket does not offer, it cannot offer either.

pub mod ipc;
pub mod outline;
pub mod server;
pub mod token;
pub mod tools;
