//! The Bolt client, held against a real Neo4j: every message and marker it
//! writes, and every answer it reads, in each version it speaks, over plain
//! Bolt and over TLS.
//!
//! `make test-bolt-live` (scripts/test-bolt-live.sh) runs it against a Neo4j
//! of the run's own, and CI's `bolt-live` job runs that target. The Neo4j is
//! the image the launcher runs, with its password set by `NEO4J_AUTH` and
//! its default database named by `NEO4J_initial_dbms_default__database`, as
//! the launcher runs one, and with Bolt over TLS optional: its certificate
//! signed by a certificate authority of the run's own, issued for the host's
//! name. The example takes the Neo4j's host, Bolt port, user and database as
//! arguments, the password on standard input, and last whether the run's
//! certificate authority is in the system's certificate store yet:
//!
//! ```text
//! printf '%s\n' "$password" | cargo run --example bolt_live -- 127.0.0.1 7687 neo4j kb untrusted
//! printf '%s\n' "$password" | cargo run --example bolt_live -- 127.0.0.1 7687 neo4j kb trusted
//! ```
//!
//! Every node labelled `BoltLive` is deleted before each check: point it at
//! no Neo4j that holds any to keep.
//!
//! `untrusted`, before the certificate authority is added to the store:
//! `bolt+s` refuses the server's certificate, as one no root vouches for.
//!
//! `trusted`, once it is added: every check below holds over `bolt` and
//! `bolt+s`, proposing every version at once and then each version alone: the handshake and signing in; a statement on its own, in the
//! database named; a value of every PackStream marker and size form, sent
//! and answered back, past a chunk's 65,535 bytes both ways; a value of every
//! temporal and spatial structure sent and answered back, and those Neo4j
//! makes read as their fields; a transaction committed, and one rolled back
//! that leaves nothing; a failing statement, on RUN and on PULL, answered
//! with Neo4j's code, and the same connection ready after the RESET; a
//! failure in a transaction, which ends it and leaves nothing; a node and a
//! relationship answered; a path walked against its relationship's
//! direction, a path of no relationship, and a longer path through a node
//! twice, whose nodes and relationships are those Neo4j answers for
//! `nodes(p)` and `relationships(p)`; a
//! transaction dropped open, whose connection is not lent again and whose
//! writes don't stay; an idle connection Neo4j killed, which the pool
//! passes over for a new one; a database that is not there; many tasks at once
//! through a pool of a few connections; bookmarks: the one COMMIT hands
//! back (after a write, a further write, a read and no statement), and the
//! one a statement on its own hands back (after a write and a read), each
//! waited for by BEGIN and by a RUN on its own on another connection of the
//! pool, several at once, and one Neo4j can't read refused with its code;
//! and GOODBYE, answered by the server closing. Once, last, over `bolt` in `trusted`: a password Neo4j refuses
//! (once, so that Neo4j's lock on repeated failures can't touch the checks
//! before it).

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::io::BufRead;
use std::num::NonZeroUsize;
use std::pin::Pin;
use std::sync::Arc;

use tokio::time::Instant;

use xynolog_bolt::bookmark::Bookmark;
use xynolog_bolt::connection::Answer;
use xynolog_bolt::error::BoltError;
use xynolog_bolt::pool::Pool;
use xynolog_bolt::server::{Server, Transport};
use xynolog_bolt::value::{
    Date, DateTime, DateTimeZoneId, Duration, LocalDateTime, LocalTime, Path, Point2D, Point3D,
    Step, Time, Value,
};
use xynolog_bolt::version::{Version, Versions};

/// The Neo4j, as the arguments and standard input name it, and how it is
/// reached.
#[derive(Clone)]
struct Live {
    host: String,
    port: u16,
    user: String,
    password: String,
    database: String,
    transport: Transport,
}

/// Whether the run's certificate authority is in the system's certificate
/// store, which `bolt+s` trusts.
#[derive(Clone, Copy)]
enum Stage {
    Untrusted,
    Trusted,
}

fn scheme(transport: Transport) -> &'static str {
    match transport {
        Transport::Plain => "bolt",
        Transport::Tls => "bolt+s",
    }
}

impl Live {
    fn over(&self, transport: Transport) -> Live {
        Live {
            transport,
            ..self.clone()
        }
    }

    fn server(&self, versions: Versions) -> Server {
        Server {
            host: self.host.clone(),
            port: self.port,
            transport: self.transport,
            user: self.user.clone(),
            password: self.password.clone(),
            database: self.database.clone(),
            versions,
        }
    }

    fn pool(&self, versions: Versions, size: usize) -> Pool {
        Pool::new(
            self.server(versions),
            NonZeroUsize::new(size).expect("a pool of one at least"),
        )
        .expect("a pool")
    }
}

fn parameters<const N: usize>(entries: [(&str, Value); N]) -> BTreeMap<String, Value> {
    entries
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

fn none() -> BTreeMap<String, Value> {
    BTreeMap::new()
}

fn text(text: &str) -> Value {
    Value::String(text.to_owned())
}

fn one(answer: &Answer) -> &Value {
    assert_eq!(answer.records.len(), 1, "{answer:?}");
    assert_eq!(answer.records[0].len(), 1, "{answer:?}");
    &answer.records[0][0]
}

fn failure_code(error: BoltError) -> String {
    match error {
        BoltError::Failure(failure) => {
            assert!(!failure.message.is_empty(), "{failure:?}");
            failure.code
        }
        other => panic!("not Neo4j's FAILURE: {other}"),
    }
}

async fn counted(pool: &Pool) -> i64 {
    let mut connection = pool.get().await.expect("a connection");
    let answer = connection
        .run("MATCH (n:BoltLive) RETURN count(n) AS n", &none(), &[])
        .await
        .expect("a count")
        .answer;
    match one(&answer) {
        Value::Integer(count) => *count,
        other => panic!("a count of {other:?}"),
    }
}

async fn wipe(pool: &Pool) {
    let mut connection = pool.get().await.expect("a connection");
    connection
        .run("MATCH (n:BoltLive) DETACH DELETE n", &none(), &[])
        .await
        .expect("the nodes of the last check deleted");
}

/// The version proposed alone is the one chosen; with every version
/// proposed, the newest. HELLO names the connection, and LOGON (or, in 5.0,
/// HELLO) signs in.
async fn the_handshake_chooses_and_signs_in(live: Arc<Live>, versions: Versions) {
    let pool = live.pool(versions, 1);
    let connection = pool.get().await.expect("a connection, signed in");
    let expected = if versions == Versions::ALL {
        Version::V5_8
    } else {
        Version::ALL
            .into_iter()
            .find(|version| Versions::only(*version) == versions)
            .expect("one version")
    };
    assert_eq!(connection.version(), expected);
    assert!(!connection.id().is_empty());
    drop(connection);
    pool.close().await.expect("GOODBYE");
}

/// RUN in the database named, then PULL of every record, across many RECORDs.
async fn a_statement_runs_on_its_own_in_the_database(live: Arc<Live>, versions: Versions) {
    let pool = live.pool(versions, 1);
    let mut connection = pool.get().await.expect("a connection");
    let answer = connection
        .run("RETURN 1 AS one, 'two' AS two", &none(), &[])
        .await
        .expect("an answer")
        .answer;
    assert_eq!(answer.fields, ["one", "two"]);
    assert_eq!(answer.records, [vec![Value::Integer(1), text("two")]]);
    let answer = connection
        .run("CALL db.info() YIELD name RETURN name", &none(), &[])
        .await
        .expect("the database's name")
        .answer;
    assert_eq!(one(&answer), &text(&live.database));
    let answer = connection
        .run(
            "UNWIND range(1, $n) AS i RETURN i",
            &parameters([("n", Value::Integer(2000))]),
            &[],
        )
        .await
        .expect("many records")
        .answer;
    let expected: Vec<Vec<Value>> = (1..=2000).map(|i| vec![Value::Integer(i)]).collect();
    assert_eq!(answer.records, expected);
    drop(connection);
    pool.close().await.expect("GOODBYE");
}

fn sized_text(size: usize) -> Value {
    Value::String(
        (0..size)
            .map(|at| char::from(b'a' + u8::try_from(at % 26).expect("a letter")))
            .collect(),
    )
}

/// A value of every marker PackStream has and of every size form: the
/// edges of the tiny, 8-, 16- and 32-bit forms.
fn every_marker() -> Vec<Value> {
    let sizes = [0, 1, 15, 16, 255, 256, 65_535, 65_536];
    let mut values = vec![
        Value::Null,
        Value::Boolean(false),
        Value::Boolean(true),
        Value::Float(1.23),
        Value::Float(-0.5),
        Value::Float(f64::MAX),
        Value::Float(f64::MIN_POSITIVE),
        Value::Float(f64::INFINITY),
        Value::Float(f64::NEG_INFINITY),
        text("Größenmaßstäbe"),
        Value::List(vec![
            Value::Integer(1),
            Value::Float(2.0),
            text("three"),
            Value::List(vec![Value::Null]),
            Value::Dictionary(parameters([("four", Value::Bytes(vec![4]))])),
        ]),
    ];
    values.extend(
        [
            i64::MIN,
            -2_147_483_649,
            -2_147_483_648,
            -32_769,
            -32_768,
            -129,
            -128,
            -17,
            -16,
            -1,
            0,
            127,
            128,
            32_767,
            32_768,
            2_147_483_647,
            2_147_483_648,
            i64::MAX,
        ]
        .map(Value::Integer),
    );
    for size in sizes {
        values.push(sized_text(size));
        values.push(Value::Bytes(
            (0..size)
                .map(|at| u8::try_from(at % 256).expect("a byte"))
                .collect(),
        ));
        values.push(Value::List(
            (0..size)
                .map(|at| Value::Integer(i64::try_from(at).expect("an index")))
                .collect(),
        ));
        values.push(Value::Dictionary(
            (0..size)
                .map(|at| (format!("k{at}"), Value::Boolean(at % 2 == 0)))
                .collect(),
        ));
    }
    values
}

/// Each value sent as a parameter and answered back as it was: RUN writes
/// every marker, and RECORD reads the form Neo4j chose.
async fn every_marker_is_answered_back_as_sent(live: Arc<Live>, versions: Versions) {
    let pool = live.pool(versions, 1);
    let mut connection = pool.get().await.expect("a connection");
    for value in every_marker() {
        let answer = connection
            .run("RETURN $v AS v", &parameters([("v", value.clone())]), &[])
            .await
            .expect("the value answered")
            .answer;
        assert!(one(&answer) == &value, "{value:?} came back otherwise");
    }
}

fn zoned(seconds: i64, nanoseconds: i64, tz_id: &str) -> Value {
    Value::DateTimeZoneId(DateTimeZoneId {
        seconds,
        nanoseconds,
        tz_id: tz_id.to_owned(),
    })
}

/// A value of every temporal and spatial structure: each field apart from
/// the others, before 1970 and after, to the nanosecond, at offsets behind
/// and ahead of UTC, and a point in each of Neo4j's four coordinate reference
/// systems. Each is in the form Neo4j keeps one, so that it comes back as
/// sent: a duration's nanoseconds within a second, a time zone by its name
/// (one named by an offset comes back a DateTime), a point's coordinates
/// within its system's bounds.
fn every_temporal_and_spatial() -> Vec<Value> {
    vec![
        // 1970-01-01, 1969-07-20, 0001-01-01 and 9999-12-31.
        Value::Date(Date { days: 0 }),
        Value::Date(Date { days: -165 }),
        Value::Date(Date { days: -719_162 }),
        Value::Date(Date { days: 2_932_896 }),
        // Midnight and the day's last nanosecond.
        Value::LocalTime(LocalTime { nanoseconds: 0 }),
        Value::LocalTime(LocalTime {
            nanoseconds: 86_399_999_999_999,
        }),
        // Midnight in UTC, 12:34:56.123456789+14:00 and
        // 23:59:59.999999999-12:00.
        Value::Time(Time {
            nanoseconds: 0,
            tz_offset_seconds: 0,
        }),
        Value::Time(Time {
            nanoseconds: 45_296_123_456_789,
            tz_offset_seconds: 50_400,
        }),
        Value::Time(Time {
            nanoseconds: 86_399_999_999_999,
            tz_offset_seconds: -43_200,
        }),
        // The documentation's 1970-01-01T02:15:00.000000042+01:00,
        // 1969-07-20T20:17:40.999999999-05:00, and the last nanosecond before
        // the epoch, in UTC.
        Value::DateTime(DateTime {
            seconds: 4500,
            nanoseconds: 42,
            tz_offset_seconds: 3600,
        }),
        Value::DateTime(DateTime {
            seconds: -14_164_940,
            nanoseconds: 999_999_999,
            tz_offset_seconds: -18_000,
        }),
        Value::DateTime(DateTime {
            seconds: -1,
            nanoseconds: 999_999_999,
            tz_offset_seconds: 0,
        }),
        // The documentation's same instant in Europe/Paris, and
        // 1969-07-20T16:17:40.000000001 in America/New_York.
        zoned(4500, 42, "Europe/Paris"),
        zoned(-14_182_940, 1, "America/New_York"),
        // The epoch, the last nanosecond before it, and
        // 1969-07-20T20:17:40.000000001.
        Value::LocalDateTime(LocalDateTime {
            seconds: 0,
            nanoseconds: 0,
        }),
        Value::LocalDateTime(LocalDateTime {
            seconds: -1,
            nanoseconds: 999_999_999,
        }),
        Value::LocalDateTime(LocalDateTime {
            seconds: -14_182_940,
            nanoseconds: 1,
        }),
        // Nothing; less 14 months, 3 days, less 4 hours and 5 seconds, and 7
        // nanoseconds; and the other way, to a second's last nanosecond.
        Value::Duration(Duration {
            months: 0,
            days: 0,
            seconds: 0,
            nanoseconds: 0,
        }),
        Value::Duration(Duration {
            months: -14,
            days: 3,
            seconds: -14_405,
            nanoseconds: 7,
        }),
        Value::Duration(Duration {
            months: 14,
            days: -3,
            seconds: 14_405,
            nanoseconds: 999_999_999,
        }),
        Value::Point2D(Point2D {
            srid: 7203,
            x: 1.5,
            y: -2.25,
        }),
        Value::Point3D(Point3D {
            srid: 9157,
            x: 1.5,
            y: -2.25,
            z: 3.75,
        }),
        Value::Point2D(Point2D {
            srid: 4326,
            x: 2.2945,
            y: 48.8584,
        }),
        Value::Point3D(Point3D {
            srid: 4979,
            x: -73.9857,
            y: 40.7484,
            z: -12.5,
        }),
        // Within a list and a dictionary.
        Value::List(vec![
            Value::Date(Date { days: -165 }),
            Value::Point2D(Point2D {
                srid: 4326,
                x: -0.1276,
                y: 51.5072,
            }),
            Value::Duration(Duration {
                months: 1,
                days: 2,
                seconds: 3,
                nanoseconds: 4,
            }),
        ]),
        Value::Dictionary(parameters([
            ("when", zoned(1_784_023_200, 5, "Europe/Paris")),
            (
                "where",
                Value::Point3D(Point3D {
                    srid: 9157,
                    x: 0.0,
                    y: -0.5,
                    z: 1e300,
                }),
            ),
        ])),
    ]
}

/// Each temporal and spatial value sent as a parameter and answered back as
/// it was: RUN writes each structure, and RECORD reads it. And a time zone
/// named by an offset, which Neo4j answers as a DateTime of that offset.
async fn every_temporal_and_spatial_value_is_answered_back_as_sent(
    live: Arc<Live>,
    versions: Versions,
) {
    let pool = live.pool(versions, 1);
    let mut connection = pool.get().await.expect("a connection");
    for value in every_temporal_and_spatial() {
        let answer = connection
            .run("RETURN $v AS v", &parameters([("v", value.clone())]), &[])
            .await
            .expect("the value answered")
            .answer;
        assert_eq!(one(&answer), &value);
    }
    // A time zone named by an offset is answered as that offset.
    let answer = connection
        .run(
            "RETURN $v AS v",
            &parameters([("v", zoned(4500, 42, "+01:00"))]),
            &[],
        )
        .await
        .expect("the value answered")
        .answer;
    assert_eq!(
        one(&answer),
        &Value::DateTime(DateTime {
            seconds: 4500,
            nanoseconds: 42,
            tz_offset_seconds: 3600,
        })
    );
}

/// Temporal and spatial values Neo4j makes, read as the documentation states
/// their fields: before 1970 and after, to the nanosecond, at offsets behind
/// and ahead of UTC and in a time zone named, a duration of negative parts,
/// and a point in each of Neo4j's four coordinate reference systems.
async fn temporal_and_spatial_values_neo4j_makes_are_read_as_their_fields(
    live: Arc<Live>,
    versions: Versions,
) {
    let pool = live.pool(versions, 1);
    let mut connection = pool.get().await.expect("a connection");
    for (expression, expected) in [
        ("date('2026-12-17')", Value::Date(Date { days: 20_804 })),
        ("date('1969-07-20')", Value::Date(Date { days: -165 })),
        (
            "localtime('12:34:56.123456789')",
            Value::LocalTime(LocalTime {
                nanoseconds: 45_296_123_456_789,
            }),
        ),
        // A time's nanoseconds are since midnight at its offset, not in UTC.
        (
            "time('12:34:56.123456789+01:00')",
            Value::Time(Time {
                nanoseconds: 45_296_123_456_789,
                tz_offset_seconds: 3600,
            }),
        ),
        (
            "time('23:59:59.999999999-03:30')",
            Value::Time(Time {
                nanoseconds: 86_399_999_999_999,
                tz_offset_seconds: -12_600,
            }),
        ),
        (
            "localdatetime('1969-07-20T20:17:40.000000001')",
            Value::LocalDateTime(LocalDateTime {
                seconds: -14_182_940,
                nanoseconds: 1,
            }),
        ),
        (
            "localdatetime('1969-12-31T23:59:59.999999999')",
            Value::LocalDateTime(LocalDateTime {
                seconds: -1,
                nanoseconds: 999_999_999,
            }),
        ),
        // The documentation's example: seconds in UTC, 01:15, not 02:15.
        (
            "datetime('1970-01-01T02:15:00.000000042+01:00')",
            Value::DateTime(DateTime {
                seconds: 4500,
                nanoseconds: 42,
                tz_offset_seconds: 3600,
            }),
        ),
        // 1969-07-21T01:17:40.999999999 in UTC.
        (
            "datetime('1969-07-20T20:17:40.999999999-05:00')",
            Value::DateTime(DateTime {
                seconds: -14_164_940,
                nanoseconds: 999_999_999,
                tz_offset_seconds: -18_000,
            }),
        ),
        // The documentation's example in Europe/Paris, where it is +01:00.
        (
            "datetime({year: 1970, month: 1, day: 1, hour: 2, minute: 15, second: 0, nanosecond: 42, timezone: 'Europe/Paris'})",
            zoned(4500, 42, "Europe/Paris"),
        ),
        // Summer time in Paris, +02:00: 10:00 in UTC.
        (
            "datetime({year: 2026, month: 7, day: 14, hour: 12, timezone: 'Europe/Paris'})",
            zoned(1_784_023_200, 0, "Europe/Paris"),
        ),
        (
            "duration({years: -1, months: -2, days: 3, hours: -4, seconds: -5, nanoseconds: 7})",
            Value::Duration(Duration {
                months: -14,
                days: 3,
                seconds: -14_405,
                nanoseconds: 7,
            }),
        ),
        // Neo4j keeps a duration's nanoseconds within a second: less one is a
        // second less, and 999,999,999 nanoseconds.
        (
            "duration({nanoseconds: -1})",
            Value::Duration(Duration {
                months: 0,
                days: 0,
                seconds: -1,
                nanoseconds: 999_999_999,
            }),
        ),
        (
            "point({x: 1.5, y: -2.25})",
            Value::Point2D(Point2D {
                srid: 7203,
                x: 1.5,
                y: -2.25,
            }),
        ),
        (
            "point({x: 1.5, y: -2.25, z: 3.75})",
            Value::Point3D(Point3D {
                srid: 9157,
                x: 1.5,
                y: -2.25,
                z: 3.75,
            }),
        ),
        (
            "point({longitude: 2.2945, latitude: 48.8584})",
            Value::Point2D(Point2D {
                srid: 4326,
                x: 2.2945,
                y: 48.8584,
            }),
        ),
        (
            "point({longitude: 2.2945, latitude: 48.8584, height: 330.0})",
            Value::Point3D(Point3D {
                srid: 4979,
                x: 2.2945,
                y: 48.8584,
                z: 330.0,
            }),
        ),
    ] {
        let answer = connection
            .run(&format!("RETURN {expression} AS v"), &none(), &[])
            .await
            .expect(expression)
            .answer;
        assert_eq!(one(&answer), &expected, "{expression}");
    }
}

/// BEGIN in the database, RUN and PULL in it, COMMIT: it stays.
async fn a_transaction_committed_stays(live: Arc<Live>, versions: Versions) {
    let pool = live.pool(versions, 1);
    let mut connection = pool.get().await.expect("a connection");
    let mut transaction = connection.begin(&[]).await.expect("BEGIN");
    let answer = transaction
        .run("CALL db.info() YIELD name RETURN name", &none())
        .await
        .expect("the database's name");
    assert_eq!(one(&answer), &text(&live.database));
    transaction
        .run(
            "CREATE (:BoltLive {name: $name})",
            &parameters([("name", text("kept"))]),
        )
        .await
        .expect("a node made");
    transaction.commit().await.expect("COMMIT");
    drop(connection);
    assert_eq!(counted(&pool).await, 1);
}

/// What a transaction made is seen in it, and gone after ROLLBACK.
async fn a_transaction_rolled_back_leaves_nothing(live: Arc<Live>, versions: Versions) {
    let pool = live.pool(versions, 1);
    let mut connection = pool.get().await.expect("a connection");
    let mut transaction = connection.begin(&[]).await.expect("BEGIN");
    transaction
        .run("CREATE (:BoltLive {name: 'undone'})", &none())
        .await
        .expect("a node made");
    let answer = transaction
        .run("MATCH (n:BoltLive) RETURN count(n) AS n", &none())
        .await
        .expect("a count");
    assert_eq!(one(&answer), &Value::Integer(1));
    transaction.rollback().await.expect("ROLLBACK");
    drop(connection);
    assert_eq!(counted(&pool).await, 0);
}

/// A statement refused on RUN (PULL then IGNORED), and one that fails on
/// PULL after records: each answered with Neo4j's code, then the same
/// connection, RESET, runs the next.
async fn a_failure_is_answered_with_its_code_and_reset(live: Arc<Live>, versions: Versions) {
    let pool = live.pool(versions, 1);
    let mut connection = pool.get().await.expect("a connection");
    let id = connection.id().to_owned();
    let refused = connection.run("RETURN 1 +", &none(), &[]).await;
    assert_eq!(
        failure_code(refused.expect_err("a syntax error")),
        "Neo.ClientError.Statement.SyntaxError"
    );
    let failed = connection
        .run("UNWIND [1, 0] AS x RETURN 1 / x AS y", &none(), &[])
        .await;
    assert_eq!(
        failure_code(failed.expect_err("a division by zero")),
        "Neo.ClientError.Statement.ArithmeticError"
    );
    let answer = connection
        .run("RETURN 2 AS two", &none(), &[])
        .await
        .expect("the connection ready again")
        .answer;
    assert_eq!(one(&answer), &Value::Integer(2));
    assert_eq!(connection.id(), id);
    drop(connection);
    assert_eq!(pool.get().await.expect("a connection").id(), id);
}

/// A failure in a transaction ends it: nothing more runs in it, nothing it
/// made stays, and the connection is ready again.
async fn a_failure_in_a_transaction_ends_it(live: Arc<Live>, versions: Versions) {
    let pool = live.pool(versions, 1);
    let mut connection = pool.get().await.expect("a connection");
    let id = connection.id().to_owned();
    let mut transaction = connection.begin(&[]).await.expect("BEGIN");
    transaction
        .run("CREATE (:BoltLive {name: 'failed'})", &none())
        .await
        .expect("a node made");
    let failed = transaction.run("RETURN 1 +", &none()).await;
    assert_eq!(
        failure_code(failed.expect_err("a syntax error")),
        "Neo.ClientError.Statement.SyntaxError"
    );
    assert!(matches!(
        transaction.run("RETURN 1", &none()).await,
        Err(BoltError::TransactionEnded)
    ));
    assert!(matches!(
        transaction.commit().await,
        Err(BoltError::TransactionEnded)
    ));
    let answer = connection
        .run("MATCH (n:BoltLive) RETURN count(n) AS n", &none(), &[])
        .await
        .expect("the connection ready again")
        .answer;
    assert_eq!(one(&answer), &Value::Integer(0));
    assert_eq!(connection.id(), id);
}

/// A node and a relationship, as Bolt 5 answers them.
async fn a_node_and_a_relationship_are_answered(live: Arc<Live>, versions: Versions) {
    let pool = live.pool(versions, 1);
    let mut connection = pool.get().await.expect("a connection");
    let answer = connection
        .run(
            "CREATE (a:BoltLive:Start {name: 'a'})-[r:BOLT_LIVE {weight: $weight}]->(b:BoltLive {name: 'b'}) RETURN a, r, b",
            &parameters([("weight", Value::Integer(2))]),
            &[],
        )
        .await
        .expect("a node, a relationship and a node")
        .answer;
    assert_eq!(answer.fields, ["a", "r", "b"]);
    let [Value::Node(a), Value::Relationship(r), Value::Node(b)] = answer.records[0].as_slice()
    else {
        panic!("{answer:?}");
    };
    assert_eq!(
        a.labels.iter().collect::<BTreeSet<_>>(),
        BTreeSet::from([&"BoltLive".to_owned(), &"Start".to_owned()])
    );
    assert_eq!(a.properties, parameters([("name", text("a"))]));
    assert_eq!(b.properties, parameters([("name", text("b"))]));
    assert_eq!(r.r#type, "BOLT_LIVE");
    assert_eq!(r.properties, parameters([("weight", Value::Integer(2))]));
    assert_eq!((r.start_node_id, r.end_node_id), (a.id, b.id));
    assert_eq!(r.start_node_element_id, a.element_id);
    assert_eq!(r.end_node_element_id, b.element_id);
    assert_ne!(a.element_id, b.element_id);
    let answer = connection
        .run(
            "MATCH (a:BoltLive)-[r]->(b) WHERE elementId(r) = $id RETURN r",
            &parameters([("id", text(&r.element_id))]),
            &[],
        )
        .await
        .expect("the relationship by its element id")
        .answer;
    assert_eq!(one(&answer), &Value::Relationship(r.clone()));
}

/// The answer's one record.
fn record(answer: &Answer) -> &[Value] {
    assert_eq!(answer.records.len(), 1, "{answer:?}");
    &answer.records[0]
}

/// A path walked against its one relationship's direction starts at that
/// relationship's end, and its step holds the relationship as Neo4j answers
/// it on its own: from its start, which the path reaches, to its end.
async fn a_path_walked_against_its_relationship_keeps_its_direction(
    live: Arc<Live>,
    versions: Versions,
) {
    let pool = live.pool(versions, 1);
    let mut connection = pool.get().await.expect("a connection");
    let answer = connection
        .run(
            "CREATE (a:BoltLive {name: 'a'})-[r:BOLT_LIVE {weight: 2}]->(b:BoltLive {name: 'b'}) RETURN a, r, b",
            &none(),
            &[],
        )
        .await
        .expect("a node, a relationship and a node")
        .answer;
    let [Value::Node(a), Value::Relationship(r), Value::Node(b)] = record(&answer) else {
        panic!("{answer:?}");
    };
    let answer = connection
        .run(
            "MATCH p = (:BoltLive {name: 'b'})<-[:BOLT_LIVE]-(:BoltLive {name: 'a'}) RETURN p",
            &none(),
            &[],
        )
        .await
        .expect("a path")
        .answer;
    assert_eq!(
        one(&answer),
        &Value::Path(Path {
            start: b.clone(),
            steps: vec![Step {
                relationship: r.clone(),
                node: a.clone(),
            }],
        })
    );
}

/// A path of no relationship is the node it starts at.
async fn a_path_of_no_relationship_is_its_start(live: Arc<Live>, versions: Versions) {
    let pool = live.pool(versions, 1);
    let mut connection = pool.get().await.expect("a connection");
    let answer = connection
        .run("CREATE (a:BoltLive {name: 'alone'}) RETURN a", &none(), &[])
        .await
        .expect("a node")
        .answer;
    let Value::Node(a) = one(&answer) else {
        panic!("{answer:?}");
    };
    let answer = connection
        .run(
            "MATCH p = (:BoltLive {name: 'alone'}) RETURN p",
            &none(),
            &[],
        )
        .await
        .expect("a path")
        .answer;
    assert_eq!(
        one(&answer),
        &Value::Path(Path {
            start: a.clone(),
            steps: vec![],
        })
    );
}

/// `a -> b <- c -> a -> d`: a path through `a` twice, against one
/// relationship's direction. Its nodes and its relationships, rebuilt from
/// the path's indices, are those Neo4j answers for `nodes(p)` and
/// `relationships(p)` in the same record.
async fn a_longer_path_holds_the_relationships_neo4j_answers(live: Arc<Live>, versions: Versions) {
    let pool = live.pool(versions, 1);
    let mut connection = pool.get().await.expect("a connection");
    connection
        .run(
            "CREATE (a:BoltLive {name: 'a'}), (b:BoltLive {name: 'b'}), (c:BoltLive {name: 'c'}), (d:BoltLive {name: 'd'}), \
             (a)-[:BOLT_LIVE {step: 1}]->(b), (c)-[:BOLT_LIVE {step: 2}]->(b), \
             (c)-[:BOLT_LIVE {step: 3}]->(a), (a)-[:BOLT_LIVE {step: 4}]->(d)",
            &none(),
            &[],
        )
        .await
        .expect("four nodes and four relationships");
    let answer = connection
        .run(
            "MATCH p = (a:BoltLive {name: 'a'})-[:BOLT_LIVE]->(:BoltLive {name: 'b'})<-[:BOLT_LIVE]-(:BoltLive {name: 'c'})-[:BOLT_LIVE]->(a)-[:BOLT_LIVE]->(:BoltLive {name: 'd'}) \
             RETURN p, nodes(p) AS nodes, relationships(p) AS relationships",
            &none(),
            &[],
        )
        .await
        .expect("a path, its nodes and its relationships")
        .answer;
    let [
        Value::Path(path),
        Value::List(nodes),
        Value::List(relationships),
    ] = record(&answer)
    else {
        panic!("{answer:?}");
    };
    let walked: Vec<Value> = std::iter::once(&path.start)
        .chain(path.steps.iter().map(|step| &step.node))
        .map(|node| Value::Node(node.clone()))
        .collect();
    assert_eq!(&walked, nodes);
    let walked: Vec<Value> = path
        .steps
        .iter()
        .map(|step| Value::Relationship(step.relationship.clone()))
        .collect();
    assert_eq!(&walked, relationships);
    // The path is the one meant: through `a` twice, and against `c -> b`.
    let names: Vec<&Value> = std::iter::once(&path.start)
        .chain(path.steps.iter().map(|step| &step.node))
        .map(|node| &node.properties["name"])
        .collect();
    assert_eq!(
        names,
        [&text("a"), &text("b"), &text("c"), &text("a"), &text("d")]
    );
    let against = &path.steps[1];
    assert_eq!(against.relationship.start_node_id, against.node.id);
    assert_eq!(against.relationship.properties["step"], Value::Integer(2));
}

/// A transaction dropped open leaves its connection unlent: closed, so the
/// server rolls it back.
async fn a_transaction_dropped_open_is_not_kept(live: Arc<Live>, versions: Versions) {
    let pool = live.pool(versions, 1);
    let mut connection = pool.get().await.expect("a connection");
    let id = connection.id().to_owned();
    let mut transaction = connection.begin(&[]).await.expect("BEGIN");
    transaction
        .run("CREATE (:BoltLive {name: 'dropped'})", &none())
        .await
        .expect("a node made");
    drop(transaction);
    drop(connection);
    let connection = pool.get().await.expect("another connection");
    assert_ne!(connection.id(), id);
    drop(connection);
    assert_eq!(counted(&pool).await, 0);
}

/// An idle connection Neo4j has killed is not lent again: the pool passes
/// it over for a new one, which answers. Neo4j answers the kill before its
/// close reaches this process, and until then the pool lends the connection
/// still, so the check asks again until a new one is lent.
async fn an_idle_connection_neo4j_killed_is_not_lent_again(live: Arc<Live>, versions: Versions) {
    let pool = live.pool(versions, 1);
    let killed = pool.get().await.expect("a connection").id().to_owned();
    let killing = live.pool(versions, 1);
    killing
        .get()
        .await
        .expect("another connection")
        .run(
            "CALL dbms.killConnection($id)",
            &parameters([("id", text(&killed))]),
            &[],
        )
        .await
        .expect("the connection killed");
    killing.close().await.expect("GOODBYE");
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    let mut connection = loop {
        let connection = pool.get().await.expect("a connection");
        if connection.id() != killed {
            break connection;
        }
        assert!(
            Instant::now() < deadline,
            "{killed}, which Neo4j killed, is lent still"
        );
        drop(connection);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    };
    let answer = connection
        .run("RETURN 1 AS one", &none(), &[])
        .await
        .expect("an answer")
        .answer;
    assert_eq!(one(&answer), &Value::Integer(1));
}

/// BEGIN and RUN name the database: one that is not there is refused.
async fn a_database_not_there_is_refused(live: Arc<Live>, versions: Versions) {
    let mut server = live.server(versions);
    server.database = "absent".to_owned();
    let pool = Pool::new(server, NonZeroUsize::MIN).expect("a pool");
    let mut connection = pool.get().await.expect("a connection");
    let refused = connection.run("RETURN 1", &none(), &[]).await;
    assert_eq!(
        failure_code(refused.expect_err("no such database")),
        "Neo.ClientError.Database.DatabaseNotFound"
    );
    let refused = connection.begin(&[]).await.map(|_| ());
    assert_eq!(
        failure_code(refused.expect_err("no such database")),
        "Neo.ClientError.Database.DatabaseNotFound"
    );
}

/// Many tasks through a pool of a few: each answered its own, by no more
/// connections than the pool holds, then GOODBYE to every one.
async fn many_tasks_share_a_few_connections(live: Arc<Live>, versions: Versions) {
    const SIZE: usize = 4;
    let pool = Arc::new(live.pool(versions, SIZE));
    let mut tasks = Vec::new();
    for task in 0..64_i64 {
        let pool = Arc::clone(&pool);
        tasks.push(tokio::spawn(async move {
            let mut connection = pool.get().await.expect("a connection");
            let mut transaction = connection.begin(&[]).await.expect("BEGIN");
            transaction
                .run(
                    "CREATE (:BoltLive {task: $task})",
                    &parameters([("task", Value::Integer(task))]),
                )
                .await
                .expect("a node made");
            let answer = transaction
                .run(
                    "MATCH (n:BoltLive {task: $task}) RETURN n.task AS task",
                    &parameters([("task", Value::Integer(task))]),
                )
                .await
                .expect("its own node");
            transaction.commit().await.expect("COMMIT");
            assert_eq!(one(&answer), &Value::Integer(task));
            connection.id().to_owned()
        }));
    }
    let mut ids = BTreeSet::new();
    for task in tasks {
        ids.insert(task.await.expect("a task"));
    }
    assert!(!ids.is_empty() && ids.len() <= SIZE, "{ids:?}");
    assert_eq!(counted(&pool).await, 64);
    let pool = Arc::into_inner(pool).expect("every task is done");
    pool.close().await.expect("GOODBYE to every connection");
}

/// COMMIT hands back the transaction's bookmark, and a transaction that
/// writes again hands back another. One that only reads, and one with no
/// statement at all, hand one back too.
async fn a_commit_hands_back_its_bookmark(live: Arc<Live>, versions: Versions) {
    let pool = live.pool(versions, 1);
    let mut connection = pool.get().await.expect("a connection");
    let mut written = Vec::new();
    for name in ["first", "second"] {
        let mut transaction = connection.begin(&[]).await.expect("BEGIN");
        transaction
            .run(
                "CREATE (:BoltLive {name: $name})",
                &parameters([("name", text(name))]),
            )
            .await
            .expect("a node made");
        written.push(transaction.commit().await.expect("COMMIT, with a bookmark"));
    }
    assert!(!written[0].as_str().is_empty(), "{written:?}");
    assert_ne!(written[0], written[1]);
    let mut transaction = connection.begin(&[]).await.expect("BEGIN");
    let answer = transaction
        .run("MATCH (n:BoltLive) RETURN count(n) AS n", &none())
        .await
        .expect("a count");
    assert_eq!(one(&answer), &Value::Integer(2));
    let read = transaction
        .commit()
        .await
        .expect("COMMIT of a read, with a bookmark");
    assert!(!read.as_str().is_empty());
    let transaction = connection.begin(&[]).await.expect("BEGIN");
    let empty = transaction
        .commit()
        .await
        .expect("COMMIT of no statement, with a bookmark");
    assert!(!empty.as_str().is_empty());
}

/// A statement on its own hands back the bookmark of the transaction the
/// server committed it in: one that writes, one that writes again (another
/// bookmark), and one that only reads.
async fn a_statement_on_its_own_hands_back_its_bookmark(live: Arc<Live>, versions: Versions) {
    let pool = live.pool(versions, 1);
    let mut connection = pool.get().await.expect("a connection");
    let first = connection
        .run("CREATE (:BoltLive {name: 'first'})", &none(), &[])
        .await
        .expect("a node made, with a bookmark");
    let second = connection
        .run("CREATE (:BoltLive {name: 'second'})", &none(), &[])
        .await
        .expect("another node made, with a bookmark");
    assert!(!first.bookmark.as_str().is_empty(), "{first:?}");
    assert_ne!(first.bookmark, second.bookmark);
    let read = connection
        .run("MATCH (n:BoltLive) RETURN count(n) AS n", &none(), &[])
        .await
        .expect("a count, with a bookmark");
    assert_eq!(one(&read.answer), &Value::Integer(2));
    assert!(!read.bookmark.as_str().is_empty());
}

/// The bookmark one connection of the pool was handed back is waited for
/// on another, by BEGIN and by a RUN on its own, which then see the write.
async fn a_bookmark_is_waited_for_on_another_connection(live: Arc<Live>, versions: Versions) {
    let pool = live.pool(versions, 2);
    let mut writer = pool.get().await.expect("a connection");
    let mut reader = pool.get().await.expect("another connection");
    assert_ne!(writer.id(), reader.id());
    let mut transaction = writer.begin(&[]).await.expect("BEGIN");
    transaction
        .run("CREATE (:BoltLive {name: 'committed'})", &none())
        .await
        .expect("a node made");
    let committed = transaction.commit().await.expect("COMMIT");
    let mut transaction = reader
        .begin(&[committed])
        .await
        .expect("BEGIN, waiting for the commit");
    let answer = transaction
        .run("MATCH (n:BoltLive) RETURN count(n) AS n", &none())
        .await
        .expect("a count");
    assert_eq!(one(&answer), &Value::Integer(1));
    transaction.commit().await.expect("COMMIT");
    let written = writer
        .run("CREATE (:BoltLive {name: 'on its own'})", &none(), &[])
        .await
        .expect("a node made")
        .bookmark;
    let read = reader
        .run(
            "MATCH (n:BoltLive) RETURN count(n) AS n",
            &none(),
            &[written],
        )
        .await
        .expect("a count, waiting for the statement");
    assert_eq!(one(&read.answer), &Value::Integer(2));
}

/// A bookmark Neo4j can't read is refused with its code, by BEGIN and by a
/// RUN on its own, and the connection is ready again. Neo4j skips a
/// bookmark's first three characters unread (its `FB:`), so this one is
/// longer than that.
async fn a_malformed_bookmark_is_refused_with_its_code(live: Arc<Live>, versions: Versions) {
    let pool = live.pool(versions, 1);
    let mut connection = pool.get().await.expect("a connection");
    let id = connection.id().to_owned();
    let malformed = [Bookmark::new("not a bookmark".to_owned())];
    let refused = connection.begin(&malformed).await.map(|_| ());
    assert_eq!(
        failure_code(refused.expect_err("a bookmark Neo4j can't read")),
        "Neo.ClientError.Transaction.InvalidBookmark"
    );
    let refused = connection.run("RETURN 1", &none(), &malformed).await;
    assert_eq!(
        failure_code(refused.expect_err("a bookmark Neo4j can't read")),
        "Neo.ClientError.Transaction.InvalidBookmark"
    );
    let answer = connection
        .run("RETURN 2 AS two", &none(), &[])
        .await
        .expect("the connection ready again")
        .answer;
    assert_eq!(one(&answer), &Value::Integer(2));
    assert_eq!(connection.id(), id);
}

/// Several bookmarks at once, from two connections (a commit's, and a
/// write's and a read's on their own): BEGIN and a RUN on its own wait for
/// every one, and see both writes.
async fn several_bookmarks_are_waited_for_at_once(live: Arc<Live>, versions: Versions) {
    let pool = live.pool(versions, 2);
    let mut first = pool.get().await.expect("a connection");
    let mut second = pool.get().await.expect("another connection");
    let mut transaction = first.begin(&[]).await.expect("BEGIN");
    transaction
        .run("CREATE (:BoltLive {name: 'committed'})", &none())
        .await
        .expect("a node made");
    let committed = transaction.commit().await.expect("COMMIT");
    let written = second
        .run("CREATE (:BoltLive {name: 'on its own'})", &none(), &[])
        .await
        .expect("a node made")
        .bookmark;
    let read = second
        .run("RETURN 1", &none(), &[])
        .await
        .expect("a read")
        .bookmark;
    let bookmarks = [committed, written, read];
    let mut transaction = first
        .begin(&bookmarks)
        .await
        .expect("BEGIN, waiting for every bookmark");
    let answer = transaction
        .run("MATCH (n:BoltLive) RETURN count(n) AS n", &none())
        .await
        .expect("a count");
    assert_eq!(one(&answer), &Value::Integer(2));
    transaction.commit().await.expect("COMMIT");
    let read = second
        .run(
            "MATCH (n:BoltLive) RETURN count(n) AS n",
            &none(),
            &bookmarks,
        )
        .await
        .expect("a count, waiting for every bookmark");
    assert_eq!(one(&read.answer), &Value::Integer(2));
}

/// `bolt+s`, before the run's certificate authority is in the system's
/// store: the server's certificate is refused, as one no root vouches for.
async fn a_certificate_no_root_vouches_for_is_refused(live: Arc<Live>) {
    let pool = live.over(Transport::Tls).pool(Versions::ALL, 1);
    let refused = pool.get().await.map(|_| ());
    assert!(
        matches!(
            refused,
            Err(BoltError::TlsHandshake(rustls::Error::InvalidCertificate(
                rustls::CertificateError::UnknownIssuer
            )))
        ),
        "{refused:?}"
    );
}

/// LOGON with a password Neo4j does not hold: its code, as a FAILURE.
async fn a_password_refused_is_answered_with_its_code(live: Arc<Live>) {
    let mut server = live.server(Versions::ALL);
    server.password = format!("not {}", live.password);
    let pool = Pool::new(server, NonZeroUsize::MIN).expect("a pool");
    let refused = pool.get().await.map(|_| ());
    assert_eq!(
        failure_code(refused.expect_err("refused")),
        "Neo.ClientError.Security.Unauthorized"
    );
}

type Check = fn(Arc<Live>, Versions) -> Pin<Box<dyn Future<Output = ()> + Send>>;

/// `check` in a task of its own, so that one that fails is reported and the
/// others still run.
async fn held(named: String, check: Pin<Box<dyn Future<Output = ()> + Send>>) -> Option<String> {
    match tokio::spawn(check).await {
        Ok(()) => {
            println!("ok      {named}");
            None
        }
        Err(_) => {
            println!("FAILED  {named}");
            Some(named)
        }
    }
}

async fn run() -> bool {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [host, port, user, database, stage] = arguments.as_slice() else {
        eprintln!(
            "usage: bolt_live <host> <bolt port> <user> <database> <untrusted|trusted>, with the password on standard input"
        );
        return false;
    };
    let stage = match stage.as_str() {
        "untrusted" => Stage::Untrusted,
        "trusted" => Stage::Trusted,
        other => {
            eprintln!("the stage is untrusted or trusted, not {other}");
            return false;
        }
    };
    let mut password = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut password)
        .expect("the password on standard input");
    let live = Live {
        host: host.clone(),
        port: port.parse().expect("a port"),
        user: user.clone(),
        password: password.trim_end_matches('\n').to_owned(),
        database: database.clone(),
        transport: Transport::Plain,
    };
    let checks: [(&str, Check); 22] = [
        ("the handshake chooses and signs in", |live, versions| {
            Box::pin(the_handshake_chooses_and_signs_in(live, versions))
        }),
        (
            "a statement runs on its own in the database",
            |live, versions| Box::pin(a_statement_runs_on_its_own_in_the_database(live, versions)),
        ),
        ("every marker is answered back as sent", |live, versions| {
            Box::pin(every_marker_is_answered_back_as_sent(live, versions))
        }),
        (
            "every temporal and spatial value is answered back as sent",
            |live, versions| {
                Box::pin(every_temporal_and_spatial_value_is_answered_back_as_sent(
                    live, versions,
                ))
            },
        ),
        (
            "temporal and spatial values Neo4j makes are read as their fields",
            |live, versions| {
                Box::pin(
                    temporal_and_spatial_values_neo4j_makes_are_read_as_their_fields(
                        live, versions,
                    ),
                )
            },
        ),
        ("a transaction committed stays", |live, versions| {
            Box::pin(a_transaction_committed_stays(live, versions))
        }),
        (
            "a transaction rolled back leaves nothing",
            |live, versions| Box::pin(a_transaction_rolled_back_leaves_nothing(live, versions)),
        ),
        (
            "a failure is answered with its code and reset",
            |live, versions| {
                Box::pin(a_failure_is_answered_with_its_code_and_reset(
                    live, versions,
                ))
            },
        ),
        ("a failure in a transaction ends it", |live, versions| {
            Box::pin(a_failure_in_a_transaction_ends_it(live, versions))
        }),
        (
            "a node and a relationship are answered",
            |live, versions| Box::pin(a_node_and_a_relationship_are_answered(live, versions)),
        ),
        (
            "a path walked against its relationship keeps its direction",
            |live, versions| {
                Box::pin(a_path_walked_against_its_relationship_keeps_its_direction(
                    live, versions,
                ))
            },
        ),
        (
            "a path of no relationship is its start",
            |live, versions| Box::pin(a_path_of_no_relationship_is_its_start(live, versions)),
        ),
        (
            "a longer path holds the relationships Neo4j answers",
            |live, versions| {
                Box::pin(a_longer_path_holds_the_relationships_neo4j_answers(
                    live, versions,
                ))
            },
        ),
        (
            "a transaction dropped open is not kept",
            |live, versions| Box::pin(a_transaction_dropped_open_is_not_kept(live, versions)),
        ),
        (
            "an idle connection Neo4j killed is not lent again",
            |live, versions| {
                Box::pin(an_idle_connection_neo4j_killed_is_not_lent_again(
                    live, versions,
                ))
            },
        ),
        ("a database not there is refused", |live, versions| {
            Box::pin(a_database_not_there_is_refused(live, versions))
        }),
        ("many tasks share a few connections", |live, versions| {
            Box::pin(many_tasks_share_a_few_connections(live, versions))
        }),
        ("a commit hands back its bookmark", |live, versions| {
            Box::pin(a_commit_hands_back_its_bookmark(live, versions))
        }),
        (
            "a statement on its own hands back its bookmark",
            |live, versions| {
                Box::pin(a_statement_on_its_own_hands_back_its_bookmark(
                    live, versions,
                ))
            },
        ),
        (
            "a bookmark is waited for on another connection",
            |live, versions| {
                Box::pin(a_bookmark_is_waited_for_on_another_connection(
                    live, versions,
                ))
            },
        ),
        (
            "a malformed bookmark is refused with its code",
            |live, versions| {
                Box::pin(a_malformed_bookmark_is_refused_with_its_code(
                    live, versions,
                ))
            },
        ),
        (
            "several bookmarks are waited for at once",
            |live, versions| Box::pin(several_bookmarks_are_waited_for_at_once(live, versions)),
        ),
    ];
    if let Stage::Untrusted = stage {
        let named = "bolt+s: a certificate no root vouches for is refused".to_owned();
        let check = a_certificate_no_root_vouches_for_is_refused(Arc::new(live));
        return held(named, Box::pin(check)).await.is_none();
    }
    let mut failed = BTreeSet::new();
    let wiping = live.pool(Versions::ALL, 1);
    for transport in [Transport::Plain, Transport::Tls] {
        let over = Arc::new(live.over(transport));
        let proposals = std::iter::once(Versions::ALL).chain(Version::ALL.map(Versions::only));
        for versions in proposals {
            for (name, check) in checks {
                wipe(&wiping).await;
                let named = format!("{}, {versions}: {name}", scheme(transport));
                failed.extend(held(named, check(Arc::clone(&over), versions)).await);
            }
        }
    }
    wipe(&wiping).await;
    wiping.close().await.expect("GOODBYE");
    // Once, last, so that Neo4j's lock on repeated failures can't touch the
    // checks before it.
    failed.extend(
        held(
            "bolt: a password refused is answered with its code".to_owned(),
            Box::pin(a_password_refused_is_answered_with_its_code(Arc::new(live))),
        )
        .await,
    );
    failed.is_empty()
}

#[tokio::main(flavor = "multi_thread")]
async fn main() -> std::process::ExitCode {
    rustls::crypto::ring::default_provider()
        .install_default()
        .expect("the process's crypto provider, installed once");
    if run().await {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}
