//! Closed-Fabric RDO node runtime wrapping `OwnerService`, `RecordService`,
//! `ReferenceService`, `Outbox`, announce discovery, and `RecordFetch` refresh.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Bound;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rdo_core::batch::Outcome;
use rdo_core::cbor::Value;
use rdo_core::identity::sha256;
use rdo_core::relation::RELATIONSHIP;
use rdo_core::rns::offers::{Delivery, Outbox};
use rdo_core::rns::records::{FetchLimits, RecordFetch, RecordService};
use rdo_core::rns::references::ReferenceService;
use rdo_core::rns::{
    DEFAULT_MAX_ACTIVE_OWNERS, KeyProvider, LazyOwnerConfig, OwnerMemoryStats, OwnerService,
    RdoDestinationResolver, call, object, public_identity, system_clock,
};
use rdo_core::{
    BoundedOwnerStore, DEFAULT_HISTORY_WINDOW, Destination, Digest, ObjectIdentity, OpResult,
    Owner, OwnerStatement, Policy, PublicIdentity, Record, RecordStore, Relation, Relationship,
    Request, Revision, SigningIdentity, SqliteStore, Status,
};
use rns_transport::hash::AddressHash;
use rns_transport::identity::PrivateIdentity;
use rns_transport::iface::InterfaceSharedConfig;
use rns_transport::iface::tcp_client::{TcpClient, TcpRuntimeStatusHandle};
use rns_transport::transport::{
    LazyDestinationConfig, LazyDestinationStats, Transport, TransportConfig,
};
use tokio::sync::{Mutex, Notify, broadcast, mpsc};
use tokio::task::JoinHandle;

use crate::changelog::{CHANGELOG_FILE, ChangeEvent, ChangeLog, ChangeLogEntry};
use crate::codec::{
    AssetStatus, EntityBody, TYPE_ASSET, TYPE_MISSION, TYPE_ORGANIZATION,
    assigned_asset_relationship, object_iri, owned_by_relationship, twin_iri,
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
/// Extra margin past a Unix second boundary so Reticulum's 1-second `random_blob`
/// timebase strictly advances before the next announce for the same destination.
const ANNOUNCE_SECOND_GUARD: Duration = Duration::from_millis(20);
/// Short coalescing window after a foreign `rdo.object` announce before fetching.
const ANNOUNCE_FETCH_DEBOUNCE: Duration = Duration::from_millis(50);
/// Brief pause after TCP connect/reconnect before re-announcing or refreshing.
const RECONNECT_SETTLE_DELAY: Duration = Duration::from_millis(200);
/// Poll interval while waiting for the initial TCP backbone connection.
const CONNECT_POLL_INTERVAL: Duration = Duration::from_millis(100);
/// Capacity of the TCP reconnect notification channel.
const RECONNECT_CHANNEL_CAPACITY: usize = 16;
const RDO_OBJECT_FULL_NAME: &str = "rdo.object";
/// Known foreign objects that one refresh fetches again. A Twin with more takes several rounds,
/// so that refreshing 100,000 objects does not keep the Fabric and every core busy.
const REFRESH_SHARE: usize = 2048;
/// Room for the replicas of some 100,000 objects of each peer; the default holds about 12,000.
const REPLICA_LIMITS: rdo_core::store::ReplicaLimits = rdo_core::store::ReplicaLimits {
    per_sender: 256 * 1024 * 1024,
    total: 1024 * 1024 * 1024,
};

/// A stored record as a snapshot shows it; an object with the Twin that owns it, if known.
#[derive(Clone)]
enum SnapshotEntry {
    Object(ObjectSnapshot, Option<Destination>),
    Relationship(RelationshipSnapshot),
}

/// What `rdo.db` holds at one moment.
struct Stored {
    /// Each record's hash, which changes with it.
    stamps: HashMap<Destination, u64>,
    /// Each target with a relationship that names it.
    references: Vec<(Destination, Destination)>,
}

fn lock<T>(mutex: &StdMutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Configuration for starting an [`RdoNode`].
#[derive(Clone)]
pub struct RdoNodeConfig {
    /// Human-readable label for this Twin (persisted on first initialization).
    pub label: String,
    /// Directory containing `rdo.db` (shared `SqliteStore`) and `keys.db` (`KeyStore`).
    pub data_dir: PathBuf,
    /// Optional TCP relay hub address (e.g., `"127.0.0.1:4242"`).
    pub hub_addr: Option<String>,
    /// Optional Reticulum IFAC network name applied to the backbone TCP client interface.
    pub network_name: Option<String>,
    /// Optional Reticulum IFAC network passphrase applied to the backbone TCP client interface.
    pub network_passphrase: Option<String>,
    /// Closed-Fabric peer Twin public identities permitted to read, lookup, and offer.
    pub peers: Vec<PublicIdentity>,
    /// Optional human-readable labels for peer Twin public identities (persisted in `keys.db`).
    pub peer_labels: Vec<(PublicIdentity, String)>,
    /// Timeout used for path resolution, Link opens, batch reads, and offers.
    pub timeout: Duration,
    /// Maximum number of lazily activated destinations and owners kept resident.
    pub active_cap: usize,
    /// Number of trailing revisions kept resident per lazily activated owner (`>= 1`).
    pub history_window: usize,
    /// Whether incoming foreign `rdo.object` announces trigger an immediate fetch.
    pub fetch_on_announce: bool,
    /// Optional periodic check interval for missed announces (`None` disables periodic polling).
    pub refresh_interval: Option<Duration>,
}

impl std::fmt::Debug for RdoNodeConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RdoNodeConfig")
            .field("label", &self.label)
            .field("data_dir", &self.data_dir)
            .field("hub_addr", &self.hub_addr)
            .field("network_name", &self.network_name)
            .field(
                "network_passphrase",
                &self.network_passphrase.as_ref().map(|_| "[REDACTED]"),
            )
            .field("peers", &self.peers)
            .field("peer_labels", &self.peer_labels)
            .field("timeout", &self.timeout)
            .field("active_cap", &self.active_cap)
            .field("history_window", &self.history_window)
            .field("fetch_on_announce", &self.fetch_on_announce)
            .field("refresh_interval", &self.refresh_interval)
            .finish()
    }
}

impl RdoNodeConfig {
    /// Creates a node configuration with default timeouts, lazy residency bounds, and no initial peers.
    #[must_use]
    pub fn new(label: impl Into<String>, data_dir: impl Into<PathBuf>) -> Self {
        Self {
            label: label.into(),
            data_dir: data_dir.into(),
            hub_addr: None,
            network_name: None,
            network_passphrase: None,
            peers: Vec::new(),
            peer_labels: Vec::new(),
            timeout: DEFAULT_TIMEOUT,
            active_cap: DEFAULT_MAX_ACTIVE_OWNERS,
            history_window: DEFAULT_HISTORY_WINDOW,
            fetch_on_announce: true,
            refresh_interval: None,
        }
    }

    /// Returns `true` when IFAC network access control credentials are configured.
    #[must_use]
    pub const fn has_ifac(&self) -> bool {
        self.network_name.is_some() || self.network_passphrase.is_some()
    }
}

/// Closed-Fabric access policy:
/// - `may_read`, `may_read_reference`, `may_offer`: authenticated local owner or closed-network peers.
/// - `may_propose`, `may_withdraw`: authenticated local owner ONLY.
pub struct ClosedFabricPolicy {
    local_owner: PublicIdentity,
    peers: RwLock<BTreeSet<[u8; 64]>>,
    rejected_writes: AtomicU64,
    changelog: Option<Arc<ChangeLog>>,
    store: Option<Arc<SqliteStore>>,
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
            rejected_writes: AtomicU64::new(0),
            changelog: None,
            store: None,
        }
    }

    pub(crate) fn with_rejection_log(
        mut self,
        changelog: Arc<ChangeLog>,
        store: Arc<SqliteStore>,
    ) -> Self {
        self.changelog = Some(changelog);
        self.store = Some(store);
        self
    }

    /// Adds a peer Twin public identity to the closed Fabric network.
    pub fn allow_peer(&self, peer: PublicIdentity) {
        self.peers
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(peer.0);
    }

    /// Returns the number of `PROPOSE` and `WITHDRAW` requests rejected by this policy.
    #[must_use]
    pub fn rejected_writes_count(&self) -> u64 {
        self.rejected_writes.load(Ordering::Relaxed)
    }

    fn is_member(&self, who: &PublicIdentity) -> bool {
        self.peers
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&who.0)
    }

    fn head_revision(&self, object: &Destination) -> Option<Digest> {
        let store = self.store.as_ref()?;
        let bytes = RecordStore::record(&**store, object).ok().flatten()?;
        Record::accept(&bytes, object).ok().map(|r| r.revision().id)
    }

    fn record_rejection(&self, op: &str, initiator: &PublicIdentity, object: &Destination) {
        if let Some(changelog) = &self.changelog {
            let head = self.head_revision(object);
            let initiator_iri = twin_iri(&initiator.hash());
            changelog.record_or_warn(
                ChangeEvent::RequestRejected,
                object,
                head,
                None,
                Some(format!(
                    "{op} rejected: NOT_AUTHORIZED from {initiator_iri}"
                )),
            );
        }
    }
}

impl Policy for ClosedFabricPolicy {
    fn may_read(&self, initiator: &PublicIdentity, _object: &Destination) -> bool {
        self.is_member(initiator)
    }

    fn may_propose(&self, initiator: &PublicIdentity, object: &Destination) -> bool {
        let allowed = *initiator == self.local_owner;
        if !allowed {
            self.rejected_writes.fetch_add(1, Ordering::Relaxed);
            self.record_rejection("propose", initiator, object);
        }
        allowed
    }

    fn may_withdraw(&self, initiator: &PublicIdentity, object: &Destination) -> bool {
        let allowed = *initiator == self.local_owner;
        if !allowed {
            self.rejected_writes.fetch_add(1, Ordering::Relaxed);
            self.record_rejection("withdraw", initiator, object);
        }
        allowed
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

/// Per-node and per-destination announce pacing state.
///
/// Reticulum encodes each announce's `random_blob` timestamp at 1-second Unix
/// resolution and relays drop subsequent announces for the same destination
/// when `announce_emitted == path_emitted` (`should_replace_path_with_policy`).
/// Recording the last emitted Unix second per destination ensures consecutive
/// announces for the same object land in strictly increasing seconds.
#[derive(Default)]
struct AnnouncePacer {
    last_at: Option<Instant>,
    /// Bounded to entries within the trailing 2 seconds (pruned on every announce).
    last_sec_by_dest: HashMap<Destination, u64>,
}

fn duration_until_next_unix_second() -> Duration {
    let subsec = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(Duration::ZERO, |elapsed| {
            Duration::from_nanos(u64::from(elapsed.subsec_nanos()))
        });
    Duration::from_secs(1)
        .saturating_sub(subsec)
        .saturating_add(ANNOUNCE_SECOND_GUARD)
}

/// Shared synchronization, announce, and replica-refresh state used by [`RdoNode`]
/// and its background sync/reconnect tasks.
struct NodeSync {
    twin_identity: PrivateIdentity,
    timeout: Duration,
    keys: Arc<KeyStore>,
    store: Arc<SqliteStore>,
    changelog: Arc<ChangeLog>,
    transport: Arc<Transport>,
    /// Announced since the last refresh.
    fresh: Arc<StdMutex<BTreeSet<Destination>>>,
    /// Wakes the background sync task when a foreign `rdo.object` announce arrives.
    announce_notify: Arc<Notify>,
    /// Known foreign `rdo.object` destinations.
    discovered: Arc<StdMutex<BTreeSet<Destination>>>,
    /// Where the last periodic refresh stopped in `discovered`.
    last_refreshed: StdMutex<Option<Destination>>,
    /// Serializes concurrent `refresh_objects` calls across manual and background tasks.
    refresh_lock: Mutex<()>,
    /// Enforces minimum spacing between consecutive announces from this node and
    /// strictly increasing Unix seconds per destination.
    announce_pacer: Mutex<AnnouncePacer>,
    peer_online: StdMutex<BTreeMap<Destination, bool>>,
    online_changes: AtomicU64,
}

impl NodeSync {
    fn discovered_objects(&self) -> Vec<Destination> {
        lock(&self.discovered).iter().copied().collect()
    }

    fn drain_fresh(&self) -> Vec<Destination> {
        std::mem::take(&mut *lock(&self.fresh))
            .into_iter()
            .collect()
    }

    fn record(&self, dest: &Destination) -> Result<Option<Record>> {
        let Some(bytes) = RecordStore::record(&*self.store, dest)? else {
            return Ok(None);
        };
        Ok(Some(Record::accept(&bytes, dest)?))
    }

    fn cached_owner_twin(&self, dest: &Destination) -> Option<Destination> {
        self.record(dest)
            .ok()
            .flatten()
            .and_then(|r| r.statement().map(|s| s.twin().hash()))
    }

    fn set_peer_online(&self, twin: Destination, online: bool) {
        if lock(&self.peer_online).insert(twin, online) != Some(online) {
            self.online_changes.fetch_add(1, Ordering::Relaxed);
        }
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

    async fn reannounce_all(&self) -> Result<()> {
        for stored in self.keys.load_object_keys()? {
            let obj_identity = stored.to_private_identity()?;
            self.announce_ephemeral(&obj_identity).await;
        }
        Ok(())
    }

    async fn announce_ephemeral(&self, obj_identity: &PrivateIdentity) {
        let registered = object::register(&self.transport, obj_identity).await;
        self.announce_paced(&registered).await;
        let addr = registered.lock().await.desc.address_hash;
        self.transport.deregister_destination(&addr).await;
    }

    async fn announce_paced(
        &self,
        destination: &Arc<Mutex<rns_transport::destination::SingleInputDestination>>,
    ) {
        let dest: Option<Destination> = destination
            .lock()
            .await
            .desc
            .address_hash
            .as_slice()
            .try_into()
            .ok();
        let mut pacer = self.announce_pacer.lock().await;
        if let Some(remaining) = pacer.last_at.and_then(|prev| announce_wait(prev.elapsed())) {
            tokio::time::sleep(remaining).await;
        }
        // Reticulum relays compare the 1-second Unix timebase inside `random_blob`
        // (`announce_emitted > path_emitted`); two announces for the same object in
        // the same second cause the relay to drop the update silently.
        if let Some(dest) = dest
            && let Some(&prev_sec) = pacer.last_sec_by_dest.get(&dest)
        {
            while system_clock() <= prev_sec {
                tokio::time::sleep(duration_until_next_unix_second()).await;
            }
        }
        self.transport.send_announce(destination, None).await;
        let now_sec = system_clock();
        pacer.last_at = Some(Instant::now());
        let cutoff = now_sec.saturating_sub(2);
        pacer.last_sec_by_dest.retain(|_, &mut sec| sec >= cutoff);
        if let Some(dest) = dest {
            pacer.last_sec_by_dest.insert(dest, now_sec);
        }
    }

    fn next_refresh_targets(&self) -> Vec<Destination> {
        let mut targets = std::mem::take(&mut *lock(&self.fresh));
        let known = lock(&self.discovered);
        let mut last = lock(&self.last_refreshed);
        let after = last.map_or(Bound::Unbounded, Bound::Excluded);
        let turn = known.range((after, Bound::Unbounded)).chain(known.iter());
        for dest in turn.take(REFRESH_SHARE.min(known.len())) {
            targets.insert(*dest);
            *last = Some(*dest);
        }
        targets.into_iter().collect()
    }

    async fn refresh_foreign_objects(&self) -> Result<RefreshReport> {
        let targets = self.next_refresh_targets();
        self.refresh_objects(targets).await
    }

    async fn refresh_objects(
        &self,
        targets: impl IntoIterator<Item = Destination>,
    ) -> Result<RefreshReport> {
        let targets: Vec<Destination> = targets.into_iter().collect();
        if targets.is_empty() {
            return Ok(RefreshReport::default());
        }
        let _guard = self.refresh_lock.lock().await;
        let mut report = RefreshReport::default();
        let mut by_owner: BTreeMap<Destination, Vec<Destination>> = BTreeMap::new();
        let mut groups = Vec::new();
        for dest in targets {
            if matches!(BoundedOwnerStore::exists(&*self.store, &dest), Ok(true)) {
                continue;
            }
            match self.cached_owner_twin(&dest) {
                Some(owner) => by_owner.entry(owner).or_default().push(dest),
                None => groups.push((None, vec![dest])),
            }
        }
        groups.extend(
            by_owner
                .into_iter()
                .map(|(owner, objects)| (Some(owner), objects)),
        );
        for (owner, objects) in groups {
            self.refresh_group(owner, objects, &mut report).await?;
        }
        Ok(report)
    }

    async fn refresh_group(
        &self,
        owner: Option<Destination>,
        objects: Vec<Destination>,
        report: &mut RefreshReport,
    ) -> Result<()> {
        let limits = FetchLimits {
            timeout: self.timeout,
            ..FetchLimits::default()
        };
        let first = objects[0];
        let mut fetch = RecordFetch::new(objects);
        let opened = async {
            let resolved = object::resolve(&self.transport, &first, self.timeout).await?;
            object::open_link(
                &self.transport,
                &self.twin_identity,
                &resolved,
                self.timeout,
            )
            .await
        };
        let mut reached = false;
        if let Ok(link) = opened.await {
            let stored = loop {
                match fetch.next(&self.transport, &link, &limits).await {
                    Ok(Some(items)) => {
                        reached = true;
                        if let Err(error) = self.store_fetched(items, report) {
                            break Err(error);
                        }
                    }
                    Ok(None) => break Ok(()),
                    Err(_) => {
                        reached = false;
                        break Ok(());
                    }
                }
            };
            let _ = self.transport.teardown_link(&link).await;
            stored?;
        }
        report.failed += fetch.remaining();
        if !reached && let Some(owner) = owner {
            self.set_peer_online(owner, false);
        }
        Ok(())
    }

    fn keep_fetched_record(&self, dest: Destination, record: &Record) -> Result<bool> {
        let owner_twin = record.statement().map(|s| s.twin().hash());
        let known = RecordStore::record(&*self.store, &dest)?;
        let encoded = record.encode();
        if known.as_deref() != Some(&encoded[..]) {
            let prev_rev = known
                .as_deref()
                .and_then(|bytes| Record::accept(bytes, &dest).ok())
                .map(|r| r.revision().id);
            let terms = rdo_core::store::Terms {
                sender: owner_twin.unwrap_or(dest),
                now: system_clock(),
                scope: rdo_core::store::Scope::Any,
                limits: REPLICA_LIMITS,
            };
            if self
                .store
                .keep(std::slice::from_ref(record), &terms)?
                .first()
                != Some(&true)
            {
                return Ok(false);
            }
            self.cache_record_metadata(&dest, record)?;
            let new_rev = record.revision().id;
            if prev_rev != Some(new_rev) {
                let detail = if record.revision().is_withdrawal() {
                    "withdrawn"
                } else {
                    "verified"
                };
                self.changelog.record_or_warn(
                    ChangeEvent::RevisionVerified,
                    &dest,
                    prev_rev,
                    Some(new_rev),
                    Some(detail.to_owned()),
                );
            }
        }
        Ok(true)
    }

    fn store_fetched(
        &self,
        items: Vec<(Destination, Outcome)>,
        report: &mut RefreshReport,
    ) -> Result<()> {
        for (dest, outcome) in items {
            // `RecordFetch` verified the key->dest binding, revision signature,
            // and any attached OwnerStatement via `Record::accept`.
            let Outcome::Record(record) = outcome else {
                report.failed += 1;
                continue;
            };
            let owner_twin = record.statement().map(|s| s.twin().hash());
            if !self.keep_fetched_record(dest, &record)? {
                report.failed += 1;
                continue;
            }
            report.fetched += 1;
            if record.revision().is_withdrawal() {
                report.withdrawn += 1;
            }
            if let Some(twin) = owner_twin {
                self.set_peer_online(twin, true);
            }
        }
        Ok(())
    }
}

/// Live RDO node running `OwnerService`, `RecordService`, `ReferenceService`, and `Outbox`.
pub struct RdoNode {
    label: String,
    twin_signing: SigningIdentity,
    twin_public: PublicIdentity,
    twin_id: Destination,
    history_window: usize,
    policy: Arc<ClosedFabricPolicy>,
    owners: Arc<OwnerService>,
    outbox: Mutex<Outbox>,
    pending_outbox: StdMutex<Vec<Destination>>,
    sync: Arc<NodeSync>,
    /// A second connection to `rdo.db`, only to see what changed there.
    watch: StdMutex<rusqlite::Connection>,
    /// Names this run of the node in [`RdoNode::snapshot_version`].
    run: [u8; 16],
    snapshot_entries: StdMutex<HashMap<Destination, (u64, SnapshotEntry)>>,
    services: Vec<JoinHandle<()>>,
}

impl RdoNode {
    /// Starts the node in lazy mode by default: subscribes to `rdo.object` announces, wires
    /// [`RdoDestinationResolver`] and [`OwnerService::with_lazy`] with bounded residency caps, and
    /// spawns all RDO services without eagerly loading or registering owned objects from `SQLite`.
    ///
    /// # Errors
    ///
    /// Returns an error if `SQLite` databases cannot be opened.
    pub async fn start(mut config: RdoNodeConfig) -> Result<Self> {
        std::fs::create_dir_all(&config.data_dir)?;
        let keys_path = config.data_dir.join("keys.db");
        let rdo_path = config.data_dir.join("rdo.db");
        let changelog_path = config.data_dir.join(CHANGELOG_FILE);

        let keys = Arc::new(KeyStore::open_or_create(&keys_path, &config.label)?);
        let store = Arc::new(SqliteStore::open(&rdo_path)?);
        for (peer, peer_label) in &config.peer_labels {
            keys.set_twin_label(&peer.hash(), peer_label)?;
        }
        let had_owned_at_start = !keys.load_object_keys()?.is_empty();
        let twin_identity = keys.twin_identity()?;
        let twin_signing = keys.twin_signing_identity();
        let twin_public = twin_signing.public();
        let twin_id = keys.twin_id();
        let label = keys.twin_label().to_owned();
        let changelog = Arc::new(ChangeLog::open(&changelog_path, twin_id, &label)?);

        let policy = Arc::new(
            ClosedFabricPolicy::new(twin_public, std::mem::take(&mut config.peers))
                .with_rejection_log(changelog.clone(), store.clone()),
        );
        // Client-only: transport forwarding is always disabled (never hosts a relay).
        let transport = Arc::new(Transport::new(TransportConfig::new(
            &label,
            &twin_identity,
            false,
        )));

        // Wire lazy destination resolution so owned objects activate on demand with bounded RAM.
        let resolver = Arc::new(RdoDestinationResolver::new(store.clone(), keys.clone()));
        transport.set_destination_resolver(
            resolver,
            LazyDestinationConfig {
                max_active_destinations: config.active_cap,
                ..LazyDestinationConfig::default()
            },
        );

        let backbone_monitor = if let Some(hub) = &config.hub_addr {
            Some(spawn_backbone_client(&transport, hub, &config).await?)
        } else {
            None
        };

        // Subscribe to announces BEFORE registering or announcing any object.
        let announce_rx = transport.recv_announces().await;

        let mut lazy_cfg = LazyOwnerConfig::new(store.clone(), keys.clone());
        lazy_cfg.max_active_owners = config.active_cap;
        lazy_cfg.history_window = config.history_window.max(1);
        let history_window = lazy_cfg.history_window;
        let owners = Arc::new(OwnerService::with_lazy(
            transport.clone(),
            policy.clone(),
            system_clock,
            lazy_cfg,
        ));

        let discovered_set: BTreeSet<Destination> = keys.load_discovered()?.into_iter().collect();
        let sync = Arc::new(NodeSync {
            twin_identity: twin_identity.clone(),
            timeout: config.timeout,
            keys,
            store,
            changelog,
            transport,
            fresh: Arc::new(StdMutex::new(BTreeSet::new())),
            announce_notify: Arc::new(Notify::new()),
            discovered: Arc::new(StdMutex::new(discovered_set)),
            last_refreshed: StdMutex::new(None),
            refresh_lock: Mutex::new(()),
            announce_pacer: Mutex::new(AnnouncePacer::default()),
            peer_online: StdMutex::new(BTreeMap::new()),
            online_changes: AtomicU64::new(0),
        });

        let watch = rusqlite::Connection::open(&rdo_path)?;
        let outbox = Outbox::new(owners.clone(), twin_identity);
        let services = spawn_node_services(
            &owners,
            &sync,
            announce_rx,
            backbone_monitor,
            had_owned_at_start,
            config.fetch_on_announce,
            config.refresh_interval,
        );

        Ok(Self {
            label,
            twin_signing,
            twin_public,
            twin_id,
            history_window,
            policy,
            owners,
            outbox: Mutex::new(outbox),
            pending_outbox: StdMutex::new(Vec::new()),
            sync,
            watch: StdMutex::new(watch),
            run: random_request_id(),
            snapshot_entries: StdMutex::new(HashMap::new()),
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

    /// Returns this node's Twin public key encoded as 128 lowercase hex characters.
    #[must_use]
    pub fn public_key_hex(&self) -> String {
        hex::encode(self.twin_public.0)
    }

    /// Returns this node's Twin label.
    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Returns point-in-time memory, residency, lease, and cache stats for [`OwnerService`].
    #[must_use]
    pub fn memory_stats(&self) -> OwnerMemoryStats {
        self.owners.memory_stats()
    }

    /// Returns the number of `PROPOSE` and `WITHDRAW` requests rejected by this node's policy.
    #[must_use]
    pub fn rejected_writes_count(&self) -> u64 {
        self.policy.rejected_writes_count()
    }

    /// Returns point-in-time lazy destination cache stats for the underlying `Transport`.
    #[must_use]
    pub fn lazy_destination_stats(&self) -> LazyDestinationStats {
        self.sync.transport.lazy_destination_stats()
    }

    /// Returns the filesystem path of this node's append-only `changelog.jsonl`.
    #[must_use]
    pub fn change_log_path(&self) -> &Path {
        self.sync.changelog.path()
    }

    /// Reads all persisted entries from this node's `changelog.jsonl`.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read or contains malformed JSON.
    pub fn read_change_log(&self) -> Result<Vec<ChangeLogEntry>> {
        ChangeLog::read_all(self.sync.changelog.path())
    }

    /// Returns a handle to the backing [`SqliteStore`].
    #[must_use]
    pub fn store(&self) -> &Arc<SqliteStore> {
        &self.sync.store
    }

    /// Returns a handle to the backing [`KeyStore`].
    #[must_use]
    pub fn keys(&self) -> &Arc<KeyStore> {
        &self.sync.keys
    }

    /// Returns a handle to the underlying `Transport`.
    #[must_use]
    pub fn transport(&self) -> &Arc<Transport> {
        &self.sync.transport
    }

    /// Grants a peer Twin read, reference-lookup, and offer permissions under the closed-Fabric policy.
    ///
    /// # Errors
    ///
    /// Returns an error if persisting the optional peer label fails.
    pub fn allow_peer(&self, peer: PublicIdentity, label: Option<&str>) -> Result<()> {
        self.policy.allow_peer(peer);
        if let Some(lbl) = label {
            self.sync.keys.set_twin_label(&peer.hash(), lbl)?;
        }
        Ok(())
    }

    /// Returns the currently discovered foreign `rdo.object` Destinations.
    #[must_use]
    pub fn discovered_objects(&self) -> Vec<Destination> {
        self.sync.discovered_objects()
    }

    /// Announces all locally owned objects again without leaving them pinned in transport RAM
    /// (useful after connecting to a newly started relay).
    ///
    /// # Errors
    ///
    /// Returns an error if loading persisted object keys fails.
    pub async fn reannounce_all(&self) -> Result<()> {
        self.sync.reannounce_all().await
    }

    async fn announce_ephemeral(&self, obj_identity: &PrivateIdentity) {
        self.sync.announce_ephemeral(obj_identity).await;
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

    /// Returns `true` if this node holds the key of `dest`, whether or not it is in memory.
    #[must_use]
    pub fn is_owned_locally(&self, dest: &Destination) -> bool {
        matches!(self.sync.keys.object_is_relationship(dest), Ok(Some(_)))
    }

    /// Returns `true` if `dest` is a locally owned relationship (including withdrawn ones).
    #[must_use]
    pub fn is_local_relationship(&self, dest: &Destination) -> bool {
        matches!(self.sync.keys.object_is_relationship(dest), Ok(Some(true)))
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
        outbox.deliver(self.sync.timeout).await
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
    /// Returns an error if reading the stored keys or records fails.
    pub fn local_organization(&self) -> Result<Option<Destination>> {
        for stored in self.sync.keys.load_object_keys()? {
            if stored.kind == TYPE_ORGANIZATION
                && let Some(record) = self.record(&stored.destination)?
                && !record.revision().is_withdrawal()
            {
                return Ok(Some(stored.destination));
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
        if self.is_local_relationship(&object_dest) {
            return Err(AdapterError::Validation("object is not an entity".into()));
        }
        let owners = self.owners.clone();
        let store = self.sync.store.clone();
        let history_window = self.history_window;
        let policy = self.policy.clone();
        let initiator = self.twin_public;
        let keys = self.sync.keys.clone();
        let changelog = self.sync.changelog.clone();
        let update_detail = format_entity_update_detail(&updates);

        let (version, obj_priv) = tokio::task::spawn_blocking(move || {
            let owner = open_local_owner(&owners, &store, &keys, history_window, &object_dest)?;
            let mut guard = owner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let head = guard.head().clone();
            let prev_head_id = head.id;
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
                prev_head_id,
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
            drop(guard);
            cache_entity_meta(&keys, &object_dest, &body)?;
            if name_changed {
                keys.update_object_label(&object_dest, &body.name)?;
            }
            let version = result
                .version
                .ok_or_else(|| AdapterError::Validation("applied result missing version".into()))?;
            let obj_priv = keys
                .load_object_private_identity(&object_dest)?
                .ok_or_else(|| AdapterError::UnknownObject(object_iri(&object_dest)))?;
            changelog.record_or_warn(
                ChangeEvent::ChangeMade,
                &object_dest,
                Some(prev_head_id),
                Some(version),
                Some(update_detail),
            );
            Ok((version, obj_priv))
        })
        .await??;

        self.announce_ephemeral(&obj_priv).await;
        Ok(version)
    }

    /// Updates the `asset_status` of a locally owned `Asset` via a signed successor revision.
    /// Works on pinned, cold, and previously evicted owned objects.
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
    /// Works on pinned, cold, and previously evicted owned objects.
    ///
    /// # Errors
    ///
    /// Returns an error if the object is unknown, already withdrawn, or rejected by policy.
    pub async fn withdraw_object(&self, object_dest: Destination) -> Result<Digest> {
        // A withdrawal has no body: snapshots then show what is cached here.
        if self.is_owned_locally(&object_dest)
            && let Some(record) = self.record(&object_dest)?
        {
            self.cache_record_metadata(&object_dest, &record)?;
        }
        let owners = self.owners.clone();
        let store = self.sync.store.clone();
        let keys = self.sync.keys.clone();
        let history_window = self.history_window;
        let policy = self.policy.clone();
        let initiator = self.twin_public;
        let changelog = self.sync.changelog.clone();

        let (version, is_rel, obj_priv) = tokio::task::spawn_blocking(move || {
            let owner = open_local_owner(&owners, &store, &keys, history_window, &object_dest)?;
            let mut guard = owner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let head = guard.head().clone();
            let prev_head_id = head.id;
            if head.is_withdrawal() {
                return Err(AdapterError::Withdrawn(object_iri(&object_dest)));
            }
            let is_rel = head.relation().is_some();
            let now = system_clock();
            let req = Request::withdraw(random_request_id(), object_dest, prev_head_id, now + 120);
            let encoded = guard
                .handle(Some(&initiator), &object_dest, &req.encode(), now, &*policy)
                .ok_or_else(|| AdapterError::Validation("owner dropped local withdraw".into()))?;
            let result = OpResult::decode(&encoded)?;
            if result.status != Status::Applied {
                return Err(AdapterError::OpStatus(result.status));
            }
            drop(guard);
            let version = result
                .version
                .ok_or_else(|| AdapterError::Validation("applied result missing version".into()))?;
            let obj_priv = keys
                .load_object_private_identity(&object_dest)?
                .ok_or_else(|| AdapterError::UnknownObject(object_iri(&object_dest)))?;
            changelog.record_or_warn(
                ChangeEvent::ChangeMade,
                &object_dest,
                Some(prev_head_id),
                Some(version),
                Some("withdraw".to_owned()),
            );
            Ok((version, is_rel, obj_priv))
        })
        .await??;

        self.announce_ephemeral(&obj_priv).await;
        if is_rel {
            self.enqueue_outbox(object_dest);
        }
        Ok(version)
    }

    async fn send_remote_request(
        &self,
        object_dest: Destination,
        req: &Request,
    ) -> Result<OpResult> {
        let resolved =
            object::resolve(&self.sync.transport, &object_dest, self.sync.timeout).await?;
        let link = object::open_link(
            &self.sync.transport,
            &self.sync.twin_identity,
            &resolved,
            self.sync.timeout,
        )
        .await?;
        let result = call(&self.sync.transport, &link, req, self.sync.timeout).await;
        let _ = self.sync.transport.teardown_link(&link).await;
        Ok(result?)
    }

    async fn load_or_fetch_record(&self, object_dest: Destination) -> Result<Record> {
        if let Some(record) = self.record(&object_dest)? {
            return Ok(record);
        }
        if let Some(record) = self.fetch_remote_record(object_dest).await? {
            return Ok(record);
        }
        Err(AdapterError::UnknownObject(object_iri(&object_dest)))
    }

    /// Sends a `Request::read` over the network to a remote object, exercising lazy destination
    /// resolution and lazy owner activation on the remote node.
    ///
    /// # Errors
    ///
    /// Returns an error if path resolution, Link establishment, or the RPC call fails.
    pub async fn read_remote(&self, object_dest: Destination) -> Result<OpResult> {
        let req = Request::read(random_request_id(), object_dest, system_clock() + 120);
        self.send_remote_request(object_dest, &req).await
    }

    /// Fetches a single foreign object's current head record via `RecordFetch`, verifies its
    /// signatures and `OwnerStatement`, and stores the replica in the shared `SqliteStore`.
    ///
    /// # Errors
    ///
    /// Returns an error if network resolution/fetch or local persistence fails.
    pub async fn fetch_remote_record(&self, object_dest: Destination) -> Result<Option<Record>> {
        let limits = FetchLimits {
            timeout: self.sync.timeout,
            ..FetchLimits::default()
        };
        let resolved =
            object::resolve(&self.sync.transport, &object_dest, self.sync.timeout).await?;
        let link = object::open_link(
            &self.sync.transport,
            &self.sync.twin_identity,
            &resolved,
            self.sync.timeout,
        )
        .await?;
        let mut fetch = RecordFetch::new([object_dest]);
        let batch = fetch.next(&self.sync.transport, &link, &limits).await;
        let _ = self.sync.transport.teardown_link(&link).await;
        let Some(items) = batch? else {
            return Ok(None);
        };
        for (item_dest, outcome) in items {
            if let Outcome::Record(record) = outcome {
                let owner_twin = record.statement().map(|s| s.twin().hash());
                if self.sync.keep_fetched_record(item_dest, &record)? {
                    if let Some(twin) = owner_twin {
                        self.sync.set_peer_online(twin, true);
                    }
                    return Ok(Some(*record));
                }
            }
        }
        Ok(None)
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
        let req = Request::propose(
            random_request_id(),
            object_dest,
            expected,
            body,
            system_clock() + 120,
        );
        let result = self.send_remote_request(object_dest, &req).await?;
        if result.status != Status::Applied {
            self.sync.changelog.record_or_warn(
                ChangeEvent::RequestRejected,
                &object_dest,
                Some(expected),
                None,
                Some(format!("remote propose rejected: {:?}", result.status)),
            );
        }
        Ok(result)
    }

    /// Applies an [`EntityUpdate`] patch to a replicated foreign entity and forwards the
    /// resulting `Request::propose` to the object's owner over RDO, returning the owner's
    /// [`OpResult`] verbatim.
    ///
    /// # Errors
    ///
    /// Returns an error if the object is unknown, not an entity, withdrawn, fails validation,
    /// or the owner cannot be reached over RDO.
    pub async fn propose_entity_update_remote(
        &self,
        object_dest: Destination,
        updates: EntityUpdate,
    ) -> Result<OpResult> {
        let record = self.load_or_fetch_record(object_dest).await?;
        let head = record.revision();
        if head.relation().is_some() || self.is_relationship_record(&object_dest, &record)? {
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
        apply_entity_update(&mut body, updates)?;
        let cbor_body = body.to_cbor_map()?;
        self.propose_remote(object_dest, head.id, cbor_body).await
    }

    /// Sends a `Request::withdraw` for a foreign object to its owner over RDO, returning the
    /// owner's [`OpResult`] verbatim.
    ///
    /// # Errors
    ///
    /// Returns an error if the object is unknown, already withdrawn, or the owner cannot be
    /// reached over RDO.
    pub async fn withdraw_remote(&self, object_dest: Destination) -> Result<OpResult> {
        let record = self.load_or_fetch_record(object_dest).await?;
        let head = record.revision();
        if head.is_withdrawal() {
            return Err(AdapterError::Withdrawn(object_iri(&object_dest)));
        }
        let expected = head.id;
        let req = Request::withdraw(
            random_request_id(),
            object_dest,
            expected,
            system_clock() + 120,
        );
        let result = self.send_remote_request(object_dest, &req).await?;
        if result.status != Status::Applied {
            self.sync.changelog.record_or_warn(
                ChangeEvent::RequestRejected,
                &object_dest,
                Some(expected),
                None,
                Some(format!("remote withdraw rejected: {:?}", result.status)),
            );
        }
        Ok(result)
    }

    /// Fetches the current head of every discovered foreign object via `RecordFetch`,
    /// verifies signatures and `OwnerStatement`s, and stores replicas in the shared
    /// `SqliteStore` using `Scope::Any`.
    ///
    /// # Errors
    ///
    /// Returns an error only if local persistence fails; unreachable peers increment `failed`.
    pub async fn refresh_foreign_objects(&self) -> Result<RefreshReport> {
        self.sync.refresh_foreign_objects().await
    }

    /// Fetches the current heads of `targets` and stores what changed. Objects of one owner
    /// share a Link, because the owner's node answers for all of them.
    ///
    /// # Errors
    ///
    /// Returns an error only if local persistence fails; unreachable peers increment `failed`.
    pub async fn refresh_objects(
        &self,
        targets: impl IntoIterator<Item = Destination>,
    ) -> Result<RefreshReport> {
        self.sync.refresh_objects(targets).await
    }

    /// Reads the stored head `Record` for a local or replicated object from the shared `SqliteStore`.
    ///
    /// # Errors
    ///
    /// Returns an error if reading or decoding the stored record fails.
    pub fn record(&self, dest: &Destination) -> Result<Option<Record>> {
        self.sync.record(dest)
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

        let stored = self.stored()?;
        let owned = self.sync.keys.load_object_keys()?;
        let wanted: Vec<_> = owned
            .iter()
            .map(|k| (k.destination, Some(k.is_relationship), k.label.as_str()))
            .collect();
        for (key, entry) in owned.iter().zip(self.entries(&stored, &wanted)?) {
            local_dests.insert(key.destination);
            match entry {
                Some(SnapshotEntry::Relationship(rel)) => {
                    seen_rels.insert(key.destination);
                    relationships.push(rel);
                }
                Some(SnapshotEntry::Object(object, _)) => local_objects.push(object),
                None => {}
            }
        }

        let foreign_twins =
            self.collect_foreign_twins(&stored, &local_dests, &mut seen_rels, &mut relationships)?;

        let known = lock(&self.sync.discovered).clone();
        let wanted: Vec<_> = stored
            .references
            .iter()
            .filter(|(target, _)| local_dests.contains(target) || known.contains(target))
            .filter(|(_, rel)| seen_rels.insert(*rel))
            .map(|(_, rel)| (*rel, Some(true), ""))
            .collect();
        for entry in self.entries(&stored, &wanted)? {
            if let Some(SnapshotEntry::Relationship(rel)) = entry {
                relationships.push(rel);
            }
        }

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

    /// One stored object as [`RdoNode::snapshot`] shows it; `None` for a relationship.
    ///
    /// # Errors
    ///
    /// Returns an error if reading or decoding the stored record fails.
    pub fn object_snapshot(&self, dest: &Destination) -> Result<Option<ObjectSnapshot>> {
        match self.build_entry(dest, None, &object_iri(dest))? {
            Some(SnapshotEntry::Object(object, _)) => Ok(Some(object)),
            _ => Ok(None),
        }
    }

    /// Reads which records `rdo.db` holds, all at once: one lookup for each of 200,000 takes
    /// seconds. This knows the tables of `rdo-core`, which has no call for it.
    fn stored(&self) -> Result<Stored> {
        let mut watch = lock(&self.watch);
        let read = watch.transaction()?;
        let mut stamps = HashMap::new();
        for sql in [
            "SELECT object, revision, statement FROM rdo_replicas",
            "SELECT object, head, statement FROM rdo_objects",
        ] {
            let mut query = read.prepare(sql)?;
            let mut rows = query.query([])?;
            while let Some(row) = rows.next()? {
                let mut stamp = DefaultHasher::new();
                row.get_ref(1)?
                    .as_blob_or_null()
                    .map_err(rusqlite::Error::from)?
                    .hash(&mut stamp);
                row.get_ref(2)?
                    .as_blob_or_null()
                    .map_err(rusqlite::Error::from)?
                    .hash(&mut stamp);
                stamps.insert(row.get(0)?, stamp.finish());
            }
        }
        let references = read
            .prepare("SELECT target, object FROM rdo_references ORDER BY target, object")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Stored { stamps, references })
    }

    /// The snapshot entries of stored objects, in the order of `wanted`: the destination,
    /// whether it is a relationship where that is known, and the label to fall back to.
    /// Checking a record's signatures is most of a snapshot's cost, so an entry is kept with
    /// the stamp of its record and built again, on every core, only when that changed.
    fn entries(
        &self,
        stored: &Stored,
        wanted: &[(Destination, Option<bool>, &str)],
    ) -> Result<Vec<Option<SnapshotEntry>>> {
        let mut entries = Vec::with_capacity(wanted.len());
        let mut changed = Vec::new();
        {
            let known = lock(&self.snapshot_entries);
            for (i, (dest, ..)) in wanted.iter().enumerate() {
                let stamp = stored.stamps.get(dest);
                let entry = known.get(dest).filter(|(of, _)| Some(of) == stamp);
                if let (None, Some(stamp)) = (entry, stamp) {
                    changed.push((i, *stamp));
                }
                entries.push(entry.map(|(_, entry)| entry.clone()));
            }
        }
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
        let share = changed.len().div_ceil(cores).max(64);
        let built: Vec<Vec<_>> = std::thread::scope(|scope| {
            let workers: Vec<_> = changed
                .chunks(share)
                .map(|part| {
                    scope.spawn(move || {
                        part.iter()
                            .map(|(i, _)| {
                                let (dest, is_rel, label) = &wanted[*i];
                                self.build_entry(dest, *is_rel, label)
                            })
                            .collect::<Result<_>>()
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| {
                    worker
                        .join()
                        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                })
                .collect::<Result<_>>()
        })?;
        let mut known = lock(&self.snapshot_entries);
        for ((i, stamp), entry) in changed.into_iter().zip(built.into_iter().flatten()) {
            if let Some(entry) = &entry {
                known.insert(wanted[i].0, (stamp, entry.clone()));
            }
            entries[i] = entry;
        }
        Ok(entries)
    }

    /// Changes whenever [`RdoNode::snapshot`] may: a reader that has the snapshot of this version
    /// need not ask for it again.
    ///
    /// # Errors
    ///
    /// Returns an error if `SQLite` fails.
    pub fn snapshot_version(&self) -> Result<String> {
        let records: i64 =
            lock(&self.watch).query_row("PRAGMA data_version", [], |row| row.get(0))?;
        Ok(format!(
            "{}-{records}-{}-{}",
            hex::encode(self.run),
            self.sync.keys.changes(),
            self.sync.online_changes.load(Ordering::Relaxed)
        ))
    }

    fn build_entry(
        &self,
        dest: &Destination,
        is_relationship: Option<bool>,
        label: &str,
    ) -> Result<Option<SnapshotEntry>> {
        let Some(record) = self.record(dest)? else {
            return Ok(None);
        };
        let is_relationship = match is_relationship {
            Some(known) => known,
            None => self.is_relationship_record(dest, &record)?,
        };
        Ok(Some(if is_relationship {
            SnapshotEntry::Relationship(self.build_relationship_snapshot(dest, &record)?)
        } else {
            let owner = record.statement().map(|s| s.twin().hash());
            SnapshotEntry::Object(self.build_object_snapshot(dest, &record, label)?, owner)
        }))
    }

    fn collect_foreign_twins(
        &self,
        stored: &Stored,
        local_dests: &BTreeSet<Destination>,
        seen_rels: &mut BTreeSet<Destination>,
        relationships: &mut Vec<RelationshipSnapshot>,
    ) -> Result<Vec<ForeignTwinSnapshot>> {
        let mut foreign_by_twin: BTreeMap<Destination, Vec<ObjectSnapshot>> = BTreeMap::new();
        let mut unknown_owner_objects = Vec::new();

        let found: Vec<(Destination, String)> = self
            .discovered_objects()
            .into_iter()
            .filter(|dest| !local_dests.contains(dest))
            .map(|dest| (dest, object_iri(&dest)))
            .collect();
        let wanted: Vec<_> = found
            .iter()
            .map(|(d, iri)| (*d, None, iri.as_str()))
            .collect();
        for ((dest, _), entry) in found.iter().zip(self.entries(stored, &wanted)?) {
            match entry {
                Some(SnapshotEntry::Relationship(rel)) => {
                    if seen_rels.insert(*dest) {
                        relationships.push(rel);
                    }
                }
                Some(SnapshotEntry::Object(object, Some(owner))) => {
                    foreign_by_twin.entry(owner).or_default().push(object);
                }
                Some(SnapshotEntry::Object(object, None)) => unknown_owner_objects.push(object),
                None => {}
            }
        }

        let online_map = lock(&self.sync.peer_online).clone();

        let mut foreign_twins: Vec<ForeignTwinSnapshot> = foreign_by_twin
            .into_iter()
            .map(|(twin_id, objects)| {
                let label = self
                    .sync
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

    /// Stops all background services, detaches network interfaces, and drops the node so TCP sockets close cleanly.
    pub async fn stop(self) {
        for service in self.services {
            service.abort();
            let _ = service.await;
        }
        self.sync
            .transport
            .iface_manager()
            .lock()
            .await
            .detach_interfaces();
        drop((self.outbox, self.owners, self.sync));
    }

    async fn publish_entity(&self, body: EntityBody, label: &str) -> Result<Destination> {
        let cbor_body = body.to_cbor_map()?;
        let type_iri = body.type_iri.clone();
        let (obj_priv, dest) =
            self.sync
                .keys
                .create_object_key(&type_iri, label, false, system_clock())?;
        let obj_signer = SigningIdentity::from_private_bytes(&obj_priv.to_private_key_bytes());
        let genesis = Revision::sign(&obj_signer, dest, None, &type_iri, cbor_body)?;
        let genesis_id = genesis.id;
        let statement = OwnerStatement::issue(&obj_signer, &self.twin_signing, system_clock());
        let mut owner = Owner::create_object(obj_signer, vec![genesis], self.sync.store.clone())?;
        owner.set_statement(Some(statement))?;
        drop(owner);
        cache_entity_meta(&self.sync.keys, &dest, &body)?;
        self.sync.changelog.record_or_warn(
            ChangeEvent::ChangeMade,
            &dest,
            None,
            Some(genesis_id),
            Some(format_entity_create_detail(&body)),
        );
        self.announce_ephemeral(&obj_priv).await;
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
            self.sync
                .keys
                .create_object_key(RELATIONSHIP, label, true, system_clock())?;
        let obj_signer = SigningIdentity::from_private_bytes(&obj_priv.to_private_key_bytes());
        let genesis = Revision::sign(&obj_signer, dest, None, RELATIONSHIP, rel.into_body())?;
        let genesis_id = genesis.id;
        let statement = OwnerStatement::issue(&obj_signer, &self.twin_signing, system_clock());
        let mut owner = Owner::create_object(obj_signer, vec![genesis], self.sync.store.clone())?;
        owner.set_statement(Some(statement))?;
        drop(owner);
        let meta = CachedRelationshipMeta {
            iri: object_iri(&dest),
            ..meta
        };
        self.sync.keys.save_relationship_meta(&dest, &meta)?;
        self.sync.changelog.record_or_warn(
            ChangeEvent::ChangeMade,
            &dest,
            None,
            Some(genesis_id),
            Some(format!("create relationship {label}")),
        );
        self.announce_ephemeral(&obj_priv).await;
        self.enqueue_outbox(dest);
        Ok(dest)
    }

    fn cache_record_metadata(&self, dest: &Destination, record: &Record) -> Result<()> {
        self.sync.cache_record_metadata(dest, record)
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
        if let Some(meta) = self.sync.keys.load_entity_meta(dest)? {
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
        if let Some(meta) = self.sync.keys.load_relationship_meta(dest)? {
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
        Ok(self.sync.keys.load_relationship_meta(dest)?.is_some())
    }
}

fn format_entity_create_detail(body: &EntityBody) -> String {
    if body.type_iri == TYPE_ASSET {
        match body.asset_status {
            Some(status) => format!("create asset {} ({})", body.name, status.as_str()),
            None => format!("create asset {}", body.name),
        }
    } else if body.type_iri == TYPE_MISSION {
        match &body.mission_status {
            Some(status) => format!("create mission {} ({status})", body.name),
            None => format!("create mission {}", body.name),
        }
    } else if body.type_iri == TYPE_ORGANIZATION {
        format!("create organization {}", body.name)
    } else {
        format!("create {} {}", body.type_iri, body.name)
    }
}

fn format_entity_update_detail(updates: &EntityUpdate) -> String {
    let mut parts = Vec::new();
    if let Some(name) = &updates.name {
        parts.push(format!("name={}", name.trim()));
    }
    if let Some(description) = &updates.description {
        match description
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(desc) => parts.push(format!("description={desc}")),
            None => parts.push("description=cleared".to_owned()),
        }
    }
    if let Some(asset_type) = &updates.asset_type {
        parts.push(format!("asset_type={}", asset_type.trim()));
    }
    if let Some(asset_status) = &updates.asset_status {
        parts.push(format!("asset_status={}", asset_status.trim()));
    }
    if let Some(quantity) = &updates.quantity {
        match quantity.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(qty) => parts.push(format!("quantity={qty}")),
            None => parts.push("quantity=cleared".to_owned()),
        }
    }
    if let Some(unit) = &updates.unit {
        match unit.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(u) => parts.push(format!("unit={u}")),
            None => parts.push("unit=cleared".to_owned()),
        }
    }
    if let Some(mission_status) = &updates.mission_status {
        parts.push(format!("mission_status={}", mission_status.trim()));
    }
    if parts.is_empty() {
        "update entity".to_owned()
    } else {
        format!("update {}", parts.join(", "))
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

fn open_local_owner(
    owners: &OwnerService,
    store: &Arc<SqliteStore>,
    keys: &KeyStore,
    history_window: usize,
    dest: &Destination,
) -> Result<Arc<StdMutex<Owner>>> {
    if let Some(pinned) = owners.owner(dest) {
        return Ok(pinned);
    }
    if !BoundedOwnerStore::exists(&**store, dest)? {
        return Err(AdapterError::UnknownObject(object_iri(dest)));
    }
    let priv_id = keys
        .object_key(dest)
        .map_err(|e| AdapterError::Validation(e.0))?
        .ok_or_else(|| AdapterError::UnknownObject(object_iri(dest)))?;
    let signing = SigningIdentity::from_private_bytes(&priv_id.to_private_key_bytes());
    let owner = Owner::open_object_window(signing, store.clone(), history_window)?;
    Ok(Arc::new(StdMutex::new(owner)))
}

async fn spawn_backbone_client(
    transport: &Arc<Transport>,
    hub: &str,
    config: &RdoNodeConfig,
) -> Result<(TcpRuntimeStatusHandle, mpsc::Receiver<AddressHash>)> {
    let network_name = config.network_name.as_deref();
    let network_passphrase = config.network_passphrase.as_deref();
    if let Some(name) = network_name
        && name.trim().is_empty()
    {
        return Err(AdapterError::Validation(
            "network_name must not be empty when specified".into(),
        ));
    }
    if let Some(passphrase) = network_passphrase
        && passphrase.trim().is_empty()
    {
        return Err(AdapterError::Validation(
            "network_passphrase must not be empty when specified".into(),
        ));
    }

    let (reconnect_tx, reconnect_rx) = mpsc::channel(RECONNECT_CHANNEL_CAPACITY);
    let client = TcpClient::new(hub.to_owned()).with_reconnect_events(reconnect_tx);
    let status_handle = client.runtime_status_handle();
    let manager_handle = transport.iface_manager();
    let mut manager = manager_handle.lock().await;
    let iface_addr = manager.spawn(client, TcpClient::spawn);
    let shared_config = InterfaceSharedConfig {
        network_name: network_name.map(str::to_owned),
        passphrase: network_passphrase.map(str::to_owned),
        // Every announce of every peer arrives over this one interface. Two peers that create
        // objects together pass the 3 Hz limit for new interfaces, and the rest would then be
        // held and released one every 5 s. The backbone still limits each Twin on its own.
        ingress_control: Some(false),
        ..InterfaceSharedConfig::default()
    };
    if !manager.set_shared_config(iface_addr, shared_config) {
        manager.stop_interface(iface_addr);
        return Err(AdapterError::Validation(
            "failed to configure the backbone interface".into(),
        ));
    }
    Ok((status_handle, reconnect_rx))
}

fn spawn_node_services(
    owners: &Arc<OwnerService>,
    sync: &Arc<NodeSync>,
    announce_rx: broadcast::Receiver<rns_transport::transport::AnnounceEvent>,
    backbone_monitor: Option<(TcpRuntimeStatusHandle, mpsc::Receiver<AddressHash>)>,
    had_owned_at_start: bool,
    fetch_on_announce: bool,
    refresh_interval: Option<Duration>,
) -> Vec<JoinHandle<()>> {
    let record_service = RecordService::for_owner(owners.clone());
    let reference_service = ReferenceService::for_owner(owners.clone(), sync.store.clone());
    let owner_service = owners.clone();

    let announce_task = spawn_announce_listener(
        announce_rx,
        sync.store.clone(),
        sync.keys.clone(),
        sync.changelog.clone(),
        sync.discovered.clone(),
        sync.fresh.clone(),
        sync.announce_notify.clone(),
    );

    let mut services = vec![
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

    let refresh_interval = refresh_interval.filter(|d| !d.is_zero());
    if fetch_on_announce || refresh_interval.is_some() {
        services.push(spawn_sync_task(
            sync.clone(),
            fetch_on_announce,
            refresh_interval,
        ));
    }

    if let Some((status_handle, reconnect_rx)) = backbone_monitor {
        services.push(spawn_reconnect_task(
            status_handle,
            reconnect_rx,
            sync.clone(),
            had_owned_at_start,
            refresh_interval.is_some(),
        ));
    }

    services
}

fn spawn_announce_listener(
    mut rx: broadcast::Receiver<rns_transport::transport::AnnounceEvent>,
    store: Arc<SqliteStore>,
    keys: Arc<KeyStore>,
    changelog: Arc<ChangeLog>,
    discovered: Arc<StdMutex<BTreeSet<Destination>>>,
    fresh: Arc<StdMutex<BTreeSet<Destination>>>,
    announce_notify: Arc<Notify>,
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
            if matches!(BoundedOwnerStore::exists(&*store, &object_addr), Ok(true)) {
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
            lock(&fresh).insert(object_addr);
            let inserted = lock(&discovered).insert(object_addr);
            if inserted && let Err(err) = keys.record_discovered(&object_addr, system_clock()) {
                log::warn!("r3akt-rdo: failed to persist discovered object: {err}");
            }
            changelog.record_or_warn(
                ChangeEvent::AnnounceHeard,
                &object_addr,
                None,
                None,
                Some(
                    if inserted {
                        "initial announce"
                    } else {
                        "repeated announce"
                    }
                    .to_owned(),
                ),
            );
            announce_notify.notify_one();
        }
    })
}

fn spawn_sync_task(
    sync: Arc<NodeSync>,
    fetch_on_announce: bool,
    refresh_interval: Option<Duration>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = refresh_interval.map(|period| {
            let mut ticker = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
            // Never burst missed ticks behind a slow/offline peer fetch.
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            ticker
        });

        loop {
            if let Some(ticker) = interval.as_mut() {
                tokio::select! {
                    biased;
                    () = sync.announce_notify.notified(), if fetch_on_announce => {
                        tokio::time::sleep(ANNOUNCE_FETCH_DEBOUNCE).await;
                        let targets = sync.drain_fresh();
                        if !targets.is_empty()
                            && let Err(err) = sync.refresh_objects(targets).await
                        {
                            log::warn!("r3akt-rdo: announce-driven refresh failed: {err}");
                        }
                    }
                    _ = ticker.tick() => {
                        if let Err(err) = sync.refresh_foreign_objects().await {
                            log::warn!("r3akt-rdo: periodic refresh failed: {err}");
                        }
                    }
                }
            } else {
                sync.announce_notify.notified().await;
                tokio::time::sleep(ANNOUNCE_FETCH_DEBOUNCE).await;
                let targets = sync.drain_fresh();
                if !targets.is_empty()
                    && let Err(err) = sync.refresh_objects(targets).await
                {
                    log::warn!("r3akt-rdo: announce-driven refresh failed: {err}");
                }
            }
        }
    })
}

fn is_tcp_connected(status: &TcpRuntimeStatusHandle) -> bool {
    status
        .to_json()
        .get("stream_state")
        .and_then(serde_json::Value::as_str)
        == Some("connected")
}

fn spawn_reconnect_task(
    status_handle: TcpRuntimeStatusHandle,
    mut reconnect_rx: mpsc::Receiver<AddressHash>,
    sync: Arc<NodeSync>,
    had_owned_at_start: bool,
    refresh_on_connect: bool,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        // Wait for the first successful TCP connection before announcing persisted
        // objects or running an initial catch-up refresh.
        while !is_tcp_connected(&status_handle) {
            tokio::time::sleep(CONNECT_POLL_INTERVAL).await;
        }
        tokio::time::sleep(RECONNECT_SETTLE_DELAY).await;
        if had_owned_at_start && let Err(err) = sync.reannounce_all().await {
            log::warn!("r3akt-rdo: initial reannounce failed: {err}");
        }
        if refresh_on_connect
            && !sync.discovered_objects().is_empty()
            && let Err(err) = sync.refresh_foreign_objects().await
        {
            log::warn!("r3akt-rdo: initial catch-up refresh failed: {err}");
        }

        while reconnect_rx.recv().await.is_some() {
            tokio::time::sleep(RECONNECT_SETTLE_DELAY).await;
            if let Err(err) = sync.reannounce_all().await {
                log::warn!("r3akt-rdo: reconnect reannounce failed: {err}");
            }
            if refresh_on_connect
                && !sync.discovered_objects().is_empty()
                && let Err(err) = sync.refresh_foreign_objects().await
            {
                log::warn!("r3akt-rdo: reconnect catch-up refresh failed: {err}");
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
