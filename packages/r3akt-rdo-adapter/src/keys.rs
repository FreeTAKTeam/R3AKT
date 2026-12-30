//! `SQLite` persistence for the node's Twin private key, per-object private
//! keypairs, discovered foreign Destinations, and cached relationship metadata.
//!
//! Stored in a dedicated `SQLite` database file separate from
//! `rdo_core::SqliteStore`, because `SqliteStore` requires exclusive ownership
//! of its database file.

use std::path::Path;
use std::sync::Mutex;

use rand_core::OsRng;
use rdo_core::rns::{KeyError, KeyProvider, public_identity};
use rdo_core::{Destination, ObjectIdentity, SigningIdentity};
use rns_transport::identity::PrivateIdentity;
use rusqlite::{Connection, OptionalExtension, params};

use crate::error::{AdapterError, Result};

/// Metadata for a locally owned object whose keypair is stored in [`KeyStore`].
#[derive(Debug, Clone)]
pub struct StoredObjectKey {
    pub destination: Destination,
    pub private_key: [u8; 64],
    pub kind: String,
    pub label: String,
    pub is_relationship: bool,
    pub created_at: u64,
}

impl StoredObjectKey {
    /// Reconstructs the `rns_transport::identity::PrivateIdentity`.
    ///
    /// # Errors
    ///
    /// Returns [`AdapterError::Validation`] if the stored private key bytes are invalid.
    pub fn to_private_identity(&self) -> Result<PrivateIdentity> {
        PrivateIdentity::from_private_key_bytes(&self.private_key)
            .map_err(|e| AdapterError::Validation(format!("corrupt object private key: {e:?}")))
    }

    /// Reconstructs the `rdo_core::SigningIdentity`.
    #[must_use]
    pub fn to_signing_identity(&self) -> SigningIdentity {
        SigningIdentity::from_private_bytes(&self.private_key)
    }
}

/// Cached metadata for an entity so withdrawn objects remain displayable in snapshots
/// even when the node only holds a withdrawal replica.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedEntityMeta {
    pub type_iri: String,
    pub label: String,
    pub properties_json: String,
}

/// Cached metadata for a relationship so withdrawn relationships remain displayable in snapshots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedRelationshipMeta {
    pub iri: String,
    pub type_iri: String,
    pub source: String,
    pub destination: String,
    pub source_role: String,
    pub destination_role: String,
}

/// Durable local key store backed by a dedicated `SQLite` database.
pub struct KeyStore {
    twin_label: String,
    twin_private: [u8; 64],
    twin_id: Destination,
    conn: Mutex<Connection>,
}

impl KeyStore {
    /// Opens an existing key store or initializes a new one with a fresh Twin identity.
    ///
    /// # Errors
    ///
    /// Returns an error if `SQLite` cannot open/migrate the file or stored keys are corrupt.
    pub fn open_or_create(path: impl AsRef<Path>, default_label: &str) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=FULL;
             CREATE TABLE IF NOT EXISTS rdo_twin_identity (
                 id INTEGER PRIMARY KEY CHECK(id = 1),
                 label TEXT NOT NULL,
                 private_key BLOB NOT NULL CHECK(length(private_key) = 64)
             );
             CREATE TABLE IF NOT EXISTS rdo_object_keys (
                 destination BLOB PRIMARY KEY CHECK(length(destination) = 16),
                 private_key BLOB NOT NULL UNIQUE CHECK(length(private_key) = 64),
                 kind TEXT NOT NULL,
                 label TEXT NOT NULL,
                 is_relationship INTEGER NOT NULL,
                 created_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS rdo_discovered_objects (
                 destination BLOB PRIMARY KEY CHECK(length(destination) = 16),
                 first_seen_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS rdo_relationship_meta (
                 destination BLOB PRIMARY KEY CHECK(length(destination) = 16),
                 type_iri TEXT NOT NULL,
                 source_iri TEXT NOT NULL,
                 destination_iri TEXT NOT NULL,
                 source_role TEXT NOT NULL,
                 destination_role TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS rdo_twin_labels (
                 twin_id BLOB PRIMARY KEY CHECK(length(twin_id) = 16),
                 label TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS rdo_entity_meta (
                 destination BLOB PRIMARY KEY CHECK(length(destination) = 16),
                 type_iri TEXT NOT NULL,
                 label TEXT NOT NULL,
                 properties_json TEXT NOT NULL
             );",
        )?;

        let existing: Option<(String, Vec<u8>)> = conn
            .query_row(
                "SELECT label, private_key FROM rdo_twin_identity WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;

        let (twin_label, twin_private) = if let Some((label, bytes)) = existing {
            let key: [u8; 64] = bytes
                .try_into()
                .map_err(|_| AdapterError::Validation("corrupt twin private key length".into()))?;
            (label, key)
        } else {
            let id = PrivateIdentity::new_from_rand(OsRng);
            let key = id.to_private_key_bytes();
            conn.execute(
                "INSERT INTO rdo_twin_identity (id, label, private_key) VALUES (1, ?1, ?2)",
                params![default_label, &key[..]],
            )?;
            (default_label.to_owned(), key)
        };

        let twin_identity = PrivateIdentity::from_private_key_bytes(&twin_private)
            .map_err(|e| AdapterError::Validation(format!("corrupt twin private key: {e:?}")))?;
        let twin_id = public_identity(twin_identity.as_identity()).hash();

        Ok(Self {
            twin_label,
            twin_private,
            twin_id,
            conn: Mutex::new(conn),
        })
    }

    /// Returns this node's Twin label.
    #[must_use]
    pub fn twin_label(&self) -> &str {
        &self.twin_label
    }

    /// Returns this node's 16-byte Twin identity hash.
    #[must_use]
    pub const fn twin_id(&self) -> Destination {
        self.twin_id
    }

    /// Reconstructs the Twin's `rns_transport::identity::PrivateIdentity`.
    ///
    /// # Errors
    ///
    /// Returns [`AdapterError::Validation`] if the private key cannot be decoded.
    pub fn twin_identity(&self) -> Result<PrivateIdentity> {
        PrivateIdentity::from_private_key_bytes(&self.twin_private)
            .map_err(|e| AdapterError::Validation(format!("corrupt twin private key: {e:?}")))
    }

    /// Reconstructs the Twin's `rdo_core::SigningIdentity`.
    #[must_use]
    pub fn twin_signing_identity(&self) -> SigningIdentity {
        SigningIdentity::from_private_bytes(&self.twin_private)
    }

    /// Returns the Twin's 64-byte public identity.
    #[must_use]
    pub fn twin_public_identity(&self) -> rdo_core::PublicIdentity {
        self.twin_signing_identity().public()
    }

    /// Returns the Twin's public key encoded as 128 lowercase hex characters.
    #[must_use]
    pub fn twin_public_key_hex(&self) -> String {
        hex::encode(self.twin_public_identity().0)
    }

    /// Generates and persists a fresh, unique private keypair for a new local object.
    ///
    /// # Errors
    ///
    /// Returns an error if `SQLite` fails to persist the keypair.
    pub fn create_object_key(
        &self,
        kind: &str,
        label: &str,
        is_relationship: bool,
        created_at: u64,
    ) -> Result<(PrivateIdentity, Destination)> {
        let identity = PrivateIdentity::new_from_rand(OsRng);
        let key_bytes = identity.to_private_key_bytes();
        let signing = SigningIdentity::from_private_bytes(&key_bytes);
        let destination = ObjectIdentity::new(signing.public()).destination();
        self.insert_object_key(
            &destination,
            &key_bytes,
            kind,
            label,
            is_relationship,
            created_at,
        )?;
        Ok((identity, destination))
    }

    /// Persists an explicit object keypair. Fails if the key or destination already exists.
    ///
    /// # Errors
    ///
    /// Returns an error if the destination or private key is already stored.
    pub fn insert_object_key(
        &self,
        destination: &Destination,
        private_key: &[u8; 64],
        kind: &str,
        label: &str,
        is_relationship: bool,
        created_at: u64,
    ) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        conn.execute(
            "INSERT INTO rdo_object_keys
                (destination, private_key, kind, label, is_relationship, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                &destination[..],
                &private_key[..],
                kind,
                label,
                i64::from(is_relationship),
                i64::try_from(created_at).unwrap_or(i64::MAX),
            ],
        )?;
        Ok(())
    }

    /// Loads a single persisted local object private key by destination hash (point lookup).
    ///
    /// # Errors
    ///
    /// Returns an error if `SQLite` fails or the stored private key bytes are invalid.
    pub fn load_object_private_identity(
        &self,
        destination: &Destination,
    ) -> Result<Option<PrivateIdentity>> {
        let key_bytes: Option<Vec<u8>> = {
            let conn = self
                .conn
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            conn.query_row(
                "SELECT private_key FROM rdo_object_keys WHERE destination = ?1",
                params![&destination[..]],
                |row| row.get(0),
            )
            .optional()?
        };
        let Some(bytes) = key_bytes else {
            return Ok(None);
        };
        let raw: [u8; 64] = bytes
            .try_into()
            .map_err(|_| AdapterError::Validation("corrupt private key length".into()))?;
        let identity = PrivateIdentity::from_private_key_bytes(&raw)
            .map_err(|e| AdapterError::Validation(format!("corrupt object private key: {e:?}")))?;
        Ok(Some(identity))
    }

    /// Rows that this store has written since it opened.
    #[must_use]
    pub fn changes(&self) -> u64 {
        self.conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .total_changes()
    }

    /// Whether an owned object is a relationship; `None` if this node has no key for it.
    ///
    /// # Errors
    ///
    /// Returns an error if `SQLite` fails.
    pub fn object_is_relationship(&self, destination: &Destination) -> Result<Option<bool>> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(conn
            .query_row(
                "SELECT is_relationship FROM rdo_object_keys WHERE destination = ?1",
                params![&destination[..]],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Updates the stored human-readable label for a locally owned object.
    ///
    /// # Errors
    ///
    /// Returns an error if `SQLite` fails.
    pub fn update_object_label(&self, destination: &Destination, label: &str) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        conn.execute(
            "UPDATE rdo_object_keys SET label = ?1 WHERE destination = ?2",
            params![label, &destination[..]],
        )?;
        Ok(())
    }

    /// Loads all persisted local object keypairs in creation order.
    ///
    /// # Errors
    ///
    /// Returns an error if `SQLite` fails or a stored key has invalid length.
    pub fn load_object_keys(&self) -> Result<Vec<StoredObjectKey>> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut stmt = conn.prepare(
            "SELECT destination, private_key, kind, label, is_relationship, created_at
             FROM rdo_object_keys
             ORDER BY created_at ASC, destination ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, Vec<u8>>(0)?,
                row.get::<_, Vec<u8>>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (dest_bytes, key_bytes, kind, label, is_rel, created_at) = row?;
            let destination: Destination = dest_bytes
                .try_into()
                .map_err(|_| AdapterError::Validation("corrupt destination length".into()))?;
            let private_key: [u8; 64] = key_bytes
                .try_into()
                .map_err(|_| AdapterError::Validation("corrupt private key length".into()))?;
            out.push(StoredObjectKey {
                destination,
                private_key,
                kind,
                label,
                is_relationship: is_rel != 0,
                created_at: u64::try_from(created_at).unwrap_or(0),
            });
        }
        Ok(out)
    }

    /// Records a discovered foreign `rdo.object` Destination.
    ///
    /// # Errors
    ///
    /// Returns an error if `SQLite` fails.
    pub fn record_discovered(&self, destination: &Destination, seen_at: u64) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        conn.execute(
            "INSERT OR IGNORE INTO rdo_discovered_objects (destination, first_seen_at)
             VALUES (?1, ?2)",
            params![&destination[..], i64::try_from(seen_at).unwrap_or(i64::MAX)],
        )?;
        Ok(())
    }

    /// Returns all persisted foreign `rdo.object` Destinations.
    ///
    /// # Errors
    ///
    /// Returns an error if `SQLite` fails or stored data is corrupt.
    pub fn load_discovered(&self) -> Result<Vec<Destination>> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut stmt = conn.prepare(
            "SELECT destination FROM rdo_discovered_objects ORDER BY first_seen_at ASC, destination ASC",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, Vec<u8>>(0))?;
        let mut out = Vec::new();
        for row in rows {
            let bytes = row?;
            let dest: Destination = bytes
                .try_into()
                .map_err(|_| AdapterError::Validation("corrupt discovered destination".into()))?;
            out.push(dest);
        }
        Ok(out)
    }

    /// Caches relationship metadata so withdrawn relationships preserve their endpoints and roles.
    ///
    /// # Errors
    ///
    /// Returns an error if `SQLite` fails.
    pub fn save_relationship_meta(
        &self,
        destination: &Destination,
        meta: &CachedRelationshipMeta,
    ) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        conn.execute(
            "INSERT INTO rdo_relationship_meta
                (destination, type_iri, source_iri, destination_iri, source_role, destination_role)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(destination) DO UPDATE SET
                type_iri = excluded.type_iri,
                source_iri = excluded.source_iri,
                destination_iri = excluded.destination_iri,
                source_role = excluded.source_role,
                destination_role = excluded.destination_role",
            params![
                &destination[..],
                meta.type_iri,
                meta.source,
                meta.destination,
                meta.source_role,
                meta.destination_role,
            ],
        )?;
        Ok(())
    }

    /// Loads cached relationship metadata for a destination, if present.
    ///
    /// # Errors
    ///
    /// Returns an error if `SQLite` fails.
    pub fn load_relationship_meta(
        &self,
        destination: &Destination,
    ) -> Result<Option<CachedRelationshipMeta>> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        conn.query_row(
            "SELECT type_iri, source_iri, destination_iri, source_role, destination_role
             FROM rdo_relationship_meta
             WHERE destination = ?1",
            params![&destination[..]],
            |row| {
                Ok(CachedRelationshipMeta {
                    iri: crate::codec::object_iri(destination),
                    type_iri: row.get(0)?,
                    source: row.get(1)?,
                    destination: row.get(2)?,
                    source_role: row.get(3)?,
                    destination_role: row.get(4)?,
                })
            },
        )
        .optional()
        .map_err(AdapterError::from)
    }

    /// Records a human-readable label for a known peer Twin ID.
    ///
    /// # Errors
    ///
    /// Returns an error if `SQLite` fails.
    pub fn set_twin_label(&self, twin_id: &Destination, label: &str) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        conn.execute(
            "INSERT INTO rdo_twin_labels (twin_id, label) VALUES (?1, ?2)
             ON CONFLICT(twin_id) DO UPDATE SET label = excluded.label",
            params![&twin_id[..], label],
        )?;
        Ok(())
    }

    /// Loads a human-readable label for a known peer Twin ID, if recorded.
    ///
    /// # Errors
    ///
    /// Returns an error if `SQLite` fails.
    pub fn twin_label_for(&self, twin_id: &Destination) -> Result<Option<String>> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        conn.query_row(
            "SELECT label FROM rdo_twin_labels WHERE twin_id = ?1",
            params![&twin_id[..]],
            |row| row.get(0),
        )
        .optional()
        .map_err(AdapterError::from)
    }

    /// Caches entity metadata so withdrawn replicas remain displayable in snapshots.
    ///
    /// # Errors
    ///
    /// Returns an error if `SQLite` fails.
    pub fn save_entity_meta(
        &self,
        destination: &Destination,
        meta: &CachedEntityMeta,
    ) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        conn.execute(
            "INSERT INTO rdo_entity_meta (destination, type_iri, label, properties_json)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(destination) DO UPDATE SET
                type_iri = excluded.type_iri,
                label = excluded.label,
                properties_json = excluded.properties_json",
            params![
                &destination[..],
                meta.type_iri,
                meta.label,
                meta.properties_json
            ],
        )?;
        Ok(())
    }

    /// Loads cached entity metadata for a destination, if present.
    ///
    /// # Errors
    ///
    /// Returns an error if `SQLite` fails.
    pub fn load_entity_meta(&self, destination: &Destination) -> Result<Option<CachedEntityMeta>> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        conn.query_row(
            "SELECT type_iri, label, properties_json FROM rdo_entity_meta WHERE destination = ?1",
            params![&destination[..]],
            |row| {
                Ok(CachedEntityMeta {
                    type_iri: row.get(0)?,
                    label: row.get(1)?,
                    properties_json: row.get(2)?,
                })
            },
        )
        .optional()
        .map_err(AdapterError::from)
    }
}

impl KeyProvider for KeyStore {
    fn object_key(
        &self,
        object: &Destination,
    ) -> std::result::Result<Option<PrivateIdentity>, KeyError> {
        self.load_object_private_identity(object)
            .map_err(|err| KeyError(err.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_twin_and_unique_object_keys_across_restart() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("keys.db");

        let ks1 = KeyStore::open_or_create(&db, "org1").unwrap();
        let twin_id_1 = ks1.twin_id();
        let (obj_key, obj_dest_1) = ks1
            .create_object_key("Asset", "Tanker", false, 100)
            .unwrap();
        let raw_key = obj_key.to_private_key_bytes();

        // Reusing the same private key for another destination must fail.
        let other_dest = [0x99u8; 16];
        assert!(
            ks1.insert_object_key(&other_dest, &raw_key, "Asset", "Dup", false, 101)
                .is_err()
        );
        drop(ks1);

        let ks2 = KeyStore::open_or_create(&db, "ignored").unwrap();
        assert_eq!(ks2.twin_id(), twin_id_1);
        assert_eq!(ks2.twin_label(), "org1");
        let loaded = ks2.load_object_keys().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].destination, obj_dest_1);
        assert_eq!(loaded[0].label, "Tanker");
        assert_eq!(loaded[0].private_key, raw_key);

        let looked_up = KeyProvider::object_key(&ks2, &obj_dest_1)
            .unwrap()
            .expect("key provider must find stored object");
        assert_eq!(looked_up.to_private_key_bytes(), raw_key);
        assert!(
            KeyProvider::object_key(&ks2, &[0x42u8; 16])
                .unwrap()
                .is_none()
        );
    }
}
