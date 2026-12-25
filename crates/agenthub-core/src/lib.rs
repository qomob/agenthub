//! AgentHub — local multi-agent capability manager.
//!
//! Phase 1 MVP: real agent detection, skill discovery, central library,
//! transactional distribution with snapshots and rollback.

pub mod adapters;
pub mod agent_health;
pub mod audit;
pub mod collab;
pub mod contract;
pub mod db;
pub mod deps;
pub mod engine;
pub mod impact;
pub mod error;
pub mod library;
pub mod mcp;
pub mod model;
pub mod money;
pub mod ops;
pub mod redact;
pub mod runtime;
pub mod scan;
pub mod service;
pub mod skill;
pub mod util;
pub mod optimizer;
pub mod validation;

pub use error::{Error, Result};
pub use service::{AgentHub, CoreConfig};
