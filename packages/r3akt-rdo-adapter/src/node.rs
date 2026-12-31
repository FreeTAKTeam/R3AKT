//! Closed-Fabric RDO node runtime wrapping `OwnerService`, `RecordService`,
//! `ReferenceService`, `Outbox`, announce discovery, and `RecordFetch` refresh.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex, RwLock};
use std::time::{Duration, Instant};

use rdo_core::batch::Outcome;
use rdo_core::cbor::Value;
use rdo_core::identity::sha256;
use rdo_core::references::{MAX_REFERENCES, Query};
use rdo_core::relation::RELATIONSHIP;
use rdo_core::rns::offers::{Delivery, Outbox};
use rdo_core::rns::records::{FetchLimits, RecordFetch, RecordService};
use rdo_core::rns::references::ReferenceService;
use rdo_core::rns::{OwnerService, call, object, public_identity, system_clock};
use rdo_core::{
    Destination, Digest, ObjectIdentity, OpResult, Owner, OwnerStatement, Policy, PublicIdentity,
    Record, RecordStore, Relation, Relationship, Request, Revision, SigningIdentity, SqliteStore,
    Status,
};
use rns_transport::identity::PrivateIdentity;
use rns_transport::iface::tcp_client::TcpClient;
use rns_transport::transport::{Transport, TransportConfig};
use tokio::sync::{Mutex, broadcast};
use tokio::task::JoinHandle;

use crate::codec::{
    AssetStatus, EntityBody, TYPE_ASSET, TYPE_MISSION, TYPE_ORGANIZATION,
    assigned_asset_relationship, object_iri, owned_by_relationship, parse_object_iri, twin_iri,
};
use crate::error::{AdapterError, Result};
use crate::keys::{CachedEntityMeta, CachedRelationshipMeta, KeyStore};
use crate::snapshot::{
    ForeignTwinSnapshot, LocalTwinSnapshot, MultiTwinSnapshot, ObjectSnapshot, RelationshipSnapshot,
};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(20);
/// Minimum interval between consecutive announces from one node so stock
/// Reticulum 1.5.2 relays do not trigger their 3.0 Hz new-interface burst hold.
const MIN_ANNOUNCE_INTERVAL: Duration = Duration::from_millis(600);
const RDO_OBJECT_FULL_NAME: &str = "rdo.object";

/// Configuration for starting an [`RdoNode`].
#[derive(Debug, Clone)]
pub struct RdoNodeConfig {
    /// Human-readable label for this Twin (persisted on first initialization).
    pub label: String,
    /// Directory containing `rdo.db` (shared `SqliteStore`) and `keys.db` (`KeyStore`).
    pub data_dir: PathBuf,
    /// Optional TCP relay hub address (e.g., `"127.0.0.1:4242"`).
    pub hub_addr: Option<String>,
    /// Closed-Fabric peer Twin public identities permitted to read, lookup, and offer.
    pub peers: Vec<PublicIdentity>,
    /// Timeout used for path resolution, Link opens, batch reads, and offers.
    pub timeout: Duration,
}

impl RdoNodeConfig {
    /// Creates a node configuration with default timeouts and no initial peers.
    #[must_use]
    pub fn new(label: impl Into<String>, data_dir: impl Into<PathBuf>) -> Self {
        Self {
            label: label.into(),
            data_dir: data_dir.into(),
            hub_addr: None,
            peers: Vec::new(),
            timeout: DEFAULT_TIMEOUT,
        }
    }
}

/// Closed-Fabric access policy:
/// - `may_read`, `may_read_reference`, `may_offer`: authenticated local owner or closed-network peers.
/// - `may_propose`, `may_withdraw`: authenticated local owner ONLY.
pub struct ClosedFabricPolicy {
    local_owner: PublicIdentity,
    peers: RwLock<BTreeSet<[u8; 64]>>,
}

impl ClosedFabricPolicy {
    /// Constructs a new policy allowing `local_owner` full control and `peers` read/offer access.
    #[must_use]
    pub fn new(
        local_owner: PublicIdentity,
        peers: impl IntoIterator<Item = PublicIdentity>,
    ) -> Self {
        let mut set = BTreeSet::new();
        set.insert(local_owner.0);
        for peer in peers {
            set.insert(peer.0);
        }
        Self {
            local_owner,
            peers: RwLock::new(set),
        }
    }

    /// Adds a peer Twin public identity to the closed Fabric network.
    pub fn allow_peer(&self, peer: PublicIdentity) {
        self.peers
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(peer.0);
    }

    fn is_member(&self, who: &PublicIdentity) -> bool {
        self.peers
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&who.0)
    }
}

impl Policy for ClosedFabricPolicy {
    fn may_read(&self, initiator: &PublicIdentity, _object: &Destination) -> bool {
        self.is_member(initiator)
    }

    fn may_propose(&self, initiator: &PublicIdentity, _object: &Destination) -> bool {
        *initiator == self.local_owner
    }

    fn may_withdraw(&self, initiator: &PublicIdentity, _object: &Destination) -> bool {
        *initiator == self.local_owner
    }

    fn may_read_reference(
        &self,
        initiator: &PublicIdentity,
        _record: &Destination,
        _named: &Destination,
    ) -> bool {
        self.is_member(initiator)
    }

    fn may_offer(&self, sender: &PublicIdentity) -> bool {
        self.is_member(sender)
    }
}

/// Summary returned by [`RdoNode::refresh_foreign_objects`].
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RefreshReport {
    pub fetched: usize,
    pub withdrawn: usize,
    pub failed: usize,
}

/// Partial update patch for a locally owned `r3akt-core` entity.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct EntityUpdate {
    pub name: Option<String>,
    pub description: Option<Option<String>>,
    pub asset_type: Option<String>,
    pub asset_status: Option<String>,
    pub quantity: Option<Option<String>>,
    pub unit: Option<Option<String>>,
    pub mission_status: Option<String>,
}

/// Live RDO node running `OwnerService`, `RecordService`, `ReferenceService`, and `Outbox`.
pub struct RdoNode {
    label: String,
    twin_identity: PrivateIdentity,
    twin_signing: SigningIdentity,
    twin_public: PublicIdentity,
    twin_id: Destination,
    timeout: Duration,
    keys: Arc<KeyStore>,
    store: Arc<SqliteStore>,
    policy: Arc<ClosedFabricPolicy>,
    transport: Arc<Transport>,
    owners: Arc<OwnerService>,
    outbox: Mutex<Outbox>,
    pending_outbox: StdMutex<Vec<Destination>>,
    last_announce: Mutex<Option<Instant>>,
    discovered: Arc<StdMutex<BTreeSet<Destination>>>,
    peer_online: StdMutex<BTreeMap<Destination, bool>>,
    services: Vec<JoinHandle<()>>,
}

impl RdoNode {
    /// Starts the node, subscribes to `rdo.object` announces before registering/announcing local
    /// objects, restores persisted owners and discovered foreign destinations, and spawns all
    /// RDO services.
    ///
    /// # Errors
    ///
    /// Returns an error if `SQLite` databases cannot be opened or persisted object chains fail verification.
    pub async fn start(config: RdoNodeConfig) -> Result<Self> {
        std::fs::create_dir_all(&config.data_dir)?;
        let keys_path = config.data_dir.join("keys.db");
        let rdo_path = config.data_dir.join("rdo.db");

        let keys = Arc::new(KeyStore::open_or_create(&keys_path, &config.label)?);
        let store = Arc::new(SqliteStore::open(&rdo_path)?);
        let twin_identity = keys.twin_identity()?;
        let twin_signing = keys.twin_signing_identity();
        let twin_public = twin_signing.public();
        let twin_id = keys.twin_id();
        let label = keys.twin_label().to_owned();

        let policy = Arc::new(ClosedFabricPolicy::new(twin_public, config.peers));
        let transport = Arc::new(Transport::new(TransportConfig::new(
            &label,
            &twin_identity,
            false,
        )));

        if let Some(hub) = &config.hub_addr {
            let client = TcpClient::new(hub.clone());
            transport
                .iface_manager()
                .lock()
                .await
                .spawn(client, TcpClient::spawn);
        }

        // Subscribe to announces BEFORE registering or announcing any object.
        let announce_rx = transport.recv_announces().await;

        let owners = Arc::new(OwnerService::new(
            transport.clone(),
            policy.clone(),
            system_clock,
        ));

        let discovered_set: BTreeSet<Destination> = keys.load_discovered()?.into_iter().collect();
        let discovered = Arc::new(StdMutex::new(discovered_set));

        let mut outbox = Outbox::new(owners.clone(), twin_identity.clone());
        let stored_keys = keys.load_object_keys()?;
        let mut local_dests = BTreeSet::new();

        for stored in stored_keys {
            local_dests.insert(stored.destination);
            let owner = Owner::open_object(stored.to_signing_identity(), store.clone())?;
            owners.add(owner);
            let obj_identity = stored.to_private_identity()?;
            let dest = object::register(&transport, &obj_identity).await;
            transport.send_announce(&dest, None).await;
            if stored.is_relationship {
                outbox.add(&stored.destination);
            }
        }

        let record_service = RecordService::for_owner(owners.clone());
        let reference_service = ReferenceService::for_owner(owners.clone(), store.clone());
        let owner_service = owners.clone();

        let announce_task = spawn_announce_listener(
            announce_rx,
            owners.clone(),
            keys.clone(),
            discovered.clone(),
            local_dests,
        );

        let services = vec![
            tokio::spawn(async move {
                drop(owner_service.run().await);
            }),
            tokio::spawn(async move {
                drop(record_service.run().await);
            }),
            tokio::spawn(async move {
                drop(reference_service.run().await);
            }),
            announce_task,
        ];

        Ok(Self {
            label,
            twin_identity,
            twin_signing,
            twin_public,
            twin_id,
            timeout: config.timeout,
            keys,
            store,
            policy,
            transport,
            owners,
            outbox: Mutex::new(outbox),
            pending_outbox: StdMutex::new(Vec::new()),
            last_announce: Mutex::new(None),
            discovered,
            peer_online: StdMutex::new(BTreeMap::new()),
            services,
        })
    }

    /// Returns this node's 16-byte Twin identity hash.
    #[must_use]
    pub const fn twin_id(&self) -> Destination {
        self.twin_id
    }

    /// Returns this node's Twin public identity.
    #[must_use]
    pub const fn twin_public_identity(&self) -> PublicIdentity {
        self.twin_public
    }

    /// Returns this node's Twin label.
    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Grants a peer Twin read, reference-lookup, and offer permissions under the closed-Fabric policy.
    ///
    /// # Errors
    ///
    /// Returns an error if persisting the optional peer label fails.
    pub fn allow_peer(&self, peer: PublicIdentity, label: Option<&str>) -> Result<()> {
        self.policy.allow_peer(peer);
        if let Some(lbl) = label {
            self.keys.set_twin_label(&peer.hash(), lbl)?;
        }
        Ok(())
    }

    /// Returns the currently discovered foreign `rdo.object` Destinations.
    #[must_use]
    pub fn discovered_objects(&self) -> Vec<Destination> {
        self.discovered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .copied()
            .collect()
    }

    /// Announces all locally owned objects again (useful after connecting to a newly started relay).
    ///
    /// # Errors
    ///
    /// Returns an error if loading persisted object keys fails.
    pub async fn reannounce_all(&self) -> Result<()> {
        for stored in self.keys.load_object_keys()? {
            let obj_identity = stored.to_private_identity()?;
            let dest = object::register(&self.transport, &obj_identity).await;
            self.announce_paced(&dest).await;
        }
        Ok(())
    }

    async fn announce_paced(
        &self,
        destination: &Arc<Mutex<rns_transport::destination::SingleInputDestination>>,
    ) {
        let mut last = self.last_announce.lock().await;
        if let Some(remaining) = last.and_then(|prev| announce_wait(prev.elapsed())) {
            tokio::time::sleep(remaining).await;
        }
        self.transport.send_announce(destination, None).await;
        *last = Some(Instant::now());
    }

    /// Publishes an `Organization` entity owned by this Twin.
    ///
    /// # Errors
    ///
    /// Returns an error if validation, signing, persistence, or announcement fails.
    pub async fn publish_organization(
        &self,
        name: impl Into<String>,
        description: Option<String>,
    ) -> Result<Destination> {
        let name = name.into();
        let body = EntityBody::organization(name.clone(), description);
        self.publish_entity(body, &name).await
    }

    /// Publishes an `Asset` entity owned by this Twin and, when `owner_org` is provided,
    /// publishes an `OwnedBy` (`Asset -> Organization`) relationship.
    ///
    /// # Errors
    ///
    /// Returns an error if validation, signing, persistence, or announcement fails.
    #[allow(clippy::too_many_arguments)]
    pub async fn publish_asset(
        &self,
        name: impl Into<String>,
        description: Option<String>,
        asset_type: impl Into<String>,
        asset_status: AssetStatus,
        quantity: Option<String>,
        unit: Option<String>,
        owner_org: Option<Destination>,
    ) -> Result<(Destination, Option<Destination>)> {
        let name = name.into();
        let body = EntityBody::asset(
            name.clone(),
            description,
            asset_type,
            asset_status,
            quantity,
            unit,
        );
        let asset_dest = self.publish_entity(body, &name).await?;
        let owned_by = if let Some(org_dest) = owner_org {
            let rel = owned_by_relationship(asset_dest, org_dest);
            Some(
                self.publish_relationship(rel, &format!("OwnedBy:{name}"))
                    .await?,
            )
        } else {
            None
        };
        Ok((asset_dest, owned_by))
    }

    /// Publishes a `Mission` entity owned by this Twin.
    ///
    /// # Errors
    ///
    /// Returns an error if validation, signing, persistence, or announcement fails.
    pub async fn publish_mission(
        &self,
        name: impl Into<String>,
        description: Option<String>,
        mission_status: impl Into<String>,
    ) -> Result<Destination> {
        let name = name.into();
        let body = EntityBody::mission(name.clone(), description, mission_status);
        self.publish_entity(body, &name).await
    }

    /// Publishes an `OwnedBy` (`entity -> Organization`) relationship owned by this Twin.
    ///
    /// # Errors
    ///
    /// Returns an error if signing, persistence, or announcement fails.
    pub async fn link_owned_by(
        &self,
        entity_dest: Destination,
        org_dest: Destination,
        label: &str,
    ) -> Result<Destination> {
        let rel = owned_by_relationship(entity_dest, org_dest);
        self.publish_relationship(rel, &format!("OwnedBy:{label}"))
            .await
    }

    /// Creates and locally commits an `AssignedAsset` (`Asset -> Mission`) relationship,
    /// queueing it in the [`Outbox`] without waiting for remote delivery.
    ///
    /// # Errors
    ///
    /// Returns an error if publishing or persisting the relationship fails.
    pub async fn create_assigned_asset(
        &self,
        asset_dest: Destination,
        mission_dest: Destination,
    ) -> Result<Destination> {
        let rel = assigned_asset_relationship(asset_dest, mission_dest);
        self.publish_relationship(rel, &format!("AssignedAsset:{}", hex::encode(asset_dest)))
            .await
    }

    /// Creates a locally owned `AssignedAsset` (`Asset -> Mission`) relationship and delivers
    /// it via [`Outbox`] to remote endpoint nodes.
    ///
    /// # Errors
    ///
    /// Returns an error if publishing or persisting the relationship fails.
    pub async fn assign_asset(
        &self,
        asset_dest: Destination,
        mission_dest: Destination,
    ) -> Result<(Destination, Vec<Delivery>)> {
        let rel_dest = self.create_assigned_asset(asset_dest, mission_dest).await?;
        let deliveries = self.deliver_outbox().await;
        Ok((rel_dest, deliveries))
    }

    /// Returns `true` if `dest` is owned locally by this node's [`OwnerService`].
    #[must_use]
    pub fn is_owned_locally(&self, dest: &Destination) -> bool {
        self.owners.owner(dest).is_some()
    }

    /// Returns `true` if `dest` is a locally owned relationship (including withdrawn ones).
    #[must_use]
    pub fn is_local_relationship(&self, dest: &Destination) -> bool {
        let Some(owner) = self.owners.owner(dest) else {
            return false;
        };
        let is_rel_head = owner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .head()
            .relation()
            .is_some();
        is_rel_head
            || self
                .keys
                .load_relationship_meta(dest)
                .ok()
                .flatten()
                .is_some()
    }

    /// Delivers all queued outbox relationship offers.
    pub async fn deliver_outbox(&self) -> Vec<Delivery> {
        let mut outbox = self.outbox.lock().await;
        let pending = std::mem::take(
            &mut *self
                .pending_outbox
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        for dest in pending {
            outbox.add(&dest);
        }
        outbox.deliver(self.timeout).await
    }

    fn enqueue_outbox(&self, dest: Destination) {
        self.pending_outbox
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(dest);
    }

    /// Returns the first non-withdrawn locally owned `Organization` destination, if any.
    ///
    /// # Errors
    ///
    /// Returns an error if reading the local snapshot or parsing its IRI fails.
    pub fn local_organization(&self) -> Result<Option<Destination>> {
        let snap = self.snapshot()?;
        for obj in snap.local_twin.objects {
            if !obj.withdrawn && obj.type_iri == TYPE_ORGANIZATION {
                return Ok(Some(parse_object_iri(&obj.iri)?));
            }
        }
        Ok(None)
    }

    /// Updates a locally owned `r3akt-core` entity via a signed successor revision.
    ///
    /// # Errors
    ///
    /// Returns an error if the object is unknown, not an entity, withdrawn, fails validation,
    /// or is rejected by policy.
    pub async fn update_entity(
        &self,
        object_dest: Destination,
        updates: EntityUpdate,
    ) -> Result<Digest> {
        let owner = self
            .owners
            .owner(&object_dest)
            .ok_or_else(|| AdapterError::UnknownObject(object_iri(&object_dest)))?;
        if self.is_local_relationship(&object_dest) {
            return Err(AdapterError::Validation("object is not an entity".into()));
        }
        let policy = self.policy.clone();
        let initiator = self.twin_public;
        let keys = self.keys.clone();

        tokio::task::spawn_blocking(move || {
            let mut guard = owner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let head = guard.head().clone();
            if head.relation().is_some() {
                return Err(AdapterError::Validation("object is not an entity".into()));
            }
            if head.is_withdrawal() {
                return Err(AdapterError::Withdrawn(object_iri(&object_dest)));
            }
            let raw_body = head
                .body
                .as_ref()
                .ok_or_else(|| AdapterError::Withdrawn(object_iri(&object_dest)))?;
            let mut body = EntityBody::from_cbor_map(raw_body)?;
            let name_changed = apply_entity_update(&mut body, updates)?;
            let cbor_body = body.to_cbor_map()?;
            let now = system_clock();
            let req = Request::propose(
                random_request_id(),
                object_dest,
                head.id,
                cbor_body,
                now + 120,
            );
            let encoded = guard
                .handle(Some(&initiator), &object_dest, &req.encode(), now, &*policy)
                .ok_or_else(|| AdapterError::Validation("owner dropped local propose".into()))?;
            let result = OpResult::decode(&encoded)?;
            if result.status != Status::Applied {
                return Err(AdapterError::OpStatus(result.status));
            }
            cache_entity_meta(&keys, &object_dest, &body)?;
            if name_changed {
                keys.update_object_label(&object_dest, &body.name)?;
            }
            result
                .version
                .ok_or_else(|| AdapterError::Validation("applied result missing version".into()))
        })
        .await?
    }

    /// Updates the `asset_status` of a locally owned `Asset` via a signed successor revision.
    ///
    /// # Errors
    ///
    /// Returns an error if the object is unknown, withdrawn, not an `Asset`, or rejected by policy.
    pub async fn update_asset_status(
        &self,
        asset_dest: Destination,
        new_status: AssetStatus,
    ) -> Result<Digest> {
        self.update_entity(
            asset_dest,
            EntityUpdate {
                asset_status: Some(new_status.as_str().to_owned()),
                ..EntityUpdate::default()
            },
        )
        .await
    }

    /// Issues a terminal `Request::withdraw` on a locally owned object.
    ///
    /// # Errors
    ///
    /// Returns an error if the object is unknown, already withdrawn, or rejected by policy.
    pub async fn withdraw_object(&self, object_dest: Destination) -> Result<Digest> {
        let owner = self
            .owners
            .owner(&object_dest)
            .ok_or_else(|| AdapterError::UnknownObject(object_iri(&object_dest)))?;
        let policy = self.policy.clone();
        let initiator = self.twin_public;
        let is_rel = {
            let guard = owner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.head().relation().is_some()
        };

        let version = tokio::task::spawn_blocking(move || {
            let mut guard = owner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let head = guard.head().clone();
            if head.is_withdrawal() {
                return Err(AdapterError::Withdrawn(object_iri(&object_dest)));
            }
            let now = system_clock();
            let req = Request::withdraw(random_request_id(), object_dest, head.id, now + 120);
            let encoded = guard
                .handle(Some(&initiator), &object_dest, &req.encode(), now, &*policy)
                .ok_or_else(|| AdapterError::Validation("owner dropped local withdraw".into()))?;
            let result = OpResult::decode(&encoded)?;
            if result.status != Status::Applied {
                return Err(AdapterError::OpStatus(result.status));
            }
            result
                .version
                .ok_or_else(|| AdapterError::Validation("applied result missing version".into()))
        })
        .await?;

        if is_rel {
            self.enqueue_outbox(object_dest);
        }
        version
    }

    /// Sends a `Request::propose` over the network to a remote object (used to verify authorization checks).
    ///
    /// # Errors
    ///
    /// Returns an error if path resolution, Link establishment, or the RPC call fails.
    pub async fn propose_remote(
        &self,
        object_dest: Destination,
        expected: Digest,
        body: BTreeMap<u64, Value>,
    ) -> Result<OpResult> {
        let resolved = object::resolve(&self.transport, &object_dest, self.timeout).await?;
        let link = object::open_link(
            &self.transport,
            &self.twin_identity,
            &resolved,
            self.timeout,
        )
        .await?;
        let req = Request::propose(
            random_request_id(),
            object_dest,
            expected,
            body,
            system_clock() + 120,
        );
        let result = call(&self.transport, &link, &req, self.timeout).await;
        let _ = self.transport.teardown_link(&link).await;
        Ok(result?)
    }

    /// Fetches the current head of every discovered foreign object via `RecordFetch`,
    /// verifies signatures and `OwnerStatement`s, and stores replicas in the shared
    /// `SqliteStore` using `Scope::Any`.
    ///
    /// # Errors
    ///
    /// Returns an error only if local persistence fails; unreachable peers increment `failed`.
    pub async fn refresh_foreign_objects(&self) -> Result<RefreshReport> {
        let targets = self.discovered_objects();
        let mut report = RefreshReport::default();
        let limits = FetchLimits {
            timeout: self.timeout,
            ..FetchLimits::default()
        };

        for dest in targets {
            if self.owners.owner(&dest).is_some() {
                continue;
            }
            let prev_owner = self.cached_owner_twin(&dest);
            let fetch_res = async {
                let resolved = object::resolve(&self.transport, &dest, self.timeout).await?;
                let link = object::open_link(
                    &self.transport,
                    &self.twin_identity,
                    &resolved,
                    self.timeout,
                )
                .await?;
                let mut fetch = RecordFetch::new([dest]);
                let batch = fetch.next(&self.transport, &link, &limits).await;
                let _ = self.transport.teardown_link(&link).await;
                batch
            }
            .await;

            if let Ok(Some(items)) = fetch_res {
                for (item_dest, outcome) in items {
                    if let Outcome::Record(record) = outcome {
                        // `RecordFetch` verified the key->dest binding, revision signature,
                        // and any attached OwnerStatement via `Record::accept`.
                        let owner_twin = record.statement().map(|s| s.twin().hash());
                        let sender = owner_twin.unwrap_or(item_dest);
                        let terms = rdo_core::store::Terms {
                            sender,
                            now: system_clock(),
                            scope: rdo_core::store::Scope::Any,
                            limits: rdo_core::store::ReplicaLimits::default(),
                        };
                        let kept = self.store.keep(&[(*record).clone()], &terms)?;
                        if kept.first() == Some(&true) {
                            self.cache_record_metadata(&item_dest, &record)?;
                            report.fetched += 1;
                            if record.revision().is_withdrawal() {
                                report.withdrawn += 1;
                            }
                            if let Some(twin) = owner_twin {
                                self.set_peer_online(twin, true);
                            }
                        } else {
                            report.failed += 1;
                        }
                    } else {
                        report.failed += 1;
                    }
                }
            } else {
                report.failed += 1;
                if let Some(twin) = prev_owner {
                    self.set_peer_online(twin, false);
                }
            }
        }
        Ok(report)
    }

    /// Reads the stored head `Record` for a local or replicated object from the shared `SqliteStore`.
    ///
    /// # Errors
    ///
    /// Returns an error if reading or decoding the stored record fails.
    pub fn record(&self, dest: &Destination) -> Result<Option<Record>> {
        let Some(bytes) = RecordStore::record(&*self.store, dest)? else {
            return Ok(None);
        };
        Ok(Some(Record::accept(&bytes, dest)?))
    }

    /// Builds the Dafrion Studio #415 multi-twin snapshot from the local `OwnerService`,
    /// replicated foreign records, and reference index in the shared `SqliteStore`.
    ///
    /// # Errors
    ///
    /// Returns an error if reading from `SQLite` or decoding stored records fails.
    pub fn snapshot(&self) -> Result<MultiTwinSnapshot> {
        let mut local_objects = Vec::new();
        let mut relationships = Vec::new();
        let mut seen_rels = BTreeSet::new();
        let mut local_dests = BTreeSet::new();

        for stored in self.keys.load_object_keys()? {
            local_dests.insert(stored.destination);
            let Some(record) = self.record(&stored.destination)? else {
                continue;
            };
            if stored.is_relationship {
                seen_rels.insert(stored.destination);
                relationships.push(self.build_relationship_snapshot(&stored.destination, &record)?);
            } else {
                local_objects.push(self.build_object_snapshot(
                    &stored.destination,
                    &record,
                    &stored.label,
                )?);
            }
        }

        let foreign_twins =
            self.collect_foreign_twins(&local_dests, &mut seen_rels, &mut relationships)?;

        let mut query_targets: Vec<Destination> = local_dests.iter().copied().collect();
        query_targets.extend(self.discovered_objects());
        self.collect_referenced_relationships(&query_targets, &mut seen_rels, &mut relationships)?;

        Ok(MultiTwinSnapshot {
            local_twin: LocalTwinSnapshot {
                twin_id: twin_iri(&self.twin_id),
                label: self.label.clone(),
                objects: local_objects,
            },
            foreign_twins,
            relationships,
        })
    }

    fn collect_foreign_twins(
        &self,
        local_dests: &BTreeSet<Destination>,
        seen_rels: &mut BTreeSet<Destination>,
        relationships: &mut Vec<RelationshipSnapshot>,
    ) -> Result<Vec<ForeignTwinSnapshot>> {
        let mut foreign_by_twin: BTreeMap<Destination, Vec<ObjectSnapshot>> = BTreeMap::new();
        let mut unknown_owner_objects = Vec::new();

        for dest in self.discovered_objects() {
            if local_dests.contains(&dest) {
                continue;
            }
            let Some(record) = self.record(&dest)? else {
                continue;
            };
            if self.is_relationship_record(&dest, &record)? {
                if seen_rels.insert(dest) {
                    relationships.push(self.build_relationship_snapshot(&dest, &record)?);
                }
                continue;
            }
            let fallback_label = object_iri(&dest);
            let obj_snap = self.build_object_snapshot(&dest, &record, &fallback_label)?;
            if let Some(stmt) = record.statement() {
                foreign_by_twin
                    .entry(stmt.twin().hash())
                    .or_default()
                    .push(obj_snap);
            } else {
                unknown_owner_objects.push(obj_snap);
            }
        }

        let online_map = self
            .peer_online
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();

        let mut foreign_twins: Vec<ForeignTwinSnapshot> = foreign_by_twin
            .into_iter()
            .map(|(twin_id, objects)| {
                let label = self
                    .keys
                    .twin_label_for(&twin_id)
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| twin_iri(&twin_id));
                let online = online_map.get(&twin_id).copied().unwrap_or(true);
                ForeignTwinSnapshot {
                    twin_id: twin_iri(&twin_id),
                    label,
                    online,
                    objects,
                }
            })
            .collect();

        if !unknown_owner_objects.is_empty() {
            foreign_twins.push(ForeignTwinSnapshot {
                twin_id: "unknown".into(),
                label: "Unknown Owner".into(),
                online: false,
                objects: unknown_owner_objects,
            });
        }
        Ok(foreign_twins)
    }

    fn collect_referenced_relationships(
        &self,
        query_targets: &[Destination],
        seen_rels: &mut BTreeSet<Destination>,
        relationships: &mut Vec<RelationshipSnapshot>,
    ) -> Result<()> {
        for &target in query_targets {
            let mut after = None;
            loop {
                let query = Query {
                    after,
                    ..Query::new(target)
                };
                let ids = self.store.referring(&query, MAX_REFERENCES)?;
                let count = ids.len();
                for rel_dest in &ids {
                    if !seen_rels.insert(*rel_dest) {
                        continue;
                    }
                    if let Some(record) = self.record(rel_dest)? {
                        relationships.push(self.build_relationship_snapshot(rel_dest, &record)?);
                    }
                }
                if count < MAX_REFERENCES {
                    break;
                }
                after = ids.last().copied();
                if after.is_none() {
                    break;
                }
            }
        }
        Ok(())
    }

    /// Stops all background services and drops the node so TCP sockets close cleanly.
    pub async fn stop(self) {
        for service in self.services {
            service.abort();
            let _ = service.await;
        }
        drop((
            self.outbox,
            self.owners,
            self.store,
            self.keys,
            self.transport,
        ));
    }

    async fn publish_entity(&self, body: EntityBody, label: &str) -> Result<Destination> {
        let cbor_body = body.to_cbor_map()?;
        let type_iri = body.type_iri.clone();
        let (obj_priv, dest) =
            self.keys
                .create_object_key(&type_iri, label, false, system_clock())?;
        let obj_signer = SigningIdentity::from_private_bytes(&obj_priv.to_private_key_bytes());
        let genesis = Revision::sign(&obj_signer, dest, None, &type_iri, cbor_body)?;
        let statement = OwnerStatement::issue(&obj_signer, &self.twin_signing, system_clock());
        let mut owner = Owner::create_object(obj_signer, vec![genesis], self.store.clone())?;
        owner.set_statement(Some(statement))?;
        cache_entity_meta(&self.keys, &dest, &body)?;
        self.owners.add(owner);
        let registered = object::register(&self.transport, &obj_priv).await;
        self.announce_paced(&registered).await;
        Ok(dest)
    }

    async fn publish_relationship(&self, rel: Relationship, label: &str) -> Result<Destination> {
        let meta = CachedRelationshipMeta {
            iri: String::new(),
            type_iri: rel.kind.clone(),
            source: object_iri(&rel.source),
            destination: object_iri(&rel.destination),
            source_role: rel.source_role.clone().unwrap_or_default(),
            destination_role: rel.destination_role.clone().unwrap_or_default(),
        };
        let (obj_priv, dest) =
            self.keys
                .create_object_key(RELATIONSHIP, label, true, system_clock())?;
        let obj_signer = SigningIdentity::from_private_bytes(&obj_priv.to_private_key_bytes());
        let genesis = Revision::sign(&obj_signer, dest, None, RELATIONSHIP, rel.into_body())?;
        let statement = OwnerStatement::issue(&obj_signer, &self.twin_signing, system_clock());
        let mut owner = Owner::create_object(obj_signer, vec![genesis], self.store.clone())?;
        owner.set_statement(Some(statement))?;
        let meta = CachedRelationshipMeta {
            iri: object_iri(&dest),
            ..meta
        };
        self.keys.save_relationship_meta(&dest, &meta)?;
        self.owners.add(owner);
        let registered = object::register(&self.transport, &obj_priv).await;
        self.announce_paced(&registered).await;
        self.enqueue_outbox(dest);
        Ok(dest)
    }

    fn cache_record_metadata(&self, dest: &Destination, record: &Record) -> Result<()> {
        let rev = record.revision();
        if let Some(Relation::Relationship(rel)) = rev.relation() {
            let meta = CachedRelationshipMeta {
                iri: object_iri(dest),
                type_iri: rel.kind,
                source: object_iri(&rel.source),
                destination: object_iri(&rel.destination),
                source_role: rel.source_role.unwrap_or_default(),
                destination_role: rel.destination_role.unwrap_or_default(),
            };
            self.keys.save_relationship_meta(dest, &meta)?;
        } else if let Some(body_map) = &rev.body
            && let Ok(body) = EntityBody::from_cbor_map(body_map)
        {
            cache_entity_meta(&self.keys, dest, &body)?;
        }
        Ok(())
    }

    fn build_object_snapshot(
        &self,
        dest: &Destination,
        record: &Record,
        fallback_label: &str,
    ) -> Result<ObjectSnapshot> {
        let rev = record.revision();
        let withdrawn = rev.is_withdrawal();
        if let Some(body_map) = &rev.body
            && let Ok(body) = EntityBody::from_cbor_map(body_map)
        {
            return Ok(ObjectSnapshot {
                iri: object_iri(dest),
                type_iri: body.type_iri.clone(),
                label: body.name.clone(),
                properties: body.to_properties_map(),
                withdrawn,
            });
        }
        // Fallback to cached metadata (used for withdrawn objects).
        if let Some(meta) = self.keys.load_entity_meta(dest)? {
            let properties: BTreeMap<String, serde_json::Value> =
                serde_json::from_str(&meta.properties_json).unwrap_or_default();
            return Ok(ObjectSnapshot {
                iri: object_iri(dest),
                type_iri: meta.type_iri,
                label: meta.label,
                properties,
                withdrawn,
            });
        }
        Ok(ObjectSnapshot {
            iri: object_iri(dest),
            type_iri: rev.type_iri.clone(),
            label: fallback_label.to_owned(),
            properties: BTreeMap::new(),
            withdrawn,
        })
    }

    fn build_relationship_snapshot(
        &self,
        dest: &Destination,
        record: &Record,
    ) -> Result<RelationshipSnapshot> {
        let rev = record.revision();
        let withdrawn = rev.is_withdrawal();
        // Missing or conflicting OwnerStatements yield unknown ownership (None).
        let owner_twin = record.statement().map(|s| twin_iri(&s.twin().hash()));
        if let Some(Relation::Relationship(rel)) = rev.relation() {
            return Ok(RelationshipSnapshot {
                iri: object_iri(dest),
                type_iri: rel.kind,
                source: object_iri(&rel.source),
                destination: object_iri(&rel.destination),
                source_role: rel.source_role.unwrap_or_default(),
                destination_role: rel.destination_role.unwrap_or_default(),
                owner_twin,
                withdrawn,
            });
        }
        if let Some(meta) = self.keys.load_relationship_meta(dest)? {
            return Ok(RelationshipSnapshot {
                iri: meta.iri,
                type_iri: meta.type_iri,
                source: meta.source,
                destination: meta.destination,
                source_role: meta.source_role,
                destination_role: meta.destination_role,
                owner_twin,
                withdrawn,
            });
        }
        Ok(RelationshipSnapshot {
            iri: object_iri(dest),
            type_iri: rev.type_iri.clone(),
            source: String::new(),
            destination: String::new(),
            source_role: String::new(),
            destination_role: String::new(),
            owner_twin,
            withdrawn,
        })
    }

    fn is_relationship_record(&self, dest: &Destination, record: &Record) -> Result<bool> {
        if record.revision().type_iri == RELATIONSHIP {
            return Ok(true);
        }
        Ok(self.keys.load_relationship_meta(dest)?.is_some())
    }

    fn cached_owner_twin(&self, dest: &Destination) -> Option<Destination> {
        self.record(dest)
            .ok()
            .flatten()
            .and_then(|r| r.statement().map(|s| s.twin().hash()))
    }

    fn set_peer_online(&self, twin: Destination, online: bool) {
        self.peer_online
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(twin, online);
    }
}

fn apply_entity_update(body: &mut EntityBody, updates: EntityUpdate) -> Result<bool> {
    let mut name_changed = false;
    if let Some(name) = updates.name {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(AdapterError::Validation("name must not be empty".into()));
        }
        name_changed = trimmed != body.name;
        trimmed.clone_into(&mut body.name);
    }
    if let Some(description) = updates.description {
        body.description = description
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
    }
    if let Some(asset_type) = updates.asset_type {
        if body.type_iri != TYPE_ASSET {
            return Err(AdapterError::Validation(
                "asset_type is only valid for Asset".into(),
            ));
        }
        let trimmed = asset_type.trim();
        if trimmed.is_empty() {
            return Err(AdapterError::Validation(
                "asset_type must not be empty".into(),
            ));
        }
        body.asset_type = Some(trimmed.to_owned());
    }
    if let Some(asset_status) = updates.asset_status {
        if body.type_iri != TYPE_ASSET {
            return Err(AdapterError::Validation(
                "asset_status is only valid for Asset".into(),
            ));
        }
        let parsed = asset_status.trim().parse::<AssetStatus>()?;
        body.asset_status = Some(parsed);
    }
    if let Some(quantity) = updates.quantity {
        if body.type_iri != TYPE_ASSET {
            return Err(AdapterError::Validation(
                "quantity is only valid for Asset".into(),
            ));
        }
        body.quantity = quantity
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
    }
    if let Some(unit) = updates.unit {
        if body.type_iri != TYPE_ASSET {
            return Err(AdapterError::Validation(
                "unit is only valid for Asset".into(),
            ));
        }
        body.unit = unit.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    }
    if let Some(mission_status) = updates.mission_status {
        if body.type_iri != TYPE_MISSION {
            return Err(AdapterError::Validation(
                "mission_status is only valid for Mission".into(),
            ));
        }
        let trimmed = mission_status.trim();
        if trimmed.is_empty() {
            return Err(AdapterError::Validation(
                "mission_status must not be empty".into(),
            ));
        }
        body.mission_status = Some(trimmed.to_owned());
    }
    Ok(name_changed)
}

fn cache_entity_meta(keys: &KeyStore, dest: &Destination, body: &EntityBody) -> Result<()> {
    let properties_json = serde_json::to_string(&body.to_properties_map())?;
    keys.save_entity_meta(
        dest,
        &CachedEntityMeta {
            type_iri: body.type_iri.clone(),
            label: body.name.clone(),
            properties_json,
        },
    )
}

fn spawn_announce_listener(
    mut rx: broadcast::Receiver<rns_transport::transport::AnnounceEvent>,
    owners: Arc<OwnerService>,
    keys: Arc<KeyStore>,
    discovered: Arc<StdMutex<BTreeSet<Destination>>>,
    local_dests: BTreeSet<Destination>,
) -> JoinHandle<()> {
    let expected_name_hash: [u8; 10] = sha256(RDO_OBJECT_FULL_NAME.as_bytes())[..10]
        .try_into()
        .expect("10-byte name hash");

    tokio::spawn(async move {
        loop {
            let event = match rx.recv().await {
                Ok(ev) => ev,
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            };
            if event.name_hash != expected_name_hash {
                continue;
            }
            let desc = event.destination.lock().await.desc;
            let Ok(object_addr): std::result::Result<Destination, _> =
                desc.address_hash.as_slice().try_into()
            else {
                continue;
            };
            if local_dests.contains(&object_addr) || owners.owner(&object_addr).is_some() {
                continue;
            }
            let pub_id = public_identity(&desc.identity);
            if rdo_core::object::bind(pub_id, &object_addr, &object_addr).is_err() {
                log::warn!(
                    "r3akt-rdo: ignoring invalid rdo.object announce for {}",
                    object_iri(&object_addr)
                );
                continue;
            }
            let inserted = discovered
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(object_addr);
            if inserted && let Err(err) = keys.record_discovered(&object_addr, system_clock()) {
                log::warn!("r3akt-rdo: failed to persist discovered object: {err}");
            }
        }
    })
}

/// Time left before the next announce may be sent, or `None` once the interval has expired.
fn announce_wait(elapsed: Duration) -> Option<Duration> {
    MIN_ANNOUNCE_INTERVAL.checked_sub(elapsed)
}

fn random_request_id() -> [u8; 16] {
    use rand_core::{OsRng, RngCore};
    let mut id = [0u8; 16];
    OsRng.fill_bytes(&mut id);
    id
}

/// Derives the `rdo.object` `ObjectIdentity` for a `PrivateIdentity`.
#[must_use]
pub fn object_destination(identity: &PrivateIdentity) -> Destination {
    let signing = SigningIdentity::from_private_bytes(&identity.to_private_key_bytes());
    ObjectIdentity::new(signing.public()).destination()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn announce_wait_handles_an_expired_interval() {
        let tick = Duration::from_millis(1);
        assert_eq!(announce_wait(Duration::ZERO), Some(MIN_ANNOUNCE_INTERVAL));
        assert_eq!(announce_wait(Duration::from_millis(599)), Some(tick));
        assert_eq!(announce_wait(MIN_ANNOUNCE_INTERVAL), Some(Duration::ZERO));
        assert_eq!(announce_wait(MIN_ANNOUNCE_INTERVAL + tick), None);
        assert_eq!(announce_wait(Duration::MAX), None);
    }
}
