//! Evaluation of Oxigraph as a read-only query view over accepted RDO records.
//!
//! `SQLite` stays the authority: the view holds no signatures or history and can be rebuilt.
//! Each record is one named graph whose name is the object IRI, so replacing or withdrawing a
//! record never touches what another Twin said.

use oxigraph::model::vocab::rdf;
use oxigraph::model::{GraphName, Literal, NamedNode, Quad, Term};
use oxigraph::sparql::{QueryResults, SparqlEvaluator};
use oxigraph::store::Store;
use r3akt_rdo_adapter::{EntityBody, ONTOLOGY_BASE, object_iri, twin_iri};
use rdo_core::revision::ONTOLOGY as RDO;
use rdo_core::{Destination, Record, Relation};

/// Owner Twin of a record, as shown by its owner statement. Absent if unknown.
const OWNER_TWIN: &str = "urn:r3akt:rdo-view#ownerTwin";

pub struct GraphView(Store);

impl GraphView {
    pub fn new() -> Self {
        Self(Store::new().expect("in-memory store"))
    }

    /// Number of quads.
    pub fn len(&self) -> usize {
        self.0.len().expect("count quads")
    }

    /// Replaces the graph of one object with its accepted head. A withdrawal leaves no graph.
    pub fn apply(&self, record: &Record) {
        let graph = object(&record.revision().object);
        let mut tx = self.0.start_transaction().expect("transaction");
        tx.remove_named_graph(&graph).expect("drop old revision");
        tx.extend(&quads(record));
        tx.commit().expect("commit");
    }

    /// Adds records of objects that the view does not hold yet, in one step.
    #[allow(dead_code)] // Used by `graph_scale` only.
    pub fn load(&self, records: &[Record]) {
        self.0
            .extend(records.iter().flat_map(quads))
            .expect("load records");
    }

    /// Name, status, owning Organization and owner Twin of each Asset assigned to a Mission.
    pub fn mission_assets(&self, mission: &Destination) -> Vec<[String; 4]> {
        let mission = object(mission);
        let query = format!(
            "PREFIX rdo: <{RDO}> PREFIX r: <{ONTOLOGY_BASE}>
             SELECT ?name ?status ?organization ?twin WHERE {{
                 ?assignment a r:AssignedAsset ; rdo:destination {mission} ; rdo:source ?asset .
                 ?asset r:name ?name ; r:asset_status ?status ; <{OWNER_TWIN}> ?twin .
                 ?owned a r:OwnedBy ; rdo:source ?asset ; rdo:destination/r:name ?organization .
             }} ORDER BY ?name"
        );
        let mut query = SparqlEvaluator::new()
            .parse_query(&query)
            .expect("valid query");
        // Each record is its own graph, so a join over records needs the union of them.
        query.dataset_mut().set_default_graph_as_union();
        let results = query.on_store(&self.0).execute().expect("run query");
        let QueryResults::Solutions(rows) = results else {
            panic!("SELECT gives solutions");
        };
        rows.map(|row| {
            let row = row.expect("row");
            ["name", "status", "organization", "twin"].map(|column| match &row[column] {
                Term::Literal(value) => value.value().to_owned(),
                Term::NamedNode(iri) => iri.as_str().to_owned(),
                other @ Term::BlankNode(_) => panic!("unexpected term {other}"),
            })
        })
        .collect()
    }
}

fn node(iri: impl Into<String>) -> NamedNode {
    NamedNode::new(iri).expect("valid IRI")
}

fn object(destination: &Destination) -> NamedNode {
    node(object_iri(destination))
}

fn quads(record: &Record) -> Vec<Quad> {
    let revision = record.revision();
    let Some(body) = &revision.body else {
        return Vec::new(); // Withdrawn.
    };
    let subject = object(&revision.object);
    let mut facts: Vec<(NamedNode, Term)> = vec![(
        node(format!("{RDO}objectVersion")),
        Literal::from(hex::encode(revision.id)).into(),
    )];
    if let Some(statement) = record.statement() {
        let twin = node(twin_iri(&statement.twin().hash()));
        facts.push((node(OWNER_TWIN), twin.into()));
    }
    match revision.relation() {
        Some(Relation::Relationship(relationship)) => facts.extend([
            (rdf::TYPE.into(), node(relationship.kind).into()),
            (
                node(format!("{RDO}source")),
                object(&relationship.source).into(),
            ),
            (
                node(format!("{RDO}destination")),
                object(&relationship.destination).into(),
            ),
        ]),
        Some(Relation::Property(_)) => panic!("the adapter publishes no RDO Property"),
        None => {
            let entity = EntityBody::from_cbor_map(body).expect("r3akt-core body");
            facts.push((rdf::TYPE.into(), node(entity.type_iri.clone()).into()));
            facts.extend(entity.to_properties_map().into_iter().map(|(key, value)| {
                let value = value.as_str().expect("properties are text");
                (
                    node(format!("{ONTOLOGY_BASE}{key}")),
                    Literal::from(value).into(),
                )
            }));
        }
    }
    facts
        .into_iter()
        .map(|(predicate, value)| {
            let graph = GraphName::NamedNode(subject.clone());
            Quad::new(subject.clone(), predicate, value, graph)
        })
        .collect()
}
