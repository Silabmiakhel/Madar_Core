//! Shared MADAR Rust components for the operational core and benchmarks.
//! Keep reference-only algorithms separate from operational modules.

pub mod faiss;
pub mod json;
pub mod fast_aq_snapshot;

pub mod chat;
pub mod operations;
pub mod output_validation;
pub mod resource_metrics;
pub mod benchmark_manager;
pub mod fast_aq_semantic;
pub mod fast_aq_index;
pub mod http;
pub use json::json_string;
mod fast_aq_exact;

pub mod model_registry;

pub mod model_supervisor;

pub mod model_settings;

pub mod conversation;

// CORE-KB-020: independent ingestion primitives; storage integration pending.
pub mod document;
pub mod chunking;
pub mod embedding;

// CORE-KB-021: restore original evolution contracts; integrate canonical KB dependency group.
pub(crate) mod model_evolution;
pub mod kernel;
pub mod core_learning;
pub mod retrieval;
pub mod mysql;
pub mod summary;
pub mod trace;
pub mod pipeline;

pub mod kb_ingestion;

pub mod kb_worker;

pub use mysql::book_graph;
