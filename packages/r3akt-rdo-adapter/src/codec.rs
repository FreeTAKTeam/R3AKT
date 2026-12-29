//! Ontology IRI constants, identifier formatting, deterministic CBOR body
//! codec, and typed relationship builders for `r3akt-core`.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use rdo_core::cbor::{Fields, Value};
use rdo_core::{Destination, Relationship};
use serde::{Deserialize, Serialize};

use crate::error::{AdapterError, Result};

/// Base namespace IRI for the `r3akt-core` M2 ontology.
pub const ONTOLOGY_BASE: &str = "urn:dafrion:ai:metamodel:R3AKT/ontology/core#";
/// `Organization` class IRI.
pub const TYPE_ORGANIZATION: &str = "urn:dafrion:ai:metamodel:R3AKT/ontology/core#Organization";
/// `Asset` class IRI.
pub const TYPE_ASSET: &str = "urn:dafrion:ai:metamodel:R3AKT/ontology/core#Asset";
/// `Mission` class IRI.
pub const TYPE_MISSION: &str = "urn:dafrion:ai:metamodel:R3AKT/ontology/core#Mission";
/// `OwnedBy` relationship IRI.
pub const TYPE_OWNED_BY: &str = "urn:dafrion:ai:metamodel:R3AKT/ontology/core#OwnedBy";
/// `AssignedAsset` relationship IRI.
pub const TYPE_ASSIGNED_ASSET: &str = "urn:dafrion:ai:metamodel:R3AKT/ontology/core#AssignedAsset";

/// Role of the `Asset` end of an `OwnedBy` relationship.
pub const ROLE_OWNED_ENTITY: &str = "owned_entity";
/// Role of the `Organization` end of an `OwnedBy` relationship.
pub const ROLE_OWNER_ORGANIZATION: &str = "owner_organization";
/// Role of the `Asset` end of an `AssignedAsset` relationship.
pub const ROLE_ASSET: &str = "asset";
/// Role of the `Mission` end of an `AssignedAsset` relationship.
pub const ROLE_MISSION_OR_ASSIGNMENT: &str = "mission_or_assignment";

const OBJECT_IRI_PREFIX: &str = "urn:rdo:object:";
const TWIN_IRI_PREFIX: &str = "urn:rdo:twin:";

/// Integer CBOR keys for `r3akt-core` entity revision bodies.
pub mod keys {
    pub const TYPE_IRI: u64 = 0;
    pub const NAME: u64 = 1;
    pub const DESCRIPTION: u64 = 2;
    pub const ASSET_TYPE: u64 = 3;
    pub const ASSET_STATUS: u64 = 4;
    pub const QUANTITY: u64 = 5;
    pub const UNIT: u64 = 6;
    pub const MISSION_STATUS: u64 = 7;
}

/// Formats an RDO object `Destination` as `urn:rdo:object:<32-lowercase-hex>`.
#[must_use]
pub fn object_iri(destination: &Destination) -> String {
    format!("{OBJECT_IRI_PREFIX}{}", hex::encode(destination))
}

/// Formats a Twin identity hash as `urn:rdo:twin:<32-lowercase-hex>`.
#[must_use]
pub fn twin_iri(twin_id: &Destination) -> String {
    format!("{TWIN_IRI_PREFIX}{}", hex::encode(twin_id))
}

/// Parses `urn:rdo:object:<32-lowercase-hex>` into a 16-byte `Destination`.
///
/// # Errors
///
/// Returns [`AdapterError::Validation`] if the prefix, length, or hex casing is invalid.
pub fn parse_object_iri(iri: &str) -> Result<Destination> {
    parse_prefixed_hex(iri, OBJECT_IRI_PREFIX)
}

/// Parses `urn:rdo:twin:<32-lowercase-hex>` into a 16-byte Twin hash.
///
/// # Errors
///
/// Returns [`AdapterError::Validation`] if the prefix, length, or hex casing is invalid.
pub fn parse_twin_iri(iri: &str) -> Result<Destination> {
    parse_prefixed_hex(iri, TWIN_IRI_PREFIX)
}

fn parse_prefixed_hex(iri: &str, prefix: &str) -> Result<Destination> {
    let hex_part = iri
        .strip_prefix(prefix)
        .ok_or_else(|| AdapterError::Validation(format!("expected prefix {prefix} in {iri}")))?;
    if hex_part.len() != 32
        || !hex_part
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(AdapterError::Validation(format!(
            "expected 32 lowercase hex chars after {prefix} in {iri}"
        )));
    }
    let bytes = hex::decode(hex_part)
        .map_err(|e| AdapterError::Validation(format!("invalid hex in {iri}: {e}")))?;
    bytes
        .try_into()
        .map_err(|_| AdapterError::Validation(format!("invalid destination length in {iri}")))
}

/// Lifecycle status of a `r3akt-core` `Asset`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AssetStatus {
    #[serde(rename = "AVAILABLE")]
    Available,
    #[serde(rename = "PLEDGED")]
    Pledged,
    #[serde(rename = "IN_USE")]
    InUse,
    #[serde(rename = "MAINTENANCE")]
    Maintenance,
    #[serde(rename = "LOST")]
    Lost,
    #[serde(rename = "RETIRED")]
    Retired,
}

impl AssetStatus {
    /// Returns the canonical uppercase wire string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Available => "AVAILABLE",
            Self::Pledged => "PLEDGED",
            Self::InUse => "IN_USE",
            Self::Maintenance => "MAINTENANCE",
            Self::Lost => "LOST",
            Self::Retired => "RETIRED",
        }
    }
}

impl fmt::Display for AssetStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AssetStatus {
    type Err = AdapterError;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "AVAILABLE" => Ok(Self::Available),
            "PLEDGED" => Ok(Self::Pledged),
            "IN_USE" => Ok(Self::InUse),
            "MAINTENANCE" => Ok(Self::Maintenance),
            "LOST" => Ok(Self::Lost),
            "RETIRED" => Ok(Self::Retired),
            other => Err(AdapterError::Validation(format!(
                "invalid asset_status: {other}"
            ))),
        }
    }
}

/// Typed representation of a `r3akt-core` entity revision body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityBody {
    pub type_iri: String,
    pub name: String,
    pub description: Option<String>,
    pub asset_type: Option<String>,
    pub asset_status: Option<AssetStatus>,
    pub quantity: Option<String>,
    pub unit: Option<String>,
    pub mission_status: Option<String>,
}

impl EntityBody {
    /// Constructs an `Organization` body.
    #[must_use]
    pub fn organization(name: impl Into<String>, description: Option<String>) -> Self {
        Self {
            type_iri: TYPE_ORGANIZATION.to_owned(),
            name: name.into(),
            description,
            asset_type: None,
            asset_status: None,
            quantity: None,
            unit: None,
            mission_status: None,
        }
    }

    /// Constructs an `Asset` body.
    #[must_use]
    pub fn asset(
        name: impl Into<String>,
        description: Option<String>,
        asset_type: impl Into<String>,
        asset_status: AssetStatus,
        quantity: Option<String>,
        unit: Option<String>,
    ) -> Self {
        Self {
            type_iri: TYPE_ASSET.to_owned(),
            name: name.into(),
            description,
            asset_type: Some(asset_type.into()),
            asset_status: Some(asset_status),
            quantity,
            unit,
            mission_status: None,
        }
    }

    /// Constructs a `Mission` body.
    #[must_use]
    pub fn mission(
        name: impl Into<String>,
        description: Option<String>,
        mission_status: impl Into<String>,
    ) -> Self {
        Self {
            type_iri: TYPE_MISSION.to_owned(),
            name: name.into(),
            description,
            asset_type: None,
            asset_status: None,
            quantity: None,
            unit: None,
            mission_status: Some(mission_status.into()),
        }
    }

    /// Validates required fields for `r3akt-shapes.ttl`.
    ///
    /// # Errors
    ///
    /// Returns [`AdapterError::Validation`] if a required field is missing, empty, or malformed.
    pub fn validate(&self) -> Result<()> {
        require_non_empty(&self.type_iri, "type_iri")?;
        require_non_empty(&self.name, "name")?;
        if let Some(quantity) = &self.quantity {
            validate_decimal(quantity)?;
        }
        match self.type_iri.as_str() {
            TYPE_ASSET => {
                let asset_type = self.asset_type.as_deref().ok_or_else(|| {
                    AdapterError::Validation("asset_type is required for Asset".into())
                })?;
                require_non_empty(asset_type, "asset_type")?;
                if self.asset_status.is_none() {
                    return Err(AdapterError::Validation(
                        "asset_status is required for Asset".into(),
                    ));
                }
            }
            TYPE_MISSION => {
                let mission_status = self.mission_status.as_deref().ok_or_else(|| {
                    AdapterError::Validation("mission_status is required for Mission".into())
                })?;
                require_non_empty(mission_status, "mission_status")?;
            }
            TYPE_ORGANIZATION => {}
            other => {
                return Err(AdapterError::Validation(format!(
                    "unsupported entity type_iri: {other}"
                )));
            }
        }
        Ok(())
    }

    /// Validates and encodes this body into a deterministic integer-keyed CBOR map.
    ///
    /// # Errors
    ///
    /// Returns [`AdapterError::Validation`] if validation fails.
    pub fn to_cbor_map(&self) -> Result<BTreeMap<u64, Value>> {
        self.validate()?;
        let mut map = BTreeMap::new();
        map.insert(keys::TYPE_IRI, Value::Text(self.type_iri.clone()));
        map.insert(keys::NAME, Value::Text(self.name.clone()));
        if let Some(v) = &self.description {
            map.insert(keys::DESCRIPTION, Value::Text(v.clone()));
        }
        if let Some(v) = &self.asset_type {
            map.insert(keys::ASSET_TYPE, Value::Text(v.clone()));
        }
        if let Some(v) = self.asset_status {
            map.insert(keys::ASSET_STATUS, Value::Text(v.as_str().to_owned()));
        }
        if let Some(v) = &self.quantity {
            map.insert(keys::QUANTITY, Value::Text(v.clone()));
        }
        if let Some(v) = &self.unit {
            map.insert(keys::UNIT, Value::Text(v.clone()));
        }
        if let Some(v) = &self.mission_status {
            map.insert(keys::MISSION_STATUS, Value::Text(v.clone()));
        }
        Ok(map)
    }

    /// Decodes and validates an integer-keyed CBOR map into an [`EntityBody`].
    ///
    /// # Errors
    ///
    /// Returns an error if CBOR fields have unexpected types, unknown keys, or fail validation.
    pub fn from_cbor_map(map: &BTreeMap<u64, Value>) -> Result<Self> {
        let mut fields = Fields::new(map.clone());
        let type_iri = fields.required(keys::TYPE_IRI)?.into_text()?;
        let name = fields.required(keys::NAME)?.into_text()?;
        let description = fields.opt_text(keys::DESCRIPTION)?;
        let asset_type = fields.opt_text(keys::ASSET_TYPE)?;
        let asset_status = fields
            .opt_text(keys::ASSET_STATUS)?
            .map(|s| s.parse::<AssetStatus>())
            .transpose()?;
        let quantity = fields.opt_text(keys::QUANTITY)?;
        let unit = fields.opt_text(keys::UNIT)?;
        let mission_status = fields.opt_text(keys::MISSION_STATUS)?;
        fields.finish()?;

        let body = Self {
            type_iri,
            name,
            description,
            asset_type,
            asset_status,
            quantity,
            unit,
            mission_status,
        };
        body.validate()?;
        Ok(body)
    }

    /// Converts optional entity fields to the JSON `properties` object used in snapshots.
    #[must_use]
    pub fn to_properties_map(&self) -> BTreeMap<String, serde_json::Value> {
        let mut props = BTreeMap::new();
        props.insert("name".into(), serde_json::Value::String(self.name.clone()));
        if let Some(v) = &self.description {
            props.insert("description".into(), serde_json::Value::String(v.clone()));
        }
        if let Some(v) = &self.asset_type {
            props.insert("asset_type".into(), serde_json::Value::String(v.clone()));
        }
        if let Some(v) = self.asset_status {
            props.insert(
                "asset_status".into(),
                serde_json::Value::String(v.as_str().to_owned()),
            );
        }
        if let Some(v) = &self.quantity {
            props.insert("quantity".into(), serde_json::Value::String(v.clone()));
        }
        if let Some(v) = &self.unit {
            props.insert("unit".into(), serde_json::Value::String(v.clone()));
        }
        if let Some(v) = &self.mission_status {
            props.insert(
                "mission_status".into(),
                serde_json::Value::String(v.clone()),
            );
        }
        props
    }
}

/// Builds a standard RDO `OwnedBy` relationship (`Asset` → `Organization`).
#[must_use]
pub fn owned_by_relationship(asset: Destination, organization: Destination) -> Relationship {
    Relationship {
        source: asset,
        kind: TYPE_OWNED_BY.to_owned(),
        destination: organization,
        source_role: Some(ROLE_OWNED_ENTITY.to_owned()),
        destination_role: Some(ROLE_OWNER_ORGANIZATION.to_owned()),
    }
}

/// Builds a standard RDO `AssignedAsset` relationship (`Asset` → `Mission`).
#[must_use]
pub fn assigned_asset_relationship(asset: Destination, mission: Destination) -> Relationship {
    Relationship {
        source: asset,
        kind: TYPE_ASSIGNED_ASSET.to_owned(),
        destination: mission,
        source_role: Some(ROLE_ASSET.to_owned()),
        destination_role: Some(ROLE_MISSION_OR_ASSIGNMENT.to_owned()),
    }
}

fn require_non_empty(value: &str, field: &str) -> Result<()> {
    if value.trim().is_empty() {
        return Err(AdapterError::Validation(format!(
            "{field} must not be empty"
        )));
    }
    Ok(())
}

fn validate_decimal(value: &str) -> Result<()> {
    let trimmed = value.strip_prefix('-').unwrap_or(value);
    let mut parts = trimmed.split('.');
    let Some(int_part) = parts.next() else {
        return Err(AdapterError::Validation(format!(
            "invalid decimal quantity: {value}"
        )));
    };
    let frac_part = parts.next();
    if parts.next().is_some()
        || int_part.is_empty()
        || !int_part.bytes().all(|b| b.is_ascii_digit())
        || frac_part.is_some_and(|f| f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(AdapterError::Validation(format!(
            "invalid decimal quantity: {value}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iri_round_trip_and_validation() {
        let dest = [
            0x01, 0xab, 0xcd, 0xef, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x42,
        ];
        let o_iri = object_iri(&dest);
        assert_eq!(o_iri, "urn:rdo:object:01abcdef000000000000000000000042");
        assert_eq!(parse_object_iri(&o_iri).unwrap(), dest);

        let t_iri = twin_iri(&dest);
        assert_eq!(t_iri, "urn:rdo:twin:01abcdef000000000000000000000042");
        assert_eq!(parse_twin_iri(&t_iri).unwrap(), dest);

        assert!(parse_object_iri("urn:rdo:object:01ABCDEF000000000000000000000042").is_err());
        assert!(parse_object_iri("urn:rdo:twin:01abcdef000000000000000000000042").is_err());
        assert!(parse_twin_iri("urn:rdo:twin:short").is_err());
    }

    #[test]
    fn asset_body_round_trip_and_required_fields() {
        let body = EntityBody::asset(
            "Water Tanker #1",
            Some("4000L tanker".into()),
            "WATER_TANKER",
            AssetStatus::Available,
            Some("1".into()),
            Some("unit".into()),
        );
        let map = body.to_cbor_map().unwrap();
        let decoded = EntityBody::from_cbor_map(&map).unwrap();
        assert_eq!(decoded, body);

        let mut missing_status = map.clone();
        missing_status.remove(&keys::ASSET_STATUS);
        assert!(EntityBody::from_cbor_map(&missing_status).is_err());

        let mut bad_status = map.clone();
        bad_status.insert(keys::ASSET_STATUS, Value::Text("BROKEN".into()));
        assert!(EntityBody::from_cbor_map(&bad_status).is_err());

        let mut unknown_key = map;
        unknown_key.insert(99, Value::Text("extra".into()));
        assert!(EntityBody::from_cbor_map(&unknown_key).is_err());
    }

    #[test]
    fn mission_and_org_validation() {
        let org = EntityBody::organization("Forestry Dept", None);
        assert_eq!(
            EntityBody::from_cbor_map(&org.to_cbor_map().unwrap()).unwrap(),
            org
        );

        let mission = EntityBody::mission("Fire in the Woods", Some("Active".into()), "ACTIVE");
        assert_eq!(
            EntityBody::from_cbor_map(&mission.to_cbor_map().unwrap()).unwrap(),
            mission
        );

        let mut bad_mission = mission.to_cbor_map().unwrap();
        bad_mission.remove(&keys::MISSION_STATUS);
        assert!(EntityBody::from_cbor_map(&bad_mission).is_err());
    }

    #[test]
    fn relationship_roles_match_ontology() {
        let asset = [1u8; 16];
        let org = [2u8; 16];
        let mission = [3u8; 16];

        let owned = owned_by_relationship(asset, org);
        assert_eq!(owned.kind, TYPE_OWNED_BY);
        assert_eq!(owned.source, asset);
        assert_eq!(owned.destination, org);
        assert_eq!(owned.source_role.as_deref(), Some(ROLE_OWNED_ENTITY));
        assert_eq!(
            owned.destination_role.as_deref(),
            Some(ROLE_OWNER_ORGANIZATION)
        );

        let assigned = assigned_asset_relationship(asset, mission);
        assert_eq!(assigned.kind, TYPE_ASSIGNED_ASSET);
        assert_eq!(assigned.source, asset);
        assert_eq!(assigned.destination, mission);
        assert_eq!(assigned.source_role.as_deref(), Some(ROLE_ASSET));
        assert_eq!(
            assigned.destination_role.as_deref(),
            Some(ROLE_MISSION_OR_ASSIGNMENT)
        );
    }
}
