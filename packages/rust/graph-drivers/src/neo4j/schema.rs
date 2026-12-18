//! What the writing store makes in its database when it connects, derived
//! from Protocol's graph schema table (`xynolog_graph::schema`): for each
//! kind of node, a constraint that keeps its key unique among its label's,
//! and an index on each of its lookups. A key or a lookup the table gains
//! is made by the next store that connects. A reader makes none of them.
//!
//! Each is made only if nothing equivalent is there: Neo4j passes over a
//! constraint or an index that covers the same label and property under
//! another name, so a database whose schema another store made is taken as
//! it is.

use xynolog_graph::schema::nodes;

/// The statements that make the schema, each run on its own: Neo4j runs a
/// change to the schema in no transaction that does anything else.
pub(crate) fn made() -> Vec<String> {
    nodes()
        .into_iter()
        .flat_map(|node| {
            let label = quoted(&node.label);
            let unique = format!(
                "CREATE CONSTRAINT {} IF NOT EXISTS FOR (n:{label}) REQUIRE n.{} IS UNIQUE",
                quoted(&format!("{}_{}", node.label, node.key)),
                quoted(&node.key),
            );
            let indexes = node.lookups.iter().map(move |lookup| {
                format!(
                    "CREATE INDEX {} IF NOT EXISTS FOR (n:{label}) ON (n.{})",
                    quoted(&format!("{}_{lookup}", node.label)),
                    quoted(lookup),
                )
            });
            std::iter::once(unique).chain(indexes)
        })
        .collect()
}

/// A name as Cypher takes any name: in backticks, each backtick doubled.
fn quoted(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

#[cfg(test)]
mod tests {
    use xynolog_graph::schema::nodes;

    use super::{made, quoted};

    #[test]
    fn every_kind_of_node_is_kept_one_of_its_key_and_indexed_by_each_lookup() {
        let statements = made();
        let mut stated = 0;
        for node in nodes() {
            let label = quoted(&node.label);
            let unique = format!("FOR (n:{label}) REQUIRE n.{} IS UNIQUE", quoted(&node.key));
            assert!(
                statements
                    .iter()
                    .any(|statement| statement.ends_with(&unique)),
                "no constraint keeps {} one of its {}: {statements:#?}",
                node.label,
                node.key
            );
            stated += 1;
            for lookup in &node.lookups {
                let index = format!("FOR (n:{label}) ON (n.{})", quoted(lookup));
                assert!(
                    statements
                        .iter()
                        .any(|statement| statement.ends_with(&index)),
                    "no index on {}.{lookup}: {statements:#?}",
                    node.label
                );
                stated += 1;
            }
        }
        assert_eq!(statements.len(), stated, "{statements:#?}");
    }

    #[test]
    fn an_entity_type_is_one_of_its_name() {
        assert!(made().contains(
            &"CREATE CONSTRAINT `EntityType_name` IF NOT EXISTS FOR (n:`EntityType`) REQUIRE n.`name` IS UNIQUE"
                .to_owned()
        ));
    }

    #[test]
    fn a_name_is_quoted_whatever_it_holds() {
        assert_eq!(quoted("Resource"), "`Resource`");
        assert_eq!(quoted("odd`name"), "`odd``name`");
    }
}
