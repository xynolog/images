//! What carries the store's Cypher to its Neo4j: Bolt, through
//! `xynolog-bolt`'s pool, or the Query API, over HTTP. A statement is the
//! same text over either, and so are its parameters and its answer: plain
//! values, as JSON has them. The store asks for nothing else (a node is
//! asked for as its `properties`), and a value of any other kind in an
//! answer is refused.
//!
//! A statement runs in a transaction of its own. The one write that is a
//! read and then a write computed from it runs both in one transaction,
//! which ends rolled back where the write is not made.
//!
//! Where two transactions each wait for a lock the other holds, Neo4j
//! cancels one, rolls it back and says so. That transaction lost a race and
//! is made again, from its start (`race`): the read and what is computed
//! from it too. Nothing else Neo4j or the connection says is.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::num::NonZeroUsize;

use serde_json::{Map, Number, Value};
use xynolog_bolt::connection::Answer;
use xynolog_bolt::error::{BoltError, Failure};
use xynolog_bolt::pool::Pool;
use xynolog_bolt::server::Server;
use xynolog_bolt::value::Value as BoltValue;
use xynolog_bolt::version::Versions;
use xynolog_graph::store::GraphError;

use super::address::Address;
use super::query_api::QueryApi;
use crate::race;

/// One record of an answer, by its fields' names.
pub(crate) type Row = Map<String, Value>;

/// A statement and its parameters.
pub(crate) struct Statement {
    pub(crate) text: Cow<'static, str>,
    pub(crate) parameters: Map<String, Value>,
}

/// Neo4j's code for the failure of a transaction it cancelled to break a
/// deadlock.
const DEADLOCK: &str = "Neo.TransientError.Transaction.DeadlockDetected";

/// How many Bolt connections a store holds at once, as the Python store's
/// driver did.
const BOLT_CONNECTIONS: NonZeroUsize = NonZeroUsize::new(50).expect("fifty is not zero");

pub(crate) enum Connection {
    Bolt(Pool),
    QueryApi(QueryApi),
}

impl Connection {
    /// The connection `address` names, to `database`, signed in as `user`.
    /// Nothing is dialled until a statement is run.
    pub(crate) fn new(
        address: Address,
        user: &str,
        password: &str,
        database: &str,
    ) -> Result<Connection, GraphError> {
        match address {
            Address::Bolt {
                host,
                port,
                transport,
            } => {
                let server = Server {
                    host,
                    port,
                    transport,
                    user: user.to_owned(),
                    password: password.to_owned(),
                    database: database.to_owned(),
                    versions: Versions::ALL,
                };
                Pool::new(server, BOLT_CONNECTIONS)
                    .map(Connection::Bolt)
                    .map_err(|error| failed(error).said)
            }
            Address::QueryApi(root) => {
                QueryApi::new(root, user, password, database).map(Connection::QueryApi)
            }
        }
    }

    /// `statement`, in a transaction of its own, and every record it
    /// answers.
    pub(crate) async fn run(&self, statement: Statement) -> Result<Vec<Row>, GraphError> {
        race::until_not_lost(|| self.run_once(&statement)).await
    }

    async fn run_once(&self, statement: &Statement) -> Result<Vec<Row>, race::Failed> {
        match self {
            Connection::Bolt(pool) => {
                let parameters = sent(&statement.parameters)?;
                let mut connection = pool.get().await.map_err(failed)?;
                let committed = connection
                    .run(&statement.text, &parameters, &[])
                    .await
                    .map_err(failed)?;
                Ok(rows(committed.answer)?)
            }
            Connection::QueryApi(api) => api.run(statement).await,
        }
    }

    /// `read`, then the write `then` computes from its records, in one
    /// transaction, and what `then` answers beside its write. Where `then`
    /// refuses, nothing is written: the transaction is rolled back, and the
    /// refusal is the answer.
    pub(crate) async fn read_then_write<T: Send>(
        &self,
        read: Statement,
        then: impl Fn(Vec<Row>) -> Result<(Statement, T), GraphError> + Send + Sync,
    ) -> Result<T, GraphError> {
        race::until_not_lost(|| self.read_then_write_once(&read, &then)).await
    }

    async fn read_then_write_once<T: Send>(
        &self,
        read: &Statement,
        then: &(impl Fn(Vec<Row>) -> Result<(Statement, T), GraphError> + Send + Sync),
    ) -> Result<T, race::Failed> {
        match self {
            Connection::Bolt(pool) => {
                let parameters = sent(&read.parameters)?;
                let mut connection = pool.get().await.map_err(failed)?;
                let mut transaction = connection.begin(&[]).await.map_err(failed)?;
                let answered = transaction
                    .run(&read.text, &parameters)
                    .await
                    .map_err(failed)?;
                let decided = rows(answered).and_then(then).and_then(|(write, answer)| {
                    sent(&write.parameters).map(|parameters| (write.text, parameters, answer))
                });
                match decided {
                    Ok((write, parameters, answer)) => {
                        transaction.run(&write, &parameters).await.map_err(failed)?;
                        transaction.commit().await.map_err(failed)?;
                        Ok(answer)
                    }
                    Err(refused) => {
                        // The refusal is the answer. A rollback that fails
                        // leaves its connection unready, and the pool closes
                        // it, which rolls the transaction back all the same.
                        let _rolled_back = transaction.rollback().await;
                        Err(refused.into())
                    }
                }
            }
            Connection::QueryApi(api) => api.read_then_write(read, then).await,
        }
    }
}

/// Whether a failure of Neo4j's, by its code, says that the transaction
/// lost a race with another, and wrote nothing.
pub(crate) fn lost_a_race(code: &str) -> bool {
    code == DEADLOCK
}

/// A Bolt failure: Neo4j's, by its code, or the connection's.
fn failed(error: BoltError) -> race::Failed {
    match error {
        BoltError::Failure(Failure { code, message }) => race::Failed {
            lost_a_race: lost_a_race(&code),
            said: GraphError::Answered(format!("{code}: {message}")),
        },
        BoltError::Protocol(said) => GraphError::Answered(said).into(),
        other => GraphError::Unreached(other.to_string()).into(),
    }
}

/// Parameters as Bolt sends them.
fn sent(parameters: &Map<String, Value>) -> Result<BTreeMap<String, BoltValue>, GraphError> {
    parameters
        .iter()
        .map(|(name, value)| Ok((name.clone(), bolt(value)?)))
        .collect()
}

fn bolt(value: &Value) -> Result<BoltValue, GraphError> {
    Ok(match value {
        Value::Null => BoltValue::Null,
        Value::Bool(stated) => BoltValue::Boolean(*stated),
        Value::Number(number) => match (number.as_i64(), number.as_f64()) {
            (Some(integer), _) => BoltValue::Integer(integer),
            (None, Some(float)) if number.is_f64() => BoltValue::Float(float),
            _ => {
                return Err(GraphError::Answered(format!(
                    "{number} is past the integers Bolt sends"
                )));
            }
        },
        Value::String(text) => BoltValue::String(text.clone()),
        Value::Array(items) => BoltValue::List(items.iter().map(bolt).collect::<Result<_, _>>()?),
        Value::Object(entries) => BoltValue::Dictionary(sent(entries)?),
    })
}

/// A Bolt answer's records, each by its fields' names.
fn rows(answer: Answer) -> Result<Vec<Row>, GraphError> {
    answer
        .records
        .into_iter()
        .map(|record| {
            answer
                .fields
                .iter()
                .cloned()
                .zip(record.into_iter().map(plain))
                .map(|(field, value)| Ok((field, value?)))
                .collect()
        })
        .collect()
}

/// A value Bolt answered, as JSON has it. The store asks only for plain
/// values, so any other kind is refused by its name.
fn plain(value: BoltValue) -> Result<Value, GraphError> {
    Ok(match value {
        BoltValue::Null => Value::Null,
        BoltValue::Boolean(stated) => Value::Bool(stated),
        BoltValue::Integer(integer) => Value::from(integer),
        BoltValue::Float(float) => Number::from_f64(float).map(Value::Number).ok_or_else(|| {
            GraphError::Answered(format!(
                "Neo4j answered {float}, which JSON has no number for"
            ))
        })?,
        BoltValue::String(text) => Value::String(text),
        BoltValue::List(items) => {
            Value::Array(items.into_iter().map(plain).collect::<Result<_, _>>()?)
        }
        BoltValue::Dictionary(entries) => Value::Object(
            entries
                .into_iter()
                .map(|(name, value)| Ok((name, plain(value)?)))
                .collect::<Result<_, GraphError>>()?,
        ),
        other => {
            return Err(GraphError::Answered(format!(
                "Neo4j answered {other:?}, where the store asks for plain values alone"
            )));
        }
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::{Value, json};
    use xynolog_bolt::connection::Answer;
    use xynolog_bolt::value::{Date, Value as BoltValue};

    use super::{bolt, plain, rows};

    #[test]
    fn a_plain_value_is_sent_as_bolt_has_it_and_read_back_as_it_was() {
        let sent = json!({
            "nothing": null,
            "yes": true,
            "count": -3,
            "half": 0.5,
            "name": "Ada",
            "tags": ["Person", "Place"],
            "row": {"id": "res-1", "archived": false, "entityTypes": []},
        });
        let as_bolt = bolt(&sent).expect("sendable");
        assert_eq!(
            as_bolt,
            BoltValue::Dictionary(BTreeMap::from([
                ("count".to_owned(), BoltValue::Integer(-3)),
                ("half".to_owned(), BoltValue::Float(0.5)),
                ("name".to_owned(), BoltValue::String("Ada".to_owned())),
                ("nothing".to_owned(), BoltValue::Null),
                (
                    "row".to_owned(),
                    BoltValue::Dictionary(BTreeMap::from([
                        ("archived".to_owned(), BoltValue::Boolean(false)),
                        ("entityTypes".to_owned(), BoltValue::List(Vec::new())),
                        ("id".to_owned(), BoltValue::String("res-1".to_owned())),
                    ]))
                ),
                (
                    "tags".to_owned(),
                    BoltValue::List(vec![
                        BoltValue::String("Person".to_owned()),
                        BoltValue::String("Place".to_owned()),
                    ])
                ),
                ("yes".to_owned(), BoltValue::Boolean(true)),
            ]))
        );
        assert_eq!(plain(as_bolt).expect("plain"), sent);
    }

    #[test]
    fn a_number_past_bolts_integers_is_not_sent() {
        let refused = bolt(&json!(u64::MAX)).expect_err("past i64");
        assert!(
            refused.to_string().contains("18446744073709551615"),
            "{refused}"
        );
    }

    #[test]
    fn an_answer_of_a_kind_the_store_never_asks_for_is_refused() {
        let date = BoltValue::Date(Date { days: 1 });
        let refused = plain(BoltValue::List(vec![date])).expect_err("not plain");
        assert!(refused.to_string().contains("Date"), "{refused}");
    }

    #[test]
    fn each_record_is_read_by_its_fields_names() {
        let answer = Answer {
            fields: vec!["id".to_owned(), "tags".to_owned()],
            records: vec![
                vec![
                    BoltValue::String("ann-1".to_owned()),
                    BoltValue::List(vec![BoltValue::String("Person".to_owned())]),
                ],
                vec![
                    BoltValue::String("ann-2".to_owned()),
                    BoltValue::List(Vec::new()),
                ],
            ],
        };
        let read: Vec<Value> = rows(answer)
            .expect("rows")
            .into_iter()
            .map(Value::Object)
            .collect();
        assert_eq!(
            read,
            [
                json!({"id": "ann-1", "tags": ["Person"]}),
                json!({"id": "ann-2", "tags": []}),
            ]
        );
    }
}
