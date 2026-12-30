//! R3AKT adapter for Fabric RDO (binding v2).
//!
//! Provides:
//! - [`codec`]: `r3akt-core` ontology IRIs, deterministic CBOR body validation, and typed relationship builders
//! - [`keys`]: dedicated `SQLite` persistence for Twin and per-object private keys
//! - [`node`]: [`RdoNode`] wrapping `OwnerService`, `RecordService`, `ReferenceService`, and `Outbox`
//! - [`snapshot`]: JSON contract for Dafrion Studio's multi-twin snapshot endpoint

pub mod codec;
pub mod error;
pub mod keys;
pub mod node;
pub mod snapshot;

pub use codec::{
    AssetStatus, EntityBody, ONTOLOGY_BASE, ROLE_ASSET, ROLE_MISSION_OR_ASSIGNMENT,
    ROLE_OWNED_ENTITY, ROLE_OWNER_ORGANIZATION, TYPE_ASSET, TYPE_ASSIGNED_ASSET, TYPE_MISSION,
    TYPE_ORGANIZATION, TYPE_OWNED_BY, assigned_asset_relationship, object_iri,
    owned_by_relationship, parse_object_iri, parse_twin_iri, twin_iri,
};
pub use error::{AdapterError, Result};
pub use keys::KeyStore;
pub use node::{ClosedFabricPolicy, EntityUpdate, RdoNode, RdoNodeConfig};
pub use snapshot::{
    ForeignTwinSnapshot, LocalTwinSnapshot, MultiTwinSnapshot, ObjectSnapshot, RelationshipSnapshot,
};
