//! Measures how long the Oxigraph view takes to rebuild from `SQLite`, and what it costs in memory.
//!
//! `RDO_RECORDS=100000 cargo test --release -p r3akt-rdo-adapter --test graph_scale -- --ignored --nocapture`

mod graph;

use std::time::{Duration, Instant};

use graph::GraphView;
use r3akt_rdo_adapter::{
    AssetStatus, EntityBody, assigned_asset_relationship, owned_by_relationship,
};
use rdo_core::cbor::Value;
use rdo_core::relation::RELATIONSHIP;
use rdo_core::store::{ReplicaLimits, Scope, Terms};
use rdo_core::{
    Destination, ObjectIdentity, Owner, OwnerStatement, Record, RecordStore, Relationship,
    Revision, SigningIdentity, SqliteStore,
};

/// One Organization, one Mission and six Assets with their two relationships each.
const BLOCK: usize = 20;
const ASSETS: usize = 6;
const CHUNK: usize = 1000;

type Body = std::collections::BTreeMap<u64, Value>;

fn key(index: usize) -> SigningIdentity {
    let mut private = [7; 64];
    private[32..40].copy_from_slice(&(index as u64).to_le_bytes());
    SigningIdentity::from_private_bytes(&private)
}

fn record(index: usize, twin: &SigningIdentity, type_iri: &str, body: Body) -> Record {
    let signer = key(index);
    let object = ObjectIdentity::new(signer.public()).destination();
    let genesis = Revision::sign(&signer, object, None, type_iri, body).expect("sign");
    let statement = OwnerStatement::issue(&signer, twin, 1);
    let mut owner = Owner::for_object(signer, vec![genesis]).expect("owner");
    owner.set_statement(Some(statement)).expect("statement");
    owner.record().expect("record")
}

/// The records of one block, the Organization first and the Mission second.
fn block(number: usize, twins: &[SigningIdentity]) -> Vec<Record> {
    let first = number * BLOCK;
    let twin = &twins[number % twins.len()];
    let commander = &twins[(number + 1) % twins.len()];
    let entity = |index: usize, twin: &SigningIdentity, body: &EntityBody| {
        let map = body.to_cbor_map().expect("body");
        record(first + index, twin, &body.type_iri, map)
    };
    let relation = |index: usize, twin: &SigningIdentity, relationship: Relationship| {
        record(first + index, twin, RELATIONSHIP, relationship.into_body())
    };
    let organization = EntityBody::organization(format!("Agency {number}"), None);
    let mission = EntityBody::mission(format!("Mission {number}"), None, "ACTIVE");
    let mut records = vec![
        entity(0, twin, &organization),
        entity(1, commander, &mission),
    ];
    let (organization, mission) = (id(&records[0]), id(&records[1]));
    for asset in 0..ASSETS {
        let body = EntityBody::asset(
            format!("Asset {number}-{asset}"),
            Some("Wildfire tanker".into()),
            "WATER_TANKER",
            AssetStatus::Available,
            Some("1".into()),
            Some("unit".into()),
        );
        let index = 2 + asset * 3;
        let asset = entity(index, twin, &body);
        let owned = owned_by_relationship(id(&asset), organization);
        let assigned = assigned_asset_relationship(id(&asset), mission);
        records.extend([
            asset,
            relation(index + 1, twin, owned),
            relation(index + 2, commander, assigned),
        ]);
    }
    records
}

fn id(record: &Record) -> Destination {
    record.object().destination()
}

fn resident_mib() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").expect("Linux /proc");
    let line = status.lines().find(|line| line.starts_with("VmRSS:"));
    let kib = line.and_then(|line| line.split_whitespace().nth(1));
    kib.expect("VmRSS").parse::<u64>().expect("number") / 1024
}

fn median(mut run: impl FnMut()) -> Duration {
    let mut times: Vec<_> = (0..21)
        .map(|_| {
            let start = Instant::now();
            run();
            start.elapsed()
        })
        .collect();
    times.sort();
    times[times.len() / 2]
}

#[test]
#[ignore = "measurement, run in release mode"]
fn rebuild_from_sqlite() {
    let count: usize = std::env::var("RDO_RECORDS").map_or(10_000, |n| n.parse().expect("number"));
    assert!(count >= BLOCK && count.is_multiple_of(CHUNK));
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("rdo.db");
    let twins: Vec<_> = (0..3).map(|twin| key(usize::MAX - twin)).collect();
    let terms = Terms {
        sender: [1; 16],
        now: 1,
        scope: Scope::Any,
        limits: ReplicaLimits {
            per_sender: usize::MAX,
            total: usize::MAX,
        },
    };

    let mut ids = Vec::with_capacity(count);
    let store = SqliteStore::open(&path).expect("open");
    for chunk in 0..count / CHUNK {
        let blocks = CHUNK / BLOCK;
        let records: Vec<_> = (chunk * blocks..(chunk + 1) * blocks)
            .flat_map(|number| block(number, &twins))
            .collect();
        assert!(
            store
                .keep(&records, &terms)
                .expect("keep")
                .iter()
                .all(|k| *k)
        );
        ids.extend(records.iter().map(id));
    }
    drop(store);

    let store = SqliteStore::open(&path).expect("reopen");
    let view = GraphView::new();
    let before = resident_mib();
    let (mut reading, mut verifying, mut loading) =
        (Duration::ZERO, Duration::ZERO, Duration::ZERO);
    for chunk in ids.chunks(CHUNK) {
        let start = Instant::now();
        let bytes: Vec<_> = chunk
            .iter()
            .map(|id| store.record(id).expect("read").expect("held"))
            .collect();
        reading += start.elapsed();
        let start = Instant::now();
        let records: Vec<_> = bytes
            .iter()
            .zip(chunk)
            .map(|(bytes, id)| Record::accept(bytes, id).expect("valid"))
            .collect();
        verifying += start.elapsed();
        let start = Instant::now();
        view.load(&records);
        loading += start.elapsed();
    }
    let after = resident_mib();

    let mission = ids[count / 2 / BLOCK * BLOCK + 1];
    assert_eq!(view.mission_assets(&mission).len(), ASSETS);
    let query = median(|| drop(view.mission_assets(&mission)));
    let head = store.record(&mission).expect("read").expect("held");
    let head = Record::accept(&head, &mission).expect("valid");
    let quads = view.len();
    let update = median(|| view.apply(&head));
    assert_eq!(view.len(), quads);

    println!(
        "{count} records, {quads} quads | rebuild {:.2?} = read {reading:.2?} + verify {verifying:.2?} \
         + load {loading:.2?} | RSS {before} -> {after} MiB | query {query:.2?} | update {update:.2?}",
        reading + verifying + loading
    );
}
