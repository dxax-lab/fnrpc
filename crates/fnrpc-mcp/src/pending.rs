//! Pending server-initiated requests awaiting a client response.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Mutex;

use tokio::sync::oneshot;

use crate::wire::{Id, RpcErrorBody, RpcResponse};

type Waiter = oneshot::Sender<Result<serde_json::Value, RpcErrorBody>>;

/// Tracks outstanding server→client requests by id.
///
/// Server-initiated ids are negative and monotonically decreasing, so they
/// cannot collide with client-assigned ids (which are positive or strings).
#[derive(Debug, Default)]
pub struct PendingRequests {
    next_id: AtomicI64,
    waiters: Mutex<HashMap<Id, Waiter>>,
}

impl PendingRequests {
    /// Allocate a fresh server-initiated request id and register its waiter.
    pub fn register(&self) -> (Id, oneshot::Receiver<Result<serde_json::Value, RpcErrorBody>>) {
        let n = self.next_id.fetch_sub(1, Ordering::Relaxed);
        // fetch_sub returns the old value, so negate it to get a negative id:
        // first call returns 0 -> -1, second -1 -> -2, ...
        let id = Id::Num(n - 1);
        let (tx, rx) = oneshot::channel();
        self.waiters.lock().unwrap().insert(id.clone(), tx);
        (id, rx)
    }

    /// Resolve a pending request from a client response. Returns `true` if
    /// the response matched an outstanding request.
    pub fn resolve(&self, resp: RpcResponse) -> bool {
        let waiter = self.waiters.lock().unwrap().remove(&resp.id);
        let tx = match waiter {
            Some(tx) => tx,
            None => return false,
        };
        let result = if let Some(err) = resp.error {
            Err(err)
        } else {
            Ok(resp.result.unwrap_or(serde_json::Value::Null))
        };
        let _ = tx.send(result); // receiver may have been dropped (timeout)
        true
    }

    /// Remove a waiter without resolving it (e.g. on send failure).
    pub fn cancel(&self, id: &Id) {
        self.waiters.lock().unwrap().remove(id);
    }

    pub fn len(&self) -> usize {
        self.waiters.lock().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
