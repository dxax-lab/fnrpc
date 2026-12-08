//! MCP over stdio: one JSON-RPC message per line (NDJSON).

use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::context::McpConnHandle;
use crate::dispatch::McpServer;
use crate::wire::{JsonRpcMessage, RpcErrorBody, RpcRequest, RpcResponse};

/// Serve MCP on stdin/stdout until EOF.
pub async fn serve_stdio<Ctx: Send + Sync + Clone + 'static>(
    server: Arc<McpServer<Ctx>>,
) -> Result<(), String> {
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

    let conn = McpConnHandle::new(1, tx.clone());
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
        if line.trim().is_empty() {
            continue;
        }
        let request: RpcRequest = match serde_json::from_str(&line) {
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
        if let Some(resp) = server.handle_message(request, conn.clone(), None).await {
            let bytes = serde_json::to_vec(&resp).map_err(|e| e.to_string())?;
            let mut out = tokio::io::stdout();
            out.write_all(&bytes).await.map_err(|e| e.to_string())?;
            out.write_all(b"\n").await.map_err(|e| e.to_string())?;
            out.flush().await.map_err(|e| e.to_string())?;
        }
    }
    drop(conn);
    drop(tx);
    writer.abort();
    let _ = writer.await;
    Ok(())
}
