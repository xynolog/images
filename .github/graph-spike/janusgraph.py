"""Scratch for the graph spike, deleted with it: what JanusGraph 1.2.0's Gremlin server answers over HTTP.

`python3 janusgraph.py <mode> <base-url>`, where mode is:
- `default`: the image as shipped, which serves WebSocket alone: what an
  HTTP request to it is answered;
- `http`: the image told to serve HTTP by an environment variable: paths,
  bindings, the shapes answered under each Accept header, failures, a
  property named `id`, cardinality, "stored again replaces" as one
  statement, and strings written into a script and read back;
- `lang`: the image told to serve HTTP, with the `gremlin-lang` script
  engine added, by a mounted server file: the same statements and strings
  asked in `gremlin-lang` (TinkerPop's grammar, nearer to what Neptune
  parses than Groovy is) and in Groovy;
- `ids-dash` and `ids`: the image with string vertex ids switched on
  (`graph.set-vertex-id`, `graph.allow-custom-vid-types`, in-memory
  storage), with the relation delimiter as shipped (`-`) and moved to `@`:
  the forms Neptune's documentation gives, keyed on the element's own string
  id (`property(id, 'x')`, `V('x')`), each one traversal, in Groovy and in
  `gremlin-lang`.

Every value is written into the script, never bound, except in the one
probe that asks whether bindings are taken. Every probe keys its vertices on
a neutral property, `xid`, except the probes of a property named `id`.
"""

from __future__ import annotations

import json
import sys

from ask import Answer, ask, result, section, wait_until

mode, base = sys.argv[1:3]
ROOT = base.rstrip("/") + "/"


def gremlin(label: str, script: str, *, language: str | None = None, accept: str | None = None, bindings: dict | None = None, path: str = "", quiet: bool = False) -> Answer:
    body: dict = {"gremlin": script}
    if language is not None:
        body["language"] = language
    if bindings is not None:
        body["bindings"] = bindings
    headers = {} if accept is None else {"Accept": accept}
    return ask(label, "POST", ROOT + path, body, headers, quiet=quiet)


def plain(value: object) -> object:
    """GraphSON's typed values unwrapped: lists, sets and maps as JSON's own, a token key as `T.<name>`."""
    if isinstance(value, dict):
        if set(value) == {"@type", "@value"}:
            kind, inner = value["@type"], value["@value"]
            if kind in ("g:List", "g:Set", "g:BulkSet"):
                return [plain(each) for each in inner]
            if kind == "g:Map":
                keys = [plain(each) for each in inner[::2]]
                return {(key if isinstance(key, str) else json.dumps(key)): plain(each) for key, each in zip(keys, inner[1::2])}
            if kind in ("g:T", "g:Direction"):
                return f"{kind[2:]}.{inner}"
            return plain(inner)
        return {key: plain(each) for key, each in value.items()}
    if isinstance(value, list):
        return [plain(each) for each in value]
    return value


def data(answer: Answer) -> object:
    document = answer.json()
    if not isinstance(document, dict):
        return None
    return plain((document.get("result") or {}).get("data"))


# ── Writers of a Groovy / gremlin-lang string literal ─────────────────────


def _units(character: str) -> list[int]:
    encoded = character.encode("utf-16-be")
    return [int.from_bytes(encoded[at:at + 2], "big") for at in range(0, len(encoded), 2)]


def literal_escaped(text: str) -> str:
    """Single-quoted; backslash, quote, newline, return and tab by their short escapes; every other
    character outside printable ASCII as `\\uXXXX` per UTF-16 unit."""
    out = []
    for character in text:
        if character == "\\":
            out.append("\\\\")
        elif character == "'":
            out.append("\\'")
        elif character == "\n":
            out.append("\\n")
        elif character == "\r":
            out.append("\\r")
        elif character == "\t":
            out.append("\\t")
        elif " " <= character <= "~":
            out.append(character)
        else:
            out.extend(f"\\u{unit:04x}" for unit in _units(character))
    return "'" + "".join(out) + "'"


def literal_raw(text: str) -> str:
    """Single-quoted; backslash, quote, newline and return escaped; everything else as itself."""
    return "'" + text.replace("\\", "\\\\").replace("'", "\\'").replace("\n", "\\n").replace("\r", "\\r") + "'"


def literal_all_unicode(text: str) -> str:
    """Single-quoted; backslash and quote escaped; every character outside printable ASCII, newline included,
    as `\\uXXXX`. Groovy reads a `\\u` escape before it reads the script (as Java does), so a newline
    written this way may end the string."""
    out = []
    for character in text:
        if character == "\\":
            out.append("\\\\")
        elif character == "'":
            out.append("\\'")
        elif " " <= character <= "~":
            out.append(character)
        else:
            out.extend(f"\\u{unit:04x}" for unit in _units(character))
    return "'" + "".join(out) + "'"


WRITERS = {"escaped": literal_escaped, "raw": literal_raw, "all-unicode": literal_all_unicode}
L = literal_escaped  # the writer every statement below uses

STRINGS = [
    "plain",
    "",
    "it's",
    'say "hi"',
    "back\\slash",
    "two \\\\ backslashes",
    "ends with a backslash\\",
    "\\",
    "'",
    "''",
    "line one\nline two",
    "carriage\rreturn\r\n",
    "tab\there",
    "a literal backslash-n: \\n",
    "a literal backslash-u: \\u0041 and \\u0027",
    "$dollar ${1 + 1} $x ${'injected'}",
    "'''triple''' \"\"\"triple\"\"\"",
    "/* comment */ // line",
    "'); g.V().drop(); ('",
    "café naïve 日本語 Ελληνικά",
    "astral: 🧵 𝔘 🇬🇷",
    "combining: e\u0301",
    "line separators: \u2028 \u2029 \u0085",
    "zero width: \u200b\ufeff",
    "nul: \x00 bell: \x07 escape: \x1b",
]


# ── The parts ────────────────────────────────────────────────────────────


def ready() -> None:
    wait_until("janusgraph over HTTP", lambda: gremlin("ready?", "g.V().limit(1).count()", quiet=True).status == 200, 300)


def versions() -> None:
    gremlin("TinkerPop's version", "Gremlin.version()", language="gremlin-groovy")
    gremlin("JanusGraph's version", "org.janusgraph.graphdb.configuration.JanusGraphConstants.VERSION", language="gremlin-groovy")
    gremlin("what the server holds: graph and g", "[graph.toString(), g.toString()]", language="gremlin-groovy")


def default_image() -> None:
    answer = gremlin("the image as shipped: POST / over HTTP", "g.V().count()")
    result("default image, HTTP POST /", str(answer.status), answer.body.decode("utf-8", "replace"))
    answer = ask("the image as shipped: GET /?gremlin=", "GET", ROOT + "?gremlin=g.V().count()")
    result("default image, HTTP GET /", str(answer.status), answer.body.decode("utf-8", "replace"))


def paths_and_bindings() -> None:
    for path in ("", "gremlin"):
        answer = gremlin(f"POST /{path}", "g.V().count()", path=path)
        result(f"path POST /{path}", str(answer.status), answer.body.decode("utf-8", "replace"))
    answer = ask("GET /?gremlin=", "GET", ROOT + "?gremlin=g.V().count()")
    result("path GET /?gremlin=", str(answer.status), answer.body.decode("utf-8", "replace"))
    answer = gremlin("bindings: a value bound, not written", "g.inject(x).map{it.get() + '!'}", bindings={"x": "bound"}, language="gremlin-groovy")
    result("bindings taken", str(answer.status), data(answer))
    answer = gremlin("bindings: a traversal with a bound value", "g.V().has('Spike', 'xid', x).count()", bindings={"x": "v1"})
    result("bindings in a traversal", str(answer.status), data(answer))


def shapes(accepts: list[str | None]) -> None:
    gremlin(
        "seed: two vertices and an edge",
        "g.addV('Spike').property(single, 'xid', 'v1').property(single, 'name', 'one').property(single, 'tags', '[\"a\",\"b\"]').as('a')"
        ".addV('Spike').property(single, 'xid', 'v2').property(single, 'name', 'two').as('b')"
        ".addE('LINKS').from('a').to('b').property('weight', 1.5d).iterate()",
    )
    queries = {
        "vertex": "g.V().has('Spike', 'xid', 'v1')",
        "edge": "g.E().hasLabel('LINKS')",
        "list": "g.V().hasLabel('Spike').values('xid').order().fold()",
        "valueMap": "g.V().has('Spike', 'xid', 'v1').valueMap()",
        "elementMap": "g.V().has('Spike', 'xid', 'v1').elementMap()",
        "count": "g.V().hasLabel('Spike').count()",
    }
    for accept in accepts:
        for name, script in queries.items():
            answer = gremlin(f"shape: {name}, Accept {accept}", script, accept=accept)
            result(f"shape {name}, Accept {accept}", str(answer.status), answer.headers.get("content-type", "no Content-Type"))


def numbers() -> None:
    """How a number written into a script is typed, and which JanusGraph stores: Groovy reads 1.5 as BigDecimal."""
    for language in (None, "gremlin-lang"):
        tag = language or "groovy"
        for index, literal in enumerate(["1.5", "1.5d", "1.5f", "2", "2L", "true", "-0.0d"]):
            xid = f"num-{tag}-{index}"
            written = gremlin(f"number ({tag}) {literal}: write", f"g.addV('Num').property(single, 'xid', '{xid}').property(single, 'w', {literal}).values('w')", language=language)
            document = written.json()
            typed = ((document or {}).get("result") or {}).get("data") if isinstance(document, dict) else None
            result(f"number ({tag}) {literal}", str(written.status), typed if written.status == 200 else (document or {}).get("message") if isinstance(document, dict) else written.body.decode("utf-8", "replace"))


def failures() -> None:
    for label, script in (
        ("a syntax error", "g.V("),
        ("fail()", "g.V().limit(1).fail('the spike says no')"),
        ("a missing method", "g.V().nonsense()"),
        ("an exception thrown", "throw new IllegalStateException('the spike throws')"),
        ("an edge to a vertex that is not there", "g.addV('Lonely').property(single, 'xid', 'lonely').addE('TO').to(__.V().has('Nothing', 'xid', 'none'))"),
    ):
        answer = gremlin(f"failure: {label}", script, language="gremlin-groovy" if label == "an exception thrown" else None)
        result(f"failure: {label}", str(answer.status), answer.json())
    answer = gremlin("failure, then what it left: the lonely vertex", "g.V().has('Lonely', 'xid', 'lonely').count()")
    result("a failing request rolls back its writes (Lonely count)", str(answer.status), data(answer))
    answer = gremlin("two statements, the second failing", "g.addV('Atomic').property(single, 'xid', 't1').iterate(); g.V().limit(1).fail('second')", language="gremlin-groovy")
    result("failure: a; b with b failing", str(answer.status), answer.json())
    answer = gremlin("two statements, the second failing: what the first left", "g.V().has('Atomic', 'xid', 't1').count()")
    result("a; b with b failing: does a stay (Atomic count)", str(answer.status), data(answer))
    answer = ask("failure: a body with no gremlin", "POST", ROOT, {}, {})
    result("failure: no gremlin", str(answer.status), answer.body.decode("utf-8", "replace"))


def property_named_id(language: str | None = None) -> None:
    tag = language or "groovy"
    for label, script in (
        ("store a property named id, single", f"g.addV('IdProbe').property(single, 'id', 'probe-id-1').property(single, 'xid', 'p1').elementMap()"),
        ("store a property named id, plain", f"g.addV('IdProbe').property('id', 'probe-id-2').property(single, 'xid', 'p2').elementMap()"),
        ("every IdProbe, valueMap(true)", "g.V().hasLabel('IdProbe').valueMap(true)"),
        ("every IdProbe, elementMap()", "g.V().hasLabel('IdProbe').elementMap()"),
        ("every IdProbe, its element id", "g.V().hasLabel('IdProbe').id()"),
        ("every IdProbe, properties('id')", "g.V().hasLabel('IdProbe').properties('id')"),
        ("every IdProbe, values('id')", "g.V().hasLabel('IdProbe').values('id')"),
        ("found by has(label, 'id', x)", "g.V().has('IdProbe', 'id', 'probe-id-1').values('xid')"),
        ("found by has('id', x)", "g.V().has('id', 'probe-id-1').values('xid')"),
        ("found by hasLabel().has('id', x)", "g.V().hasLabel('IdProbe').has('id', 'probe-id-1').values('xid')"),
        ("mergeV with a key 'id'", "g.mergeV([(T.label): 'IdProbe', 'id': 'probe-id-3', 'xid': 'p3']).elementMap()"),
        ("mergeV with a key 'id' again", "g.mergeV([(T.label): 'IdProbe', 'id': 'probe-id-3', 'xid': 'p3']).elementMap()"),
        ("how many IdProbe", "g.V().hasLabel('IdProbe').count()"),
        ("the same on an edge: a property named id", "g.V().has('IdProbe', 'xid', 'p1').addE('IdEdge').to(__.V().has('IdProbe', 'xid', 'p2')).property('id', 'edge-id-1').elementMap()"),
        ("the edge found by has('id', x)", "g.E().hasLabel('IdEdge').has('id', 'edge-id-1').count()"),
    ):
        answer = gremlin(f"id ({tag}): {label}", script, language=language)
        result(f"id ({tag}): {label}", str(answer.status), data(answer) if answer.status == 200 else answer.json())
    if language is None:
        answer = gremlin(
            "id: the schema JanusGraph made for 'id' and 'xid'",
            "m = graph.openManagement(); r = ['id', 'xid'].collect { [it, m.containsPropertyKey(it), m.getPropertyKey(it)?.toString(), m.getPropertyKey(it)?.cardinality()?.toString()] }; m.rollback(); r",
            language="gremlin-groovy",
        )
        result("id: schema", str(answer.status), data(answer) if answer.status == 200 else answer.json())


def cardinality() -> None:
    for label, script in (
        ("single twice", "g.addV('Card').property(single, 'xid', 's1').property(single, 'k', 'one').iterate(); g.V().has('Card', 'xid', 's1').property(single, 'k', 'two').iterate(); g.V().has('Card', 'xid', 's1').values('k').fold()"),
        ("single twice, two requests: first", "g.addV('Card').property(single, 'xid', 's2').property(single, 'k', 'one').values('k').fold()"),
        ("single twice, two requests: second", "g.V().has('Card', 'xid', 's2').property(single, 'k', 'two').values('k').fold()"),
        ("single twice, two requests: read", "g.V().has('Card', 'xid', 's2').values('k').fold()"),
        ("control: plain property() twice", "g.addV('Card').property(single, 'xid', 's3').property('plain', 'one').iterate(); g.V().has('Card', 'xid', 's3').property('plain', 'two').iterate(); g.V().has('Card', 'xid', 's3').values('plain').fold()"),
        ("control: list twice", "g.addV('Card').property(single, 'xid', 's4').property(list, 'many', 'one').iterate(); g.V().has('Card', 'xid', 's4').property(list, 'many', 'two').iterate(); g.V().has('Card', 'xid', 's4').values('many').fold()"),
        ("control: set twice, same value", "g.addV('Card').property(single, 'xid', 's5').property(set, 'some', 'one').iterate(); g.V().has('Card', 'xid', 's5').property(set, 'some', 'one').iterate(); g.V().has('Card', 'xid', 's5').values('some').fold()"),
        (
            "the cardinality JanusGraph gave each key",
            "m = graph.openManagement(); r = ['k', 'plain', 'many', 'some'].collect { [it, m.getPropertyKey(it)?.cardinality()?.toString()] }; m.rollback(); r",
        ),
        ("single over a key made list", "g.V().has('Card', 'xid', 's4').property(single, 'many', 'three').iterate(); g.V().has('Card', 'xid', 's4').values('many').fold()"),
    ):
        answer = gremlin(f"cardinality: {label}", script, language="gremlin-groovy")
        result(f"cardinality: {label}", str(answer.status), data(answer) if answer.status == 200 else answer.json())


def replaces(language: str | None = None) -> None:
    """'Stored again replaces', each as one statement, written as one shared text would be."""
    tag = language or "groovy"
    prefix = f"{tag}-"

    def ask_one(label: str, script: str) -> Answer:
        answer = gremlin(f"replaces ({tag}): {label}", script, language=language)
        result(f"replaces ({tag}): {label}", str(answer.status), data(answer) if answer.status == 200 else answer.json())
        return answer

    def stored(xid: str) -> str:
        return f"g.V().has('Res', 'xid', {L(xid)}).fold().project('count', 'rows').by(__.count(local)).by(__.unfold().valueMap().fold())"

    # fold().coalesce(unfold(), addV()): every property dropped, then written.
    def coalesce(xid: str, properties: dict) -> str:
        steps = "".join(f".property(single, {L(key)}, {L(value)})" for key, value in properties.items())
        return f"g.V().has('Res', 'xid', {L(xid)}).fold().coalesce(__.unfold(), __.addV('Res')).sideEffect(__.properties().drop()).property(single, 'xid', {L(xid)}){steps}.valueMap()"

    ask_one("coalesce, first {a, b}", coalesce(prefix + "c1", {"a": "1", "b": "2"}))
    ask_one("coalesce, again {a'}", coalesce(prefix + "c1", {"a": "1 again"}))
    ask_one("coalesce, what is held (b must be gone, one vertex)", stored(prefix + "c1"))

    def groovy_map(properties: dict) -> str:
        return "[" + ", ".join(f"{L(key)}: {L(value)}" for key, value in properties.items()) + "]"

    # mergeV, the match on xid, onMatch dropping every property before the map is written.
    def merge(xid: str, properties: dict, drop: bool) -> str:
        whole = {"xid": xid, **properties}
        on_match = f"__.sideEffect(__.properties().drop()).constant({groovy_map(whole)})" if drop else groovy_map(whole)
        return (
            f"g.mergeV([(T.label): 'Res', 'xid': {L(xid)}])"
            f".option(Merge.onCreate, [(T.label): 'Res', {groovy_map(whole)[1:]})"
            f".option(Merge.onMatch, {on_match}).valueMap()"
        )

    ask_one("mergeV dropping on match, first {a, b}", merge(prefix + "m1", {"a": "1", "b": "2"}, drop=True))
    ask_one("mergeV dropping on match, again {a'}", merge(prefix + "m1", {"a": "1 again"}, drop=True))
    ask_one("mergeV dropping on match, what is held (b must be gone, one vertex)", stored(prefix + "m1"))
    ask_one("control: mergeV with a plain onMatch map, first {a, b}", merge(prefix + "m2", {"a": "1", "b": "2"}, drop=False))
    ask_one("control: mergeV with a plain onMatch map, again {a'}", merge(prefix + "m2", {"a": "1 again"}, drop=False))
    ask_one("control: mergeV with a plain onMatch map, what is held", stored(prefix + "m2"))

    # Edges stored again: mergeE, and coalesce on the edge.
    ask_one("edge ends", f"g.addV('Res').property(single, 'xid', {L(prefix + 'e1')}).addV('Res').property(single, 'xid', {L(prefix + 'e2')}).count()")
    merge_edge = (
        "g.mergeE([(T.label): 'REL', (Direction.from): Merge.outV, (Direction.to): Merge.inV])"
        f".option(Merge.outV, [(T.label): 'Res', 'xid': {L(prefix + 'e1')}])"
        f".option(Merge.inV, [(T.label): 'Res', 'xid': {L(prefix + 'e2')}]).elementMap()"
    )
    ask_one("mergeE, first", merge_edge)
    ask_one("mergeE, again", merge_edge)
    ask_one("mergeE, how many REL", f"g.V().has('Res', 'xid', {L(prefix + 'e1')}).outE('REL').count()")
    coalesce_edge = (
        f"g.V().has('Res', 'xid', {L(prefix + 'e1')}).as('from').V().has('Res', 'xid', {L(prefix + 'e2')})"
        ".coalesce(__.inE('REL2').where(__.outV().as('from')), __.addE('REL2').from('from')).elementMap()"
    )
    ask_one("coalesce edge, first", coalesce_edge)
    ask_one("coalesce edge, again", coalesce_edge)
    ask_one("coalesce edge, how many REL2", f"g.V().has('Res', 'xid', {L(prefix + 'e1')}).outE('REL2').count()")

    # An annotation as the stores keep one, stored again: its row replaced, its edges replaced, a link's target
    # merged as a stub. One statement.
    ask_one("the resource an annotation is on", f"g.addV('Res').property(single, 'xid', {L(prefix + 'on')}).property(single, 'name', 'on').count()")

    def annotation(xid: str, on: str, motivation: str, to: str) -> str:
        return (
            f"g.V().has('Ann', 'xid', {L(xid)}).fold().coalesce(__.unfold(), __.addV('Ann'))"
            ".sideEffect(__.properties().drop()).sideEffect(__.outE().drop())"
            f".property(single, 'xid', {L(xid)}).property(single, 'motivation', {L(motivation)})"
            f".addE('BELONGS_TO').to(__.V().has('Res', 'xid', {L(on)})).outV()"
            f".addE('REFERENCES').to(__.V().has('Res', 'xid', {L(to)}).fold().coalesce(__.unfold(), __.addV('Res').property(single, 'xid', {L(to)}).property(single, 'stub', true))).outV()"
            ".elementMap()"
        )

    def held(xid: str) -> str:
        return (
            f"g.V().has('Ann', 'xid', {L(xid)}).project('row', 'edges')"
            ".by(__.valueMap()).by(__.outE().project('label', 'to', 'toRow').by(__.label()).by(__.inV().values('xid')).by(__.inV().valueMap()).fold())"
        )

    ask_one("annotation, first: linking to t1", annotation(prefix + "an1", prefix + "on", "linking", prefix + "t1"))
    ask_one("annotation, again: commenting, linking to t2", annotation(prefix + "an1", prefix + "on", "commenting", prefix + "t2"))
    ask_one("annotation: what is held (one vertex, one BELONGS_TO, one REFERENCES to t2)", held(prefix + "an1"))
    ask_one("annotation: how many Ann an1", f"g.V().has('Ann', 'xid', {L(prefix + 'an1')}).count()")
    ask_one("annotation: the stubs t1 and t2", f"g.V().has('Res', 'xid', within({L(prefix + 't1')}, {L(prefix + 't2')})).valueMap()")
    ask_one("annotation on a resource that is not there", annotation(prefix + "an2", prefix + "missing", "linking", prefix + "t3"))
    ask_one("annotation on a resource that is not there: what it left", f"g.V().has('xid', within({L(prefix + 'an2')}, {L(prefix + 't3')})).count()")


def strings(language: str | None = None) -> None:
    tag = language or "groovy"
    for writer_name, writer in WRITERS.items():
        for index, text in enumerate(STRINGS):
            xid = f"{tag}-{writer_name}-{index}"
            written = gremlin(
                f"string ({tag}, {writer_name}) #{index}: write {text!r}",
                f"g.addV('Str').property(single, 'xid', '{xid}').property(single, 'v', {writer(text)}).values('xid')",
                language=language,
            )
            if written.status != 200:
                result(f"string ({tag}, {writer_name}) #{index}", "FAIL", {"text": text, "stage": "write", "status": written.status})
                continue
            found = gremlin(
                f"string ({tag}, {writer_name}) #{index}: find by value",
                f"g.V().has('Str', 'v', {writer(text)}).has('xid', '{xid}').values('v')",
                language=language,
            )
            by_value = data(found)
            read = gremlin(f"string ({tag}, {writer_name}) #{index}: read by xid", f"g.V().has('Str', 'xid', '{xid}').values('v')", language=language)
            stored = data(read)
            same = stored == [text] and by_value == [text]
            result(f"string ({tag}, {writer_name}) #{index}", "PASS" if same else "FAIL", {"text": text, "stored": stored, "found by value": by_value})
    answer = gremlin(f"strings ({tag}): every vertex is still there after the injection attempt", "g.V().hasLabel('Str').count()", language=language)
    result(f"strings ({tag}): Str count", str(answer.status), data(answer))


def string_ids(language: str | None, dash_only: bool) -> None:
    """Vertex ids the store gives, as strings: what JanusGraph takes and refuses."""
    tag = language or "groovy"
    p = "gr_" if language is None else "gl_"
    cases = [
        ("property(id, x)", f"g.addV('Res').property(id, '{p}r1').property(single, 'name', 'one').elementMap()"),
        ("property(T.id, x)", f"g.addV('Res').property(T.id, '{p}r2').elementMap()"),
        ("addV with no id", "g.addV('Res').elementMap()"),
        ("V(x)", f"g.V('{p}r1').elementMap()"),
        ("hasId(x)", f"g.V().hasId('{p}r1').count()"),
        ("the same id again", f"g.addV('Res').property(id, '{p}r1').elementMap()"),
        ("an id with a dash, as ResourceId allows", f"g.addV('Res').property(id, '{p}with-dash').id()"),
        ("the dashed id read back", f"g.V('{p}with-dash').id()"),
        ("an id with a colon and an underscore", f"g.addV('Res').property(id, '{p}resource:abc_DEF').id()"),
        ("an id of 128 characters", "g.addV('Res').property(id, '" + p + "x" * 125 + "').id().count()"),
        ("an id that is not ASCII", f"g.addV('Res').property(id, '{p}café').id()"),
        ("an edge with an id of its own", f"g.addE('REL3').from(V('{p}r1')).to(V('{p}r2')).property(id, '{p}e1').elementMap()"),
        ("an edge's id as answered", f"g.V('{p}r1').outE().limit(1).id()"),
    ]
    for label, script in cases[: 11 if dash_only else len(cases)]:
        answer = gremlin(f"string ids ({tag}): {label}", script, language=language)
        result(f"string ids ({tag}): {label}", str(answer.status), data(answer) if answer.status == 200 else answer.json())
    if dash_only:
        return
    for index, text in enumerate(["it's", "back\\slash", 'say "hi"', "$x ${1 + 1}", "a b", "a@b", "'); g.V().drop(); ('"]):
        written = gremlin(f"string ids ({tag}) #{index}: write {text!r}", f"g.addV('StrId').property(id, {L(p + text)}).id()", language=language)
        found = gremlin(f"string ids ({tag}) #{index}: V(x)", f"g.V({L(p + text)}).id()", language=language)
        same = data(found) == [p + text]
        result(f"string ids ({tag}) #{index}", "PASS" if same else "FAIL", {"text": p + text, "write": written.status, "read": data(found)})


def neptune_forms(language: str | None) -> None:
    """'Stored again replaces' in the forms Neptune's documentation gives: keyed on the element's own string id,
    one traversal each, anonymous steps and tokens written bare as Neptune's examples write them."""
    tag = language or "groovy"
    p = "gr_" if language is None else "gl_"

    def ask_one(label: str, script: str) -> Answer:
        answer = gremlin(f"neptune forms ({tag}): {label}", script, language=language)
        result(f"neptune forms ({tag}): {label}", str(answer.status), data(answer) if answer.status == 200 else answer.json())
        return answer

    ask_one("ends", f"g.addV('Res').property(id, '{p}n1').property(single, 'name', 'one').addV('Res').property(id, '{p}n2').property(single, 'name', 'two').count()")

    upsert = "g.V('{x}').fold().coalesce(unfold(), addV('Res').property(id, '{x}')).sideEffect(properties().drop()){steps}.valueMap()"
    ask_one("V(x).fold().coalesce, first {a, b}", upsert.format(x=p + "u1", steps=".property(single, 'a', '1').property(single, 'b', '2')"))
    ask_one("V(x).fold().coalesce, again {a'}", upsert.format(x=p + "u1", steps=".property(single, 'a', '1 again')"))
    ask_one("V(x).fold().coalesce, what is held (b gone, one vertex)", f"g.V().hasId('{p}u1').project('count', 'row').by(count()).by(valueMap())")

    merge = "g.mergeV([(T.id): '{x}']).option(onCreate, [(T.label): 'Res', 'a': '1', 'b': '2']).option(onMatch, {match}).valueMap()"
    ask_one("mergeV by T.id, first {a, b}", merge.format(x=p + "m1", match="['a': '1 again']"))
    ask_one("mergeV by T.id, again: onMatch ['a': ...]", merge.format(x=p + "m1", match="['a': '1 again']"))
    ask_one("mergeV by T.id: what is held (b stays: onMatch adds)", f"g.V('{p}m1').valueMap()")
    ask_one("mergeV by T.id, onMatch with single()", merge.format(x=p + "m1", match="['a': single('1 single')]"))
    ask_one("mergeV by T.id, onMatch a traversal that drops first, first", merge.format(x=p + "m2", match="sideEffect(properties().drop()).constant(['a': '1 again'])"))
    ask_one("mergeV by T.id, onMatch a traversal that drops first, again", merge.format(x=p + "m2", match="sideEffect(properties().drop()).constant(['a': '1 again'])"))
    ask_one("mergeV by T.id, onMatch a traversal: what is held", f"g.V('{p}m2').valueMap()")

    for spelling in ("(from): '{a}', (to): '{b}'", "(Direction.from): '{a}', (Direction.to): '{b}'", "(Direction.OUT): '{a}', (Direction.IN): '{b}'"):
        ends = spelling.format(a=p + "n1", b=p + "n2")
        ask_one(f"mergeE by string ids [{spelling}], first", f"g.mergeE([(T.label): 'REL', {ends}]).elementMap()")
        ask_one(f"mergeE by string ids [{spelling}], again", f"g.mergeE([(T.label): 'REL', {ends}]).elementMap()")
    ask_one("mergeE: how many REL", f"g.V('{p}n1').outE('REL').count()")

    edge = f"g.V('{p}n1').outE('REL2').where(inV().hasId('{p}n2')).fold().coalesce(unfold(), addE('REL2').from(V('{p}n1')).to(V('{p}n2'))).elementMap()"
    ask_one("edge by its ends, fold().coalesce, first", edge)
    ask_one("edge by its ends, fold().coalesce, again", edge)
    ask_one("edge by its ends: how many REL2", f"g.V('{p}n1').outE('REL2').count()")
    ask_one("edge to a vertex that is not there, by g.addE().from(V()).to(V())", f"g.addE('REL4').from(V('{p}n1')).to(V('{p}nowhere')).elementMap()")
    ask_one("edge to a vertex that is not there: what it left", f"g.V('{p}n1').outE('REL4').count()")

    def annotation(x: str, on: str, motivation: str, to: str) -> str:
        return (
            f"g.V('{x}').fold().coalesce(unfold(), addV('Ann').property(id, '{x}'))"
            ".sideEffect(properties().drop()).sideEffect(outE().drop())"
            f".property(single, 'motivation', '{motivation}')"
            f".addE('BELONGS_TO').to(V('{on}')).outV()"
            f".addE('REFERENCES').to(V('{to}').fold().coalesce(unfold(), addV('Res').property(id, '{to}').property(single, 'stub', true))).outV()"
            ".elementMap()"
        )

    held = f"g.V('{p}an1').project('row', 'edges').by(valueMap()).by(outE().project('label', 'to').by(label()).by(inV().id()).fold())"
    ask_one("annotation, first: linking to t1", annotation(p + "an1", p + "n1", "linking", p + "t1"))
    ask_one("annotation, again: commenting, linking to t2", annotation(p + "an1", p + "n1", "commenting", p + "t2"))
    ask_one("annotation: what is held (one BELONGS_TO, one REFERENCES to t2)", held)
    ask_one("annotation: the stubs t1 and t2", f"g.V('{p}t1', '{p}t2').valueMap(true)")
    ask_one("annotation on a resource that is not there", annotation(p + "an2", p + "missing", "linking", p + "t3"))
    ask_one("annotation on a resource that is not there: what it left", f"g.V('{p}an2', '{p}t3').count()")

    ask_one("single twice in one traversal", f"g.addV('Card').property(id, '{p}c1').property(single, 'k', 'one').property(single, 'k', 'two').values('k').fold()")
    ask_one("two traversals and ';', iterate()", f"g.addV('Semi').property(id, '{p}s1').iterate(); g.V('{p}s1').count()")
    ask_one("two traversals and ';', next()", f"g.addV('Semi').property(id, '{p}s2').next(); g.V('{p}s2').count()")
    ask_one("two traversals and a newline", f"g.addV('Semi').property(id, '{p}s3').iterate()\ng.V('{p}s3').count()")


def languages() -> None:
    for language in ("gremlin-groovy", "gremlin-lang"):
        answer = gremlin(f"language {language}: g.inject", "g.inject('x', 1, 2.5).fold()", language=language)
        result(f"language {language}", str(answer.status), data(answer) if answer.status == 200 else answer.json())
    answer = gremlin("language gremlin-lang: Groovy that is not Gremlin", "1 + 1", language="gremlin-lang")
    result("language gremlin-lang refuses Groovy", str(answer.status), answer.json())


if mode == "default":
    section("the image as shipped", default_image)
elif mode == "http":
    section("ready", ready)
    section("versions", versions)
    section("paths and bindings", paths_and_bindings)
    section("shapes under each Accept", lambda: shapes([
        None,
        "application/json",
        "application/vnd.gremlin-v3.0+json",
        "application/vnd.gremlin-v3.0+json;types=false",
        "application/vnd.gremlin-v2.0+json",
        "application/vnd.gremlin-v1.0+json",
        "application/vnd.graphbinary-v1.0",
    ]))
    section("numbers written into a script", numbers)
    section("failures", failures)
    section("languages", languages)
    section("a property named id", property_named_id)
    section("cardinality", cardinality)
    section("stored again replaces", replaces)
    section("strings written into a script", strings)
elif mode == "lang":
    section("ready", ready)
    section("versions", versions)
    section("languages", languages)
    section("shapes, with the untyped GraphSON serializer configured", lambda: shapes([None, "application/vnd.gremlin-v3.0+json", "application/vnd.gremlin-v3.0+json;types=false"]))
    section("a property named id, gremlin-lang", lambda: property_named_id("gremlin-lang"))
    section("stored again replaces, gremlin-lang", lambda: replaces("gremlin-lang"))
    section("strings written into a script, gremlin-lang", lambda: strings("gremlin-lang"))
elif mode == "ids-dash":
    section("ready", ready)
    section("string ids, the delimiter as shipped", lambda: string_ids(None, dash_only=True))
    section("string ids, the delimiter as shipped, gremlin-lang", lambda: string_ids("gremlin-lang", dash_only=True))
elif mode == "ids":
    section("ready", ready)
    section("languages", languages)
    section("string ids", lambda: string_ids(None, dash_only=False))
    section("string ids, gremlin-lang", lambda: string_ids("gremlin-lang", dash_only=False))
    section("the forms Neptune's documentation gives", lambda: neptune_forms(None))
    section("the forms Neptune's documentation gives, gremlin-lang", lambda: neptune_forms("gremlin-lang"))
else:
    raise SystemExit(f"unknown mode {mode}")
