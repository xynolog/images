"""Scratch for the graph spike, deleted with it: what the launcher's Neo4j answers over its Query API.

`python3 neo4j.py <base-url> <database> <password-file>`. The login is
`neo4j`, as the launcher's NEO4J_AUTH makes it.

It asks:
- one statement at `POST /db/<db>/query/v2`, a node's and a relationship's
  answers (plain and typed), and what each kind of failure answers;
- the explicit transactions at `/query/v2/tx`: begin, a statement, commit,
  rollback, and a failing statement inside one;
- `delete_resource` as one statement, against the store's own three
  statements run as the oracle, on twin seeded sets;
- `update_annotation`'s write as one statement, unguarded and guarded by
  what was read, against the store's read-then-write as the oracle, and the
  guard against a write that lands between the read and the guarded write.
"""

from __future__ import annotations

import base64
import json
import sys

from ask import Answer, ask, result, section, wait_until

base, database, password_file = sys.argv[1:4]
with open(password_file) as kept:
    password = kept.read().strip()
LOGIN = "Basic " + base64.b64encode(f"neo4j:{password}".encode()).decode()
QUERY = f"{base}/db/{database}/query/v2"
PLAIN = {"Authorization": LOGIN, "Accept": "application/json"}


def cypher(label: str, statement: str, parameters: dict | None = None, *, url: str = QUERY, headers: dict | None = None, extra: dict | None = None, quiet: bool = False) -> Answer:
    body: dict = {"statement": statement}
    if parameters is not None:
        body["parameters"] = parameters
    body.update(extra or {})
    return ask(label, "POST", url, body, PLAIN if headers is None else headers, quiet=quiet)


def rows(answer: Answer) -> list[dict]:
    document = answer.json()
    data = document.get("data") if isinstance(document, dict) else None
    if not isinstance(data, dict):
        return []
    return [dict(zip(data.get("fields", []), row)) for row in data.get("values", [])]


# ── An explicit transaction, as the Query API offers one ──────────────────


class Transaction:
    def __init__(self, label: str, statement: str | None = None, parameters: dict | None = None):
        body: dict = {}
        if statement is not None:
            body["statement"] = statement
        if parameters is not None:
            body["parameters"] = parameters
        self.begun = ask(f"{label}: begin, POST …/tx", "POST", f"{QUERY}/tx", body, PLAIN)
        document = self.begun.json()
        transaction = document.get("transaction") if isinstance(document, dict) else None
        self.id = transaction.get("id") if isinstance(transaction, dict) else None
        self.headers = dict(PLAIN)
        affinity = self.begun.headers.get("neo4j-cluster-affinity")
        if affinity:
            self.headers["neo4j-cluster-affinity"] = affinity
        self.label = label

    def run(self, step: str, statement: str, parameters: dict | None = None) -> Answer:
        if self.id is None:
            print(f"SKIPPED {self.label}: {step}: no transaction id was answered")
            return Answer(None)
        return cypher(f"{self.label}: {step}, POST …/tx/<id>", statement, parameters, url=f"{QUERY}/tx/{self.id}", headers=self.headers)

    def commit(self, body: dict | None = None) -> Answer:
        if self.id is None:
            print(f"SKIPPED {self.label}: commit: no transaction id was answered")
            return Answer(None)
        return ask(f"{self.label}: commit, POST …/tx/<id>/commit", "POST", f"{QUERY}/tx/{self.id}/commit", body if body is not None else {}, self.headers)

    def rollback(self) -> Answer:
        if self.id is None:
            print(f"SKIPPED {self.label}: rollback: no transaction id was answered")
            return Answer(None)
        return ask(f"{self.label}: rollback, DELETE …/tx/<id>", "DELETE", f"{QUERY}/tx/{self.id}", None, self.headers)


def count(label: str, statement: str, parameters: dict | None = None) -> object:
    found = rows(cypher(label, statement, parameters))
    return found[0].get("n") if found else None


# ── The store's statements (shared/python/graph/src/xynolog_graph/neo4j.py) ─

SCHEMA = (
    "CREATE CONSTRAINT doc_id IF NOT EXISTS FOR (d:Resource) REQUIRE d.id IS UNIQUE",
    "CREATE CONSTRAINT sel_id IF NOT EXISTS FOR (s:Annotation) REQUIRE s.id IS UNIQUE",
    "CREATE INDEX doc_name IF NOT EXISTS FOR (d:Resource) ON (d.name)",
    "CREATE INDEX doc_entity_types IF NOT EXISTS FOR (d:Resource) ON (d.entityTypes)",
    "CREATE INDEX sel_doc_id IF NOT EXISTS FOR (s:Annotation) ON (s.resourceId)",
)
WITH_TAGS = "OPTIONAL MATCH (a)-[:TAGGED_AS]->(et:EntityType) RETURN a, collect(et.name) AS tags"
EDGES = """
    FOREACH (tag IN $tags |
      MERGE (et:EntityType {name: tag})
      CREATE (a)-[:TAGGED_AS]->(et)
    )
    FOREACH (target IN $linked |
      MERGE (to:Resource {id: target})
      ON CREATE SET to.stub = true
      CREATE (a)-[:REFERENCES]->(to)
    )
"""
DELETE_RESOURCE_STORE = (
    "MATCH (own:Annotation)-[:BELONGS_TO]->(:Resource {id: $id}) DETACH DELETE own",
    "MATCH (d:Resource {id: $id}) WHERE NOT EXISTS { (:Annotation)-[:REFERENCES]->(d) } DETACH DELETE d",
    "MATCH (d:Resource {id: $id}) SET d = {id: $id, stub: true}",
)
# One statement, deciding whether the resource stays a stub AFTER its own annotations are deleted in the same
# statement: it relies on the statement seeing its own deletes.
DELETE_RESOURCE_AFTER = """
MATCH (d:Resource {id: $id})
OPTIONAL MATCH (own:Annotation)-[:BELONGS_TO]->(d)
DETACH DELETE own
WITH DISTINCT d
WITH d, EXISTS { (:Annotation)-[:REFERENCES]->(d) } AS linked
FOREACH (_ IN CASE WHEN linked THEN [1] ELSE [] END | SET d = {id: $id, stub: true})
FOREACH (_ IN CASE WHEN linked THEN [] ELSE [1] END | DETACH DELETE d)
RETURN linked
"""
# One statement, deciding BEFORE anything is deleted: linked from an annotation that is not its own.
DELETE_RESOURCE_BEFORE = """
MATCH (d:Resource {id: $id})
WITH d, EXISTS { MATCH (other:Annotation)-[:REFERENCES]->(d) WHERE NOT EXISTS { (other)-[:BELONGS_TO]->(d) } } AS linked
OPTIONAL MATCH (own:Annotation)-[:BELONGS_TO]->(d)
DETACH DELETE own
WITH DISTINCT d, linked
FOREACH (_ IN CASE WHEN linked THEN [1] ELSE [] END | SET d = {id: $id, stub: true})
FOREACH (_ IN CASE WHEN linked THEN [] ELSE [1] END | DETACH DELETE d)
RETURN linked
"""
ALL_LABELS = "Assessing:Commenting:Highlighting:Linking:Tagging"
UPDATE_WRITE_STORE = (  # the label it removes is the current motivation's, from the read
    "MATCH (a:Annotation {id: $id}) REMOVE a:{was} SET a = $properties, a:{now} "
    "WITH a OPTIONAL MATCH (a)-[stale:TAGGED_AS|REFERENCES]->() DELETE stale WITH DISTINCT a " + EDGES + "RETURN a"
)
UPDATE_WRITE_ONE = (  # no label from the read: every motivation's label goes
    "MATCH (a:Annotation {id: $id}) REMOVE a:" + ALL_LABELS + " SET a = $properties, a:{now} "
    "WITH a OPTIONAL MATCH (a)-[stale:TAGGED_AS|REFERENCES]->() DELETE stale WITH DISTINCT a " + EDGES + "RETURN a"
)
UPDATE_WRITE_GUARDED = (  # written only where the row and its tags are still what was read
    "MATCH (a:Annotation {id: $id}) "
    "WHERE properties(a) = $read AND COLLECT { MATCH (a)-[:TAGGED_AS]->(et:EntityType) RETURN et.name ORDER BY et.name } = $readTags "
    "REMOVE a:" + ALL_LABELS + " SET a = $properties, a:{now} "
    "WITH a OPTIONAL MATCH (a)-[stale:TAGGED_AS|REFERENCES]->() DELETE stale WITH DISTINCT a " + EDGES + "RETURN a"
)

# Every node whose id starts with the set's prefix, with its labels, properties and outgoing edges.
DUMP = """
MATCH (n) WHERE n.id STARTS WITH $p
OPTIONAL MATCH (n)-[r]->(m)
WITH n, [x IN collect([type(r), coalesce(m.id, 'EntityType:' + m.name)]) WHERE x[0] IS NOT NULL] AS out
RETURN n.id AS id, labels(n) AS labels, properties(n) AS props, out ORDER BY id
"""


def dump(prefix: str) -> list[dict]:
    """The set's nodes and edges, each id with its prefix taken off, so twin sets compare."""
    found = rows(cypher(f"dump {prefix}", DUMP, {"p": prefix}))

    def bare(value: object) -> object:
        if isinstance(value, str) and value.startswith(prefix):
            return value[len(prefix):]
        if isinstance(value, list):
            return [bare(each) for each in value]
        if isinstance(value, dict):
            return {key: bare(each) for key, each in value.items()}
        return value

    return sorted(
        ({"id": bare(row["id"]), "labels": sorted(row["labels"]), "props": bare(row["props"]), "out": sorted(bare(row["out"]))} for row in found),
        key=lambda row: row["id"],
    )


def compare(name: str, sets: dict[str, list[dict]]) -> None:
    first_name, first = next(iter(sets.items()))
    for other_name, other in sets.items():
        if other_name == first_name:
            continue
        same = json.dumps(first, sort_keys=True) == json.dumps(other, sort_keys=True)
        result(f"{name}: {other_name} against {first_name}", "SAME" if same else "DIFFERENT", other if not same else "")
    result(f"{name}: what {first_name} left", "DUMP", first)


# ── The parts ────────────────────────────────────────────────────────────


def ready() -> None:
    wait_until("neo4j query API", lambda: cypher("ready?", "RETURN 1 AS one", quiet=True).status in (200, 202), 240)


def discovery() -> None:
    ask("discovery, GET /", "GET", f"{base}/", None, {"Accept": "application/json"})
    cypher("version", "CALL dbms.components() YIELD name, versions, edition RETURN name, versions, edition")


def one_statement() -> None:
    answer = cypher("one statement", "RETURN 1 AS one, 'two' AS two")
    result("one statement at /query/v2", str(answer.status), rows(answer))
    cypher("parameters", "RETURN $text AS text, $list AS list, $map AS map", {"text": "it's \"q\" \\ \n ü 🧵", "list": [1, "two", 3.5, None, True], "map": {"k": ["v"]}})
    cypher(
        "a node, a relationship, a path, a list and a map: plain JSON",
        "CREATE p = (n:Spike {name: 'n', tags: ['a', 'b'], when: '2026-12-17T00:00:00Z'})-[r:LINKS {weight: 1.5}]->(m:Spike {name: 'm'}) "
        "RETURN n, r, m, p, [1, 'two', 3.5] AS list, {k: 'v', n: 1} AS map, count { (n)--() } AS degree",
    )
    for accept in ("application/vnd.neo4j.query", "application/vnd.neo4j.query+json"):
        cypher(
            f"the same shapes, typed: Accept {accept}",
            "MATCH p = (n:Spike {name: 'n'})-[r:LINKS]->(m) RETURN n, r, p, [1, 'two', 3.5] AS list, {k: 'v', n: 1} AS map, 1 AS int, 1.5 AS float, null AS nothing",
            headers={"Authorization": LOGIN, "Accept": accept},
        )
    cypher("a write's counters: includeCounters", "MATCH (n:Spike) DETACH DELETE n", extra={"includeCounters": True})
    cypher("no rows", "MATCH (n:Nothing) RETURN n")


def failures() -> None:
    for statement in SCHEMA:
        cypher("the store's schema", statement)
    answer = cypher("failure: a syntax error", "RETURN 1 +")
    result("failure: syntax error", str(answer.status), answer.json())
    answer = cypher("failure: at run time, division by zero", "RETURN 1 / 0 AS n")
    result("failure: run time", str(answer.status), answer.json())
    cypher("failure: a constraint (first write)", "CREATE (:Resource {id: 'spike-duplicate'})")
    answer = cypher("failure: a constraint (second write)", "CREATE (:Resource {id: 'spike-duplicate'})")
    result("failure: constraint", str(answer.status), answer.json())
    answer = cypher("failure: a missing parameter", "RETURN $nope AS n")
    result("failure: missing parameter", str(answer.status), answer.json())
    answer = cypher("failure: a database that does not exist", "RETURN 1", url=f"{base}/db/no-such-database/query/v2")
    result("failure: no such database", str(answer.status), answer.json())
    answer = cypher("failure: a wrong password", "RETURN 1", headers={"Authorization": "Basic " + base64.b64encode(b"neo4j:wrong").decode(), "Accept": "application/json"})
    result("failure: wrong password", str(answer.status), answer.body.decode("utf-8", "replace"))
    answer = cypher("failure: no Authorization header", "RETURN 1", headers={"Accept": "application/json"})
    result("failure: no login", str(answer.status), answer.body.decode("utf-8", "replace"))
    answer = ask("failure: a body with no statement", "POST", QUERY, {}, PLAIN)
    result("failure: no statement", str(answer.status), answer.body.decode("utf-8", "replace"))
    cypher("clean up", "MATCH (n:Resource {id: 'spike-duplicate'}) DELETE n")


def transactions() -> None:
    work = Transaction("transaction to commit", "CREATE (n:TxSpike {v: 1}) RETURN n")
    result("tx: begin", str(work.begun.status), {"id": work.id, "body": work.begun.json()})
    second = work.run("a second statement", "CREATE (n:TxSpike {v: 2}) RETURN n")
    result("tx: a statement in it", str(second.status), rows(second))
    result("tx: seen from outside before commit", "COUNT", count("outside, before commit", "MATCH (n:TxSpike) RETURN count(n) AS n"))
    inside = work.run("what it sees itself", "MATCH (n:TxSpike) RETURN count(n) AS n")
    result("tx: seen from inside before commit", "COUNT", rows(inside))
    committed = work.commit({"statement": "MATCH (n:TxSpike) RETURN count(n) AS n"})
    result("tx: commit carrying a statement", str(committed.status), committed.json())
    if committed.status is None or committed.status >= 300:
        committed = work.commit()
        result("tx: commit with an empty body", str(committed.status), committed.json())
    result("tx: seen from outside after commit", "COUNT", count("outside, after commit", "MATCH (n:TxSpike) RETURN count(n) AS n"))

    undone = Transaction("transaction to roll back", "CREATE (n:TxRollback {v: 1}) RETURN n")
    rolled = undone.rollback()
    result("tx: rollback by DELETE", str(rolled.status), rolled.body.decode("utf-8", "replace"))
    result("tx: after rollback", "COUNT", count("after rollback", "MATCH (n:TxRollback) RETURN count(n) AS n"))
    after = undone.run("a statement after rollback", "RETURN 1 AS one")
    result("tx: a statement after rollback", str(after.status), after.json())

    failing = Transaction("transaction with a failing statement", "CREATE (n:TxFail {v: 1}) RETURN n")
    failed = failing.run("a syntax error", "RETURN 1 +")
    result("tx: a failing statement in it", str(failed.status), failed.json())
    still = failing.run("a good statement after it", "MATCH (n:TxFail) RETURN count(n) AS n")
    result("tx: a statement after the failing one", str(still.status), still.json())
    late = failing.commit()
    result("tx: commit after the failing statement", str(late.status), late.json())
    result("tx: what the failed transaction left", "COUNT", count("after the failed transaction", "MATCH (n:TxFail) RETURN count(n) AS n"))

    empty = Transaction("transaction begun with no statement")
    result("tx: begin with no statement", str(empty.begun.status), empty.begun.json())
    empty.rollback()


def seed_for_delete(prefix: str) -> None:
    cypher(
        f"seed {prefix}",
        """
        MERGE (person:EntityType {name: 'Person'})
        CREATE (own:Resource {id: $p + 'own', name: 'own'})
        CREATE (a1:Annotation:Commenting {id: $p + 'a1', resourceId: $p + 'own', motivation: 'commenting'})-[:BELONGS_TO]->(own)
        CREATE (a1)-[:TAGGED_AS]->(person)
        CREATE (a2:Annotation:Highlighting {id: $p + 'a2', resourceId: $p + 'own', motivation: 'highlighting'})-[:BELONGS_TO]->(own)
        CREATE (linked:Resource {id: $p + 'linked', name: 'linked'})
        CREATE (a3:Annotation:Commenting {id: $p + 'a3', resourceId: $p + 'linked', motivation: 'commenting'})-[:BELONGS_TO]->(linked)
        CREATE (other:Resource {id: $p + 'other', name: 'other'})
        CREATE (a4:Annotation:Linking {id: $p + 'a4', resourceId: $p + 'other', motivation: 'linking', source: $p + 'linked'})-[:BELONGS_TO]->(other)
        CREATE (a4)-[:REFERENCES]->(linked)
        CREATE (self:Resource {id: $p + 'self', name: 'self'})
        CREATE (a5:Annotation:Linking {id: $p + 'a5', resourceId: $p + 'self', motivation: 'linking', source: $p + 'self'})-[:BELONGS_TO]->(self)
        CREATE (a5)-[:REFERENCES]->(self)
        CREATE (bare:Resource {id: $p + 'bare', name: 'bare'})
        CREATE (both:Resource {id: $p + 'both', name: 'both'})
        CREATE (a6:Annotation:Linking {id: $p + 'a6', resourceId: $p + 'both', motivation: 'linking', source: $p + 'both'})-[:BELONGS_TO]->(both)
        CREATE (a6)-[:REFERENCES]->(both)
        CREATE (a7:Annotation:Linking {id: $p + 'a7', resourceId: $p + 'other', motivation: 'linking', source: $p + 'both'})-[:BELONGS_TO]->(other)
        CREATE (a7)-[:REFERENCES]->(both)
        """,
        {"p": prefix},
    )


DELETED = ("own", "linked", "self", "bare", "both", "absent", "linked")  # the last: a stub, deleted again


def delete_resource() -> None:
    # The oracle: the store's three statements, in one explicit transaction per id.
    seed_for_delete("store-")
    seed_for_delete("after-")
    seed_for_delete("before-")
    before = dump("store-")
    for name in DELETED:
        work = Transaction(f"delete_resource as the store does, {name}", DELETE_RESOURCE_STORE[0], {"id": "store-" + name})
        if work.id is None:
            print("NOTE no explicit transaction: the oracle's three statements run one by one")
            for statement in DELETE_RESOURCE_STORE:
                cypher(f"delete_resource as the store does, {name}, no transaction", statement, {"id": "store-" + name})
            continue
        for step, statement in enumerate(DELETE_RESOURCE_STORE[1:], start=2):
            work.run(f"statement {step}", statement, {"id": "store-" + name})
        work.commit()
    for prefix, statement in (("after-", DELETE_RESOURCE_AFTER), ("before-", DELETE_RESOURCE_BEFORE)):
        for name in DELETED:
            answer = cypher(f"delete_resource as one statement ({prefix[:-1]}), {name}", statement, {"id": prefix + name}, extra={"includeCounters": True})
            result(f"delete_resource one statement ({prefix[:-1]}), {name}", str(answer.status), rows(answer))
    result("delete_resource: the seeded set", "DUMP", before)
    compare("delete_resource", {"store": dump("store-"), "one statement, decided after deleting": dump("after-"), "one statement, decided before deleting": dump("before-")})


def seed_for_update(prefix: str) -> None:
    cypher(
        f"seed {prefix}",
        """
        MERGE (person:EntityType {name: 'Person'})
        MERGE (place:EntityType {name: 'Place'})
        CREATE (on:Resource {id: $p + 'on', name: 'on'})
        CREATE (old:Resource {id: $p + 'old-target', name: 'old target'})
        CREATE (u:Annotation:Commenting {id: $p + 'u', resourceId: $p + 'on', type: 'Annotation', motivation: 'commenting',
                creator: '{"name":"spike"}', created: '2026-12-17T00:00:00Z', exact: 'quoted'})-[:BELONGS_TO]->(on)
        CREATE (u)-[:TAGGED_AS]->(person)
        CREATE (u)-[:TAGGED_AS]->(place)
        """,
        {"p": prefix},
    )


def updated_properties(prefix: str) -> dict:
    """What the codec would compute from the read: the annotation becomes a link to a resource the graph lacks."""
    return {
        "id": prefix + "u",
        "resourceId": prefix + "on",
        "type": "Annotation",
        "motivation": "linking",
        "creator": '{"name":"spike"}',
        "created": "2026-12-17T00:00:00Z",
        "exact": "quoted",
        "source": prefix + "new-target",
        "modified": "2026-12-17T01:00:00Z",
    }


def update_parameters(prefix: str) -> dict:
    return {"id": prefix + "u", "properties": updated_properties(prefix), "tags": ["Person"], "linked": [prefix + "new-target"]}


def read_annotation(label: str, prefix: str, transaction: Transaction | None = None) -> tuple[dict, list[str]]:
    statement = "MATCH (a:Annotation {id: $id}) " + WITH_TAGS
    answer = transaction.run(label, statement, {"id": prefix + "u"}) if transaction else cypher(label, statement, {"id": prefix + "u"})
    found = rows(answer)
    if not found:
        return {}, []
    node = found[0].get("a")
    properties = node.get("properties", node) if isinstance(node, dict) else {}
    return properties, sorted(found[0].get("tags") or [])


def update_annotation() -> None:
    for prefix in ("store-u-", "one-u-", "guarded-u-", "race-u-", "race-tags-u-"):
        seed_for_update(prefix)
    result("update_annotation: the seeded set", "DUMP", dump("store-u-"))

    # The oracle: the store's read, then its write, in one explicit transaction.
    work = Transaction("update_annotation as the store does", "RETURN 1 AS begun")
    if work.id is None:
        print("NOTE no explicit transaction: the oracle reads and writes one statement at a time")
        read_annotation("read", "store-u-")
        cypher("write", UPDATE_WRITE_STORE.replace("{was}", "Commenting").replace("{now}", "Linking"), update_parameters("store-u-"))
    else:
        read_annotation("read", "store-u-", work)
        work.run("write", UPDATE_WRITE_STORE.replace("{was}", "Commenting").replace("{now}", "Linking"), update_parameters("store-u-"))
        work.commit()

    # The write as one statement that needs no label from the read.
    answer = cypher("update_annotation's write, one statement, every motivation's label removed", UPDATE_WRITE_ONE.replace("{now}", "Linking"), update_parameters("one-u-"))
    result("update_annotation write, one statement", str(answer.status), rows(answer))

    # The write guarded by the read: read, then write only where the row and its tags are as read.
    read, tags = read_annotation("guarded: the read", "guarded-u-")
    answer = cypher("guarded: the write, the row unchanged since the read", UPDATE_WRITE_GUARDED.replace("{now}", "Linking"), {**update_parameters("guarded-u-"), "read": read, "readTags": tags})
    result("update_annotation guarded write, unchanged", str(answer.status), {"rows": len(rows(answer))})
    compare("update_annotation", {"store": dump("store-u-"), "one statement": dump("one-u-"), "guarded": dump("guarded-u-")})

    # Another writer between the read and the guarded write: the guarded write must answer no row and write nothing.
    read, tags = read_annotation("race: the read", "race-u-")
    cypher("race: another writer changes the row", "MATCH (a:Annotation {id: $id}) SET a.exact = 'changed by another writer'", {"id": "race-u-u"})
    answer = cypher("race: the guarded write, on a stale read", UPDATE_WRITE_GUARDED.replace("{now}", "Linking"), {**update_parameters("race-u-"), "read": read, "readTags": tags})
    result("update_annotation guarded write, row changed since the read", str(answer.status), {"rows": len(rows(answer))})
    result("update_annotation guarded write, row changed: what is held", "DUMP", dump("race-u-"))

    read, tags = read_annotation("race on tags: the read", "race-tags-u-")
    cypher("race on tags: another writer adds a tag", "MATCH (a:Annotation {id: $id}) MERGE (et:EntityType {name: 'Org'}) CREATE (a)-[:TAGGED_AS]->(et)", {"id": "race-tags-u-u"})
    answer = cypher("race on tags: the guarded write, on a stale read", UPDATE_WRITE_GUARDED.replace("{now}", "Linking"), {**update_parameters("race-tags-u-"), "read": read, "readTags": tags})
    result("update_annotation guarded write, tags changed since the read", str(answer.status), {"rows": len(rows(answer))})
    result("update_annotation guarded write, tags changed: what is held", "DUMP", dump("race-tags-u-"))


section("ready", ready)
section("discovery", discovery)
section("one statement, and the shapes answered", one_statement)
section("failures", failures)
section("explicit transactions", transactions)
section("delete_resource as one statement", delete_resource)
section("update_annotation as one statement", update_annotation)
