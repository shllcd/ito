use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use uuid::Uuid;

use crate::cap::{CapId, CapTable, Capability};

pub type Meta = BTreeMap<String, String>;

#[derive(Clone)]
pub struct Cx {
    request_id: Uuid,
    service: String,
    method: String,
    is_idempotent: bool,
    deadline: Option<Instant>,
    meta: Meta,
    caps: CapTable,
}

impl std::fmt::Debug for Cx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cx")
            .field("request_id", &self.request_id)
            .field("service", &self.service)
            .field("method", &self.method)
            .field("is_idempotent", &self.is_idempotent)
            .field("deadline", &self.deadline)
            .field("meta", &self.meta)
            .finish()
    }
}

impl Default for Cx {
    fn default() -> Self {
        Self::new()
    }
}

impl Cx {
    #[must_use]
    pub fn new() -> Self {
        Self {
            request_id: Uuid::now_v7(),
            service: String::new(),
            method: String::new(),
            is_idempotent: false,
            deadline: None,
            meta: BTreeMap::new(),
            caps: CapTable::new(),
        }
    }

    #[must_use]
    pub fn with_request_id(mut self, request_id: Uuid) -> Self {
        self.request_id = request_id;
        self
    }

    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.deadline = Instant::now().checked_add(timeout);
        self
    }

    #[must_use]
    pub fn with_caps(mut self, caps: CapTable) -> Self {
        self.caps = caps;
        self
    }

    #[must_use]
    pub fn request_id(&self) -> Uuid {
        self.request_id
    }

    #[must_use]
    pub fn service(&self) -> &str {
        &self.service
    }

    #[must_use]
    pub fn method(&self) -> &str {
        &self.method
    }

    #[must_use]
    pub fn is_idempotent(&self) -> bool {
        self.is_idempotent
    }

    #[must_use]
    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    #[must_use]
    pub fn remaining(&self) -> Option<Duration> {
        self.deadline.map(|deadline| deadline.saturating_duration_since(Instant::now()))
    }

    #[must_use]
    pub fn meta(&self) -> &Meta {
        &self.meta
    }

    pub fn meta_mut(&mut self) -> &mut Meta {
        &mut self.meta
    }

    #[must_use]
    pub fn caps(&self) -> &CapTable {
        &self.caps
    }

    #[must_use]
    pub fn export_cap(&self, capability: Capability) -> CapId {
        self.caps.insert(capability)
    }

    pub fn set_target(&mut self, service: &str, method: &str, is_idempotent: bool) {
        self.service = service.to_owned();
        self.method = method.to_owned();
        self.is_idempotent = is_idempotent;
    }

    pub fn set_deadline(&mut self, deadline: Option<Instant>) {
        self.deadline = deadline;
    }

    #[must_use]
    pub fn child(&self) -> Self {
        Self {
            request_id: self.request_id,
            service: String::new(),
            method: String::new(),
            is_idempotent: false,
            deadline: self.deadline,
            meta: self.meta.clone(),
            caps: self.caps.clone(),
        }
    }
}
