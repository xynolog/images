//! What the tests of Protocol's tables share.

use std::path::{Path, PathBuf};

use jiff::Timestamp;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use xynolog::read_as;
use xynolog::service_tables::{steward_rules, steward_words};
use xynolog::types::{FailureClass, StewardRulesDefinitionsItem, StewardRulesRulesItem};
use xynolog_protocol_data::{StewardRuleCases, steward_rule_cases};
use xynolog_steward::rules::{Rule, Words};

pub fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol")
}

pub fn rule_cases() -> StewardRuleCases {
    steward_rule_cases(&protocol()).expect("the table of the rules' cases reads as its type")
}

/// What the cases state, as the table of the rules has it.
fn as_the_table_has_it<T: DeserializeOwned>(stated: impl Serialize) -> T {
    let stated = serde_json::to_value(stated).expect("it writes as JSON");
    serde_json::from_value(stated).expect("what the cases state is as the table has it")
}

/// Protocol's rules, and the one that is nobody's beside them.
pub fn stated() -> Vec<StewardRulesRulesItem> {
    let own = rule_cases().rules.into_iter().map(as_the_table_has_it);
    let table = steward_rules().expect("the SDK holds the table of the rules");
    table.rules.into_iter().chain(own).collect()
}

/// The words Protocol defines, and those that are defined for the rule that
/// is nobody's.
pub fn definitions() -> Vec<StewardRulesDefinitionsItem> {
    let own = rule_cases()
        .definitions
        .into_iter()
        .map(as_the_table_has_it);
    let table = steward_rules().expect("the SDK holds the table of the rules");
    table.definitions.into_iter().chain(own).collect()
}

pub fn words() -> Words {
    let facts = steward_words().expect("the SDK holds the table of the words");
    Words::read(&facts, &definitions()).unwrap_or_else(|unread| panic!("{unread}"))
}

pub fn rules() -> Vec<Rule> {
    let words = words();
    stated()
        .iter()
        .map(|rule| Rule::read(rule, &words).unwrap_or_else(|unread| panic!("{unread}")))
        .collect()
}

pub fn time(stated: &str) -> Timestamp {
    stated
        .parse()
        .unwrap_or_else(|error| panic!("{stated} is no time: {error}"))
}

/// A failure's class, as each case table spells it.
pub fn class(spelled: &str) -> FailureClass {
    read_as(Value::String(spelled.to_owned())).expect("a class the wire has")
}
