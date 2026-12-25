//! Shared MADAR Rust components for the operational core and benchmarks.
//! Keep reference-only algorithms separate from operational modules.

pub mod faiss;
pub mod json;
pub mod fast_aq_snapshot;

pub mod chat;

pub mod model_registry;

pub mod model_supervisor;

pub mod model_settings;

pub mod conversation;

// CORE-KB-020: independent ingestion primitives; storage integration pending.
pub mod document;
pub mod chunking;
pub mod embedding;
