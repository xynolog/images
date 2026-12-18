//! Neo4j's Query API, over HTTP: a statement is `POST /db/<database>/query/v2`,
//! which the server runs in a transaction of its own. Every request signs in
//! with HTTP's basic scheme and asks for plain JSON.
//!
//! Neo4j answers a statement that failed while it ran with 202, as it does
//! one that ran, and puts the failure in `errors`; one it could not compile
//! is a 4xx with the same `errors`. So `errors` is read in every answer,
//! whatever its status.

use reqwest::header::{ACCEPT, HeaderValue};
use reqwest::{Client, StatusCode, Url};
use serde::Deserialize;
use serde_json::{Value, json};
use xynolog_graph::store::GraphError;

use super::connection::{Row, Statement};

const JSON: HeaderValue = HeaderValue::from_static("application/json");

pub(crate) struct QueryApi {
    client: Client,
    /// `…/db/<database>/query/v2`.
    query: Url,
    user: String,
    password: String,
}

/// An answer, as Neo4j writes one. What else it holds (bookmarks, counters,
/// notifications) the store has no use for.
#[derive(Deserialize)]
struct Answered {
    data: Option<Data>,
    errors: Option<Vec<Said>>,
}

#[derive(Deserialize)]
struct Data {
    fields: Vec<String>,
    values: Vec<Vec<Value>>,
}

#[derive(Deserialize)]
struct Said {
    code: String,
    message: String,
}

impl QueryApi {
    /// The Query API of the server at `root`, for `database`. Nothing is
    /// asked of it yet.
    pub(crate) fn new(
        root: Url,
        user: &str,
        password: &str,
        database: &str,
    ) -> Result<QueryApi, GraphError> {
        let mut query = root.clone();
        query
            .path_segments_mut()
            .map_err(|()| GraphError::Unreached(format!("{root} is no server's root")))?
            .clear()
            .extend(["db", database, "query", "v2"]);
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|failed| {
                GraphError::Unreached(format!("no HTTP client for the Query API: {failed}"))
            })?;
        Ok(QueryApi {
            client,
            query,
            user: user.to_owned(),
            password: password.to_owned(),
        })
    }

    /// `statement`, in a transaction of its own, and every record it
    /// answers.
    pub(crate) async fn run(&self, statement: &Statement) -> Result<Vec<Row>, GraphError> {
        let answered = self.ask(self.query.clone(), statement).await?;
        rows(answered.data)
    }

    async fn ask(&self, url: Url, statement: &Statement) -> Result<Answered, GraphError> {
        let answer = self
            .client
            .post(url.clone())
            .basic_auth(&self.user, Some(&self.password))
            .header(ACCEPT, JSON)
            .json(&json!({
                "statement": statement.text,
                "parameters": statement.parameters,
            }))
            .send()
            .await
            .map_err(|failed| {
                GraphError::Unreached(format!(
                    "the Query API at {url} could not be reached: {failed}"
                ))
            })?;
        let status = answer.status();
        let body = answer.bytes().await.map_err(|failed| {
            GraphError::Unreached(format!(
                "the Query API at {url} broke off its answer: {failed}"
            ))
        })?;
        read(status, &body)
    }
}

/// An answer's status and body, as the answer the store can take, or what
/// is wrong with it: Neo4j's errors first, whatever the status.
fn read(status: StatusCode, body: &[u8]) -> Result<Answered, GraphError> {
    let Ok(answered) = serde_json::from_slice::<Answered>(body) else {
        return Err(GraphError::Answered(format!(
            "the Query API answered {status} with no answer of Neo4j's: {}",
            String::from_utf8_lossy(&body[..body.len().min(512)])
        )));
    };
    if let Some(errors) = answered
        .errors
        .as_deref()
        .filter(|errors| !errors.is_empty())
    {
        let said: Vec<String> = errors
            .iter()
            .map(|error| format!("{}: {}", error.code, error.message))
            .collect();
        return Err(GraphError::Answered(said.join("; ")));
    }
    if !status.is_success() {
        return Err(GraphError::Answered(format!(
            "the Query API answered {status} and named no error"
        )));
    }
    Ok(answered)
}

/// The records an answer holds, each by its fields' names.
fn rows(data: Option<Data>) -> Result<Vec<Row>, GraphError> {
    let Some(Data { fields, values }) = data else {
        return Err(GraphError::Answered(
            "the Query API answered a statement with no data".to_owned(),
        ));
    };
    values
        .into_iter()
        .map(|record| {
            if record.len() == fields.len() {
                Ok(fields.iter().cloned().zip(record).collect())
            } else {
                Err(GraphError::Answered(format!(
                    "the Query API answered a record of {} values for {} fields",
                    record.len(),
                    fields.len()
                )))
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use reqwest::{StatusCode, Url};
    use serde_json::{Value, json};

    use super::{QueryApi, read, rows};

    fn answered(status: u16, body: &Value) -> Result<Vec<Value>, String> {
        read(
            StatusCode::from_u16(status).expect("a status"),
            body.to_string().as_bytes(),
        )
        .and_then(|answered| rows(answered.data))
        .map(|rows| rows.into_iter().map(Value::Object).collect())
        .map_err(|refused| refused.to_string())
    }

    // The answers below are the ones Neo4j 5.26.28 gave the graph spike
    // (images#111), trimmed.

    #[test]
    fn a_statement_that_ran_is_answered_202_with_its_records() {
        let body = json!({
            "data": {"fields": ["one", "two"], "values": [[1, "two"]]},
            "bookmarks": ["FB:kcwQ"],
        });
        assert_eq!(
            answered(202, &body),
            Ok(vec![json!({"one": 1, "two": "two"})])
        );
    }

    #[test]
    fn a_statement_that_failed_while_it_ran_is_answered_202_and_refused_by_its_errors() {
        let body = json!({
            "data": {"fields": ["n"], "values": []},
            "errors": [{"code": "Neo.ClientError.Statement.ArithmeticError", "message": "/ by zero"}],
        });
        assert_eq!(
            answered(202, &body),
            Err("Neo.ClientError.Statement.ArithmeticError: / by zero".to_owned())
        );
    }

    #[test]
    fn a_statement_neo4j_could_not_take_is_refused_by_its_errors_whatever_the_status() {
        for (status, code, message) in [
            (
                400,
                "Neo.ClientError.Statement.SyntaxError",
                "Invalid input ''",
            ),
            (
                400,
                "Neo.ClientError.Schema.ConstraintValidationFailed",
                "Node(0) already exists with label `Resource` and property `id` = 'r'",
            ),
            (
                401,
                "Neo.ClientError.Security.Unauthorized",
                "Invalid credential.",
            ),
            (
                404,
                "Neo.ClientError.Database.DatabaseNotFound",
                "Graph not found: no-such-database",
            ),
        ] {
            let body = json!({"errors": [{"code": code, "message": message}]});
            assert_eq!(answered(status, &body), Err(format!("{code}: {message}")));
        }
    }

    #[test]
    fn an_answer_that_is_not_neo4js_is_refused_with_its_status() {
        let refused = read(StatusCode::BAD_GATEWAY, b"<html>Bad Gateway</html>")
            .err()
            .expect("refused")
            .to_string();
        assert!(
            refused.starts_with("the Query API answered 502 Bad Gateway with no answer of Neo4j's"),
            "{refused}"
        );
        assert_eq!(
            answered(500, &json!({"data": {"fields": [], "values": []}})),
            Err("the Query API answered 500 Internal Server Error and named no error".to_owned())
        );
    }

    #[test]
    fn a_record_of_another_width_than_its_fields_is_refused() {
        let body = json!({"data": {"fields": ["a", "b"], "values": [["only one"]]}});
        assert_eq!(
            answered(202, &body),
            Err("the Query API answered a record of 1 values for 2 fields".to_owned())
        );
    }

    #[test]
    fn the_database_is_one_segment_of_every_path() {
        // reqwest's TLS takes the process's provider, which a binary installs.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let api = QueryApi::new(
            Url::parse("http://neo4j:7474/").expect("a root"),
            "neo4j",
            "secret",
            "kb-a/b c",
        )
        .expect("a client");
        assert_eq!(
            api.query.as_str(),
            "http://neo4j:7474/db/kb-a%2Fb%20c/query/v2"
        );
    }
}
