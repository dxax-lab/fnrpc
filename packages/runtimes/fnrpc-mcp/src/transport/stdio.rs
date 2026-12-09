//! MCP over stdio: one JSON-RPC message per line (NDJSON).

use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::context::McpConnHandle;
use crate::pending::PendingRequests;
use crate::dispatch::McpServer;
use crate::wire::{JsonRpcMessage, RpcErrorBody, RpcResponse};

/// Serve MCP on stdin/stdout until EOF.
pub async fn serve_stdio<Ctx: Send + Sync + Clone + 'static>(
    server: Arc<McpServer<Ctx>>,
) -> Result<(), String> {
    let pending = Arc::new(PendingRequests::default());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<JsonRpcMessage>();
    // Writer task: pumps server-initiated notifications to stdout.
    let writer = tokio::spawn(async move {
        let mut out = tokio::io::stdout();
        while let Some(msg) = rx.recv().await {
            if let Ok(bytes) = serde_json::to_vec(&msg) {
                let _ = out.write_all(&bytes).await;
                let _ = out.write_all(b"\n").await;
                let _ = out.flush().await;
            }
        }
    });

    let conn = McpConnHandle::new(1, tx.clone(), pending.clone());
    let mut handlers = Vec::new();
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
        if line.trim().is_empty() {
            continue;
        }
        let msg: JsonRpcMessage = match serde_json::from_str(&line) {
            Ok(m) => m,
            Err(e) => {
                let resp = RpcResponse::err(
                    crate::wire::Id::Num(0),
                    RpcErrorBody::new(crate::wire::codes::PARSE_ERROR, e.to_string()),
                );
                let mut out = tokio::io::stdout();
                let _ = out
                    .write_all(serde_json::to_vec(&resp).unwrap().as_slice())
                    .await;
                let _ = out.write_all(b"\n").await;
                continue;
            }
        };
        // A response from the client resolves a pending server-initiated request.
        if let JsonRpcMessage::Response(resp) = msg {
            if !pending.resolve(resp) {
                // Unsolicited response — no matching outstanding request. Ignore.
            }
            continue;
        }
        let request = match msg {
            JsonRpcMessage::Request(r) => r,
            JsonRpcMessage::Response(_) => unreachable!(),
        };
        // Spawn request handling so the read loop stays available to route
        // client responses to server-initiated requests made by tool handlers.
        let server = Arc::clone(&server);
        let conn = conn.clone();
        let resp_tx = tx.clone();
        handlers.push(tokio::spawn(async move {
            if let Some(resp) = server.handle_message(request, conn, None).await {
                let _ = resp_tx.send(JsonRpcMessage::Response(resp));
            }
        }));
    }
    // Let in-flight handlers finish so their responses reach the writer.
    for h in handlers {
        let _ = h.await;
    }
    drop(conn);
    drop(tx);
    // Writer exits when all senders are dropped; no need to abort it.
    let _ = writer.await;
    Ok(())
}
