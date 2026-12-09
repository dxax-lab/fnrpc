//! Process-local session store (no TTL/cleanup in M1).

use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Debug, Clone)]
pub struct Session {
    pub id: String,
    pub protocol_version: String,
    pub initialized: bool,
}

#[derive(Debug, Default)]
pub struct SessionStore {
    sessions: Mutex<HashMap<String, Session>>,
    counter: Mutex<u64>,
}

impl SessionStore {
    pub fn create(&self, protocol_version: String) -> Session {
        let mut n = self.counter.lock().unwrap();
        *n += 1;
        let session = Session {
            id: format!("mcp-session-{}", *n),
            protocol_version,
            initialized: false,
        };
        self.sessions
            .lock()
            .unwrap()
            .insert(session.id.clone(), session.clone());
        session
    }

    pub fn mark_initialized(&self, id: &str) {
        if let Some(s) = self.sessions.lock().unwrap().get_mut(id) {
            s.initialized = true;
        }
    }

    pub fn get(&self, id: &str) -> Option<Session> {
        self.sessions.lock().unwrap().get(id).cloned()
    }
}
