//! Seeds a 100,000-object "Fire in the Woods" for `r3akt-rdo-sidecar`, to load Dafrion Studio.
//!
//! `fire_in_the_woods_seed --dir <path> --plan <plan.json>` signs every object, relationship and
//! owner statement of the plan (`fire_in_the_woods_plan.py`) into the stores of the demo's three
//! nodes. Incident Command also gets the replicas of the two other Twins, as if it had fetched
//! them. Then `r3akt-rdo-sidecar --demo fire-in-the-woods --data-dir <path>` runs on them.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;
use std::time::Instant;

use r3akt_rdo_adapter::{
    EntityBody, KeyStore, MultiTwinSnapshot, ObjectSnapshot, RelationshipSnapshot, TYPE_ASSET,
    TYPE_MISSION, TYPE_ORGANIZATION,
};
use rand_core::OsRng;
use rdo_core::cbor::Value;
use rdo_core::references::{RELATIONSHIP_DESTINATION, RELATIONSHIP_SOURCE};
use rdo_core::relation::RELATIONSHIP;
use rdo_core::rns::system_clock;
use rdo_core::store::{ReplicaLimits, Scope, Terms};
use rdo_core::{
    Destination, ObjectIdentity, OwnerStatement, Record, RecordStore, Relationship, Revision,
    SigningIdentity, SqliteStore,
};
use rns_transport::identity::PrivateIdentity;
use rusqlite::{Connection, params};

/// Data directories: the local Twin first, then the remote ones in the plan's order.
const DIRS: [&str; 3] = ["org3", "org1", "org2"];
/// Written last, so that an interrupted seed is told from a complete one.
const SEEDED: &str = "seeded";

type DynError = Box<dyn std::error::Error + Send + Sync>;
type Res<T> = std::result::Result<T, DynError>;

/// A planned object with the key that gives it its RDO ID.
struct Planned<'a> {
    object: &'a ObjectSnapshot,
    signer: SigningIdentity,
    private_key: [u8; 64],
    id: Destination,
}

/// One signed object or relationship, ready to store.
struct Signed {
    private_key: [u8; 64],
    label: String,
    /// Source and destination with their roles, for a relationship.
    ends: Option<Relationship>,
    record: Record,
}

fn new_key() -> ([u8; 64], SigningIdentity, Destination) {
    let private_key = PrivateIdentity::new_from_rand(OsRng).to_private_key_bytes();
    let signer = SigningIdentity::from_private_bytes(&private_key);
    let id = ObjectIdentity::new(signer.public()).destination();
    (private_key, signer, id)
}

/// Runs `work` over `items` on every core and keeps their order.
fn parallel<'a, T: Sync, R: Send>(
    items: &'a [T],
    work: impl Fn(&'a T) -> Res<R> + Sync,
) -> Res<Vec<R>> {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(16));
    let share = items.len().div_ceil(threads).max(1);
    let work = &work;
    std::thread::scope(|scope| {
        let workers: Vec<_> = items
            .chunks(share)
            .map(|chunk| scope.spawn(move || chunk.iter().map(work).collect::<Res<Vec<R>>>()))
            .collect();
        let mut all = Vec::with_capacity(items.len());
        for worker in workers {
            all.extend(worker.join().map_err(|_| "a seed worker panicked")??);
        }
        Ok(all)
    })
}

fn text(object: &ObjectSnapshot, key: &str) -> Option<String> {
    object.properties.get(key)?.as_str().map(str::to_owned)
}

fn body(object: &ObjectSnapshot) -> Res<BTreeMap<u64, Value>> {
    let description = text(object, "description");
    let entity = match object.type_iri.as_str() {
        TYPE_ORGANIZATION => EntityBody::organization(&object.label, description),
        TYPE_MISSION => EntityBody::mission(
            &object.label,
            description,
            text(object, "mission_status").ok_or("a Mission needs mission_status")?,
        ),
        TYPE_ASSET => EntityBody::asset(
            &object.label,
            description,
            text(object, "asset_type").ok_or("an Asset needs asset_type")?,
            text(object, "asset_status")
                .ok_or("an Asset needs asset_status")?
                .parse()?,
            text(object, "quantity"),
            text(object, "unit"),
        ),
        other => return Err(format!("the demo has no {other}").into()),
    };
    Ok(entity.to_cbor_map()?)
}

fn record(
    signer: &SigningIdentity,
    revision: &Revision,
    statement: &OwnerStatement,
) -> Res<Record> {
    let encoded = rdo_core::cbor::encode(&Value::Array(vec![
        Value::Uint(1),
        Value::Bytes(signer.public().0.to_vec()),
        Value::Bytes(revision.bytes.clone()),
        Value::Bytes(statement.as_bytes().to_vec()),
    ]));
    Ok(Record::accept_any(&encoded)?)
}

fn sign_object(planned: &Planned, twin: &SigningIdentity, now: u64) -> Res<Signed> {
    let Planned {
        object,
        signer,
        private_key,
        id,
    } = planned;
    let body = body(object)?;
    let revision = Revision::sign(signer, *id, None, &object.type_iri, body)?;
    let statement = OwnerStatement::issue(signer, twin, now);
    Ok(Signed {
        private_key: *private_key,
        label: object.label.clone(),
        ends: None,
        record: record(signer, &revision, &statement)?,
    })
}

fn sign_relationship(
    planned: &RelationshipSnapshot,
    ids: &HashMap<&str, Destination>,
    twin: &SigningIdentity,
    now: u64,
) -> Res<Signed> {
    let end = |iri: &str| {
        ids.get(iri)
            .copied()
            .ok_or_else(|| format!("{iri} is not planned"))
    };
    let relationship = Relationship {
        source: end(&planned.source)?,
        kind: planned.type_iri.clone(),
        destination: end(&planned.destination)?,
        source_role: Some(planned.source_role.clone()),
        destination_role: Some(planned.destination_role.clone()),
    };
    let (private_key, signer, id) = new_key();
    let ends = Some(relationship.clone());
    let revision = Revision::sign(&signer, id, None, RELATIONSHIP, relationship.into_body())?;
    let statement = OwnerStatement::issue(&signer, twin, now);
    let label = planned
        .type_iri
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_owned();
    let record = record(&signer, &revision, &statement)?;
    Ok(Signed {
        private_key,
        label,
        ends,
        record,
    })
}

/// Stores a Twin's own objects as its node would, in one transaction: a commit for each of
/// 200,000 objects would take most of an hour.
fn store_owned(dir: &Path, signed: &[Signed], now: u64) -> Res<()> {
    let mut rdo = Connection::open(dir.join("rdo.db"))?;
    let mut node_keys = Connection::open(dir.join("keys.db"))?;
    let created = i64::try_from(now)?;
    let (rdo_tx, keys_tx) = (rdo.transaction()?, node_keys.transaction()?);
    for s in signed {
        let revision = s.record.revision();
        let id = revision.object;
        let statement = s
            .record
            .statement()
            .ok_or("a seeded record has a statement")?;
        rdo_tx
            .prepare_cached(
                "INSERT INTO rdo_objects(object, head, key, statement) VALUES (?1, ?2, ?3, ?4)",
            )?
            .execute(params![
                id,
                revision.id,
                s.record.object().key().0,
                statement.as_bytes()
            ])?;
        rdo_tx
            .prepare_cached(
                "INSERT INTO rdo_revisions(object, seq, bytes, revision_id) VALUES (?1, 0, ?2, ?3)",
            )?
            .execute(params![id, revision.bytes, revision.id])?;
        keys_tx
            .prepare_cached(
                "INSERT INTO rdo_object_keys(destination, private_key, kind, label, is_relationship, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?
            .execute(params![id, s.private_key, revision.type_iri, s.label, s.ends.is_some(), created])?;
        if let Some(r) = &s.ends {
            let mut entry = rdo_tx.prepare_cached(
                "INSERT INTO rdo_references(target, object, ends, kind, source_role, destination_role)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            entry.execute(params![
                r.source,
                id,
                RELATIONSHIP_SOURCE,
                r.kind,
                r.source_role,
                None::<String>
            ])?;
            entry.execute(params![
                r.destination,
                id,
                RELATIONSHIP_DESTINATION,
                r.kind,
                None::<String>,
                r.destination_role
            ])?;
        }
    }
    rdo_tx.commit()?;
    keys_tx.commit()?;
    Ok(())
}

/// Gives the local node the replicas of a remote Twin, through the store that keeps fetched ones.
fn store_replicas(dir: &Path, signed: &[Signed], sender: Destination, now: u64) -> Res<()> {
    let store = SqliteStore::open(dir.join("rdo.db"))?;
    // A node takes 16 MiB from one peer by default, too little for 40,000 objects.
    let limits = ReplicaLimits {
        per_sender: usize::MAX,
        total: usize::MAX,
    };
    let terms = Terms {
        sender,
        now,
        scope: Scope::Any,
        limits,
    };
    let records: Vec<Record> = signed.iter().map(|s| s.record.clone()).collect();
    if store.keep(&records, &terms)?.contains(&false) {
        return Err("the local node refused a replica".into());
    }
    let mut node_keys = Connection::open(dir.join("keys.db"))?;
    let tx = node_keys.transaction()?;
    for s in signed {
        tx.prepare_cached(
            "INSERT INTO rdo_discovered_objects(destination, first_seen_at) VALUES (?1, ?2)",
        )?
        .execute(params![s.record.revision().object, i64::try_from(now)?])?;
    }
    tx.commit()?;
    Ok(())
}

fn seed(dir: &Path, plan: &Path) -> Res<()> {
    let started = Instant::now();
    let plan: MultiTwinSnapshot = serde_json::from_slice(&fs::read(plan)?)?;
    let mut twins = vec![(
        &plan.local_twin.twin_id,
        &plan.local_twin.label,
        &plan.local_twin.objects,
    )];
    twins.extend(
        plan.foreign_twins
            .iter()
            .map(|t| (&t.twin_id, &t.label, &t.objects)),
    );
    if twins.len() != DIRS.len() {
        return Err("the plan needs one local and two remote Twins".into());
    }
    for name in DIRS {
        if dir.join(name).exists() {
            return Err(
                format!("{} is already seeded: choose an empty --dir", dir.display()).into(),
            );
        }
    }
    let planned: Vec<Vec<Planned>> = twins
        .iter()
        .map(|(_, _, objects)| {
            parallel(objects, |object| {
                let (private_key, signer, id) = new_key();
                Ok(Planned {
                    object,
                    signer,
                    private_key,
                    id,
                })
            })
        })
        .collect::<Res<_>>()?;
    let ids: HashMap<&str, Destination> = planned
        .iter()
        .flatten()
        .map(|p| (p.object.iri.as_str(), p.id))
        .collect();

    let now = system_clock();
    let local_dir = dir.join(DIRS[0]);
    for (i, (twin_iri, label, _)) in twins.iter().enumerate() {
        let own_dir = dir.join(DIRS[i]);
        fs::create_dir_all(&own_dir)?;
        let node_keys = KeyStore::open_or_create(own_dir.join("keys.db"), label)?;
        drop(SqliteStore::open(own_dir.join("rdo.db"))?);
        let twin = node_keys.twin_signing_identity();
        let owned: Vec<&RelationshipSnapshot> = plan
            .relationships
            .iter()
            .filter(|r| r.owner_twin.as_ref() == Some(*twin_iri))
            .collect();
        let mut signed = parallel(&planned[i], |p| sign_object(p, &twin, now))?;
        signed.extend(parallel(&owned, |r| {
            sign_relationship(r, &ids, &twin, now)
        })?);
        store_owned(&own_dir, &signed, now)?;
        if i > 0 {
            store_replicas(&local_dir, &signed, node_keys.twin_id(), now)?;
        }
        println!(
            "{label}: {} objects, {} relationships",
            planned[i].len(),
            owned.len()
        );
    }
    fs::write(dir.join(SEEDED), "")?;
    println!("Seeded in {:.1} s", started.elapsed().as_secs_f64());
    Ok(())
}

fn main() -> Res<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--dir", dir, "--plan", plan] => seed(Path::new(dir), Path::new(plan)),
        _ => Err("usage: fire_in_the_woods_seed --dir <path> --plan <plan.json>".into()),
    }
}
