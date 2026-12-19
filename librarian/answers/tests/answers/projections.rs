use xynolog::protocol_data::service_telemetry_telemetry;
use xynolog_librarian_answers::reads::Projection;

use crate::table::{protocol, wire};

#[test]
fn what_a_gather_went_without_is_counted_by_the_words_the_telemetry_table_lists() {
    let table = service_telemetry_telemetry(&protocol()).expect("the telemetry table is read");
    let metrics = wire(&table.metrics);
    let degraded = metrics
        .as_array()
        .expect("the metrics are a list")
        .iter()
        .find(|metric| metric["name"] == "xynolog.gather.degraded")
        .expect("the table has the count of degraded gathers");

    let words: Vec<&str> = Projection::ALL
        .into_iter()
        .map(Projection::as_str)
        .collect();
    assert_eq!(degraded["attributes"][0]["key"], "projection");
    assert_eq!(degraded["attributes"][0]["values"], wire(&words));
}
