//! Multi-twin snapshot JSON contract matching Dafrion Studio #415.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Top-level snapshot served on `GET /v1/rdo/snapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MultiTwinSnapshot {
    pub local_twin: LocalTwinSnapshot,
    pub foreign_twins: Vec<ForeignTwinSnapshot>,
    pub relationships: Vec<RelationshipSnapshot>,
}

/// The node's own Twin and its locally owned non-relationship objects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalTwinSnapshot {
    pub twin_id: String,
    pub label: String,
    pub objects: Vec<ObjectSnapshot>,
}

/// A discovered remote Twin and the replicas fetched from it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForeignTwinSnapshot {
    pub twin_id: String,
    pub label: String,
    pub online: bool,
    pub objects: Vec<ObjectSnapshot>,
}

/// A serialized RDO entity object (`Organization`, `Asset`, or `Mission`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectSnapshot {
    pub iri: String,
    pub type_iri: String,
    pub label: String,
    pub properties: BTreeMap<String, serde_json::Value>,
    pub withdrawn: bool,
}

/// A serialized RDO relationship (`OwnedBy`, `AssignedAsset`, etc.).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipSnapshot {
    pub iri: String,
    pub type_iri: String,
    pub source: String,
    pub destination: String,
    pub source_role: String,
    pub destination_role: String,
    /// `None` when the owner statement is missing or conflicting (unknown ownership).
    pub owner_twin: Option<String>,
    pub withdrawn: bool,
}
