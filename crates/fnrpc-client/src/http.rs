//! Minimal HTTP transport for PoC — std-only, no external deps.
//! Sends a request to a fnrpc server and returns the response body bytes.

use std::io::{Read, Write};
use std::net::TcpStream;

use crate::Transport;

/// A blocking HTTP transport (used inside a typed call via `spawn_blocking`
/// or directly in sync contexts). For the PoC we keep it simple.
pub struct HttpTransport {
    pub addr: String,
}

impl Default for HttpTransport {
    fn default() -> Self {
        Self {
            addr: "127.0.0.1:3000".to_string(),
        }
    }
}

impl HttpTransport {
    /// Send a raw HTTP request to a fnrpc path and return the response body.
    pub async fn send(
        &self,
        key: String,
        method: String,
        input: Vec<u8>,
    ) -> Result<Vec<u8>, String> {
        let mut stream = TcpStream::connect(&self.addr).map_err(|e| e.to_string())?;
        let (path, body, content_type) = if method == "GET" {
            let encoded = urlencode(&input);
            (format!("/{key}?input={encoded}"), Vec::new(), None)
        } else {
            (format!("/{key}"), input, Some("application/json"))
        };
        let mut req = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nAccept: application/json\r\n",
            self.addr
        );
        if let Some(ct) = content_type {
            req.push_str(&format!("Content-Type: {ct}\r\n"));
        }
        req.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
        stream
            .write_all(req.as_bytes())
            .map_err(|e| e.to_string())?;
        stream.write_all(&body).map_err(|e| e.to_string())?;

        let mut resp = Vec::new();
        stream.read_to_end(&mut resp).map_err(|e| e.to_string())?;
        let body_start = resp
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .map(|i| i + 4)
            .ok_or("no HTTP header terminator")?;
        Ok(resp[body_start..].to_vec())
    }
}

impl Transport for HttpTransport {
    async fn call<H>(&self, key: &str, input: Vec<u8>) -> Result<Vec<u8>, String>
    where
        H: fnrpc::handler::RpcFn<()>,
    {
        let method = if H::METHOD == "GET" { "GET" } else { "POST" };
        self.send(key.to_owned(), method.to_owned(), input).await
    }
}

fn urlencode(bytes: &[u8]) -> String {
    let mut out = String::new();
    for &b in bytes {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}
