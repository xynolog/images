"""A database's own client is an extra: the package is whole without it, and says what to install when a store needs it.

Each program here is run by an interpreter of its own, so that what it
imports is what the program itself asked for, and not what another test had
already imported.
"""

import subprocess
import sys

# The modules of a database's own client that a program has imported.
LOADED = 'sorted(name for name in sys.modules if name.split(".")[0] in ("neo4j", "gremlin_python"))'

NEO4J = 'Neo4jGraphConfig(type="neo4j", uri="bolt://127.0.0.1:1", username="neo4j", password_env="NEO4J_PASSWORD", database="neo4j")'

ASKING_FOR_NEITHER = f"""
import sys
import xynolog_graph
from xynolog.types import MemoryGraphConfig
from xynolog_graph.codec import intended_graph_annotation
from xynolog_graph.factory import create_graph_database
from xynolog_graph.interface import GraphDatabase

store = create_graph_database(MemoryGraphConfig(type="memory"), password=None)
print(type(store).__name__, {LOADED}, "xynolog_graph.neo4j" in sys.modules, "xynolog_graph.janusgraph" in sys.modules)
"""

ASKING_FOR_NEO4J = f"""
import sys
from xynolog.types import Neo4jGraphConfig
from xynolog_graph.factory import create_graph_database

store = create_graph_database({NEO4J}, password="p")
print(type(store).__name__, store.is_connected(), "neo4j" in sys.modules, "xynolog_graph.neo4j" in sys.modules)
"""

WITHOUT_THE_CLIENT = f"""
import sys

sys.modules["neo4j"] = None  # as an interpreter has it where the client is not installed
from xynolog.types import MemoryGraphConfig, Neo4jGraphConfig
from xynolog_graph.factory import create_graph_database

for ask in ("the factory", "the module"):
    try:
        if ask == "the factory":
            create_graph_database({NEO4J}, password="p")
        else:
            import xynolog_graph.neo4j
    except ModuleNotFoundError as missing:
        print(ask, "|", type(missing).__name__, "|", missing.name, "|", type(missing.__cause__).__name__, "|", missing)
print(type(create_graph_database(MemoryGraphConfig(type="memory"), password=None)).__name__)
"""

WITHOUT_A_PASSWORD = f"""
from xynolog.types import Neo4jGraphConfig
from xynolog_graph.factory import create_graph_database

for password in (None, ""):
    try:
        create_graph_database({NEO4J}, password=password)
    except ValueError as refused:
        print(refused)
"""

ASKING_FOR_A_READER_IN_MEMORY = f"""
import sys
from xynolog.types import MemoryGraphConfig
from xynolog_graph.factory import create_graph_reader

reader = create_graph_reader(MemoryGraphConfig(type="memory"), password=None)
print(type(reader).__name__, {LOADED}, "xynolog_graph.neo4j" in sys.modules)
"""

ASKING_FOR_EACH_READER = f"""
from xynolog.types import JanusGraphConfig, MemoryGraphConfig, Neo4jGraphConfig
from xynolog_graph.factory import create_graph_reader

# No server listens at any of these addresses: a reader that dialled when it was made would fail here.
for config, password in (
    ({NEO4J}, "p"),
    (JanusGraphConfig(type="janusgraph", host="127.0.0.1", port=1), None),
    (MemoryGraphConfig(type="memory"), None),
):
    print(type(create_graph_reader(config, password=password)).__name__)
for password in (None, ""):
    try:
        create_graph_reader({NEO4J}, password=password)
    except ValueError as refused:
        print(refused)
"""

AT_THE_QUERY_API = """
from xynolog.types import Neo4jGraphConfig
from xynolog_graph.factory import create_graph_database, create_graph_reader

for uri in ("http://127.0.0.1:7474", "https://ada:hunter2@graph.example:7473"):
    config = Neo4jGraphConfig(type="neo4j", uri=uri, username="neo4j", password_env="NEO4J_PASSWORD", database="neo4j")
    for make in (create_graph_database, create_graph_reader):
        try:
            make(config, password="p")
        except ValueError as refused:
            print(refused)
"""

# A store made of one of these is connected too: where it is not refused when it is made, Neo4j's client refuses it then.
AT_AN_ADDRESS_THE_CLIENT_REFUSES = """
import asyncio
from xynolog.types import Neo4jGraphConfig
from xynolog_graph.factory import create_graph_database, create_graph_reader

for uri in (
    "bolt://ada:hunter2@127.0.0.1:1",
    "bolt+s://hunter2@127.0.0.1:1",
    "bolt://127.0.0.1:1?password=hunter2",
    "bolt://127.0.0.1:hunter2",
    "bolt://ada:hunter2/@127.0.0.1:1",
):
    config = Neo4jGraphConfig(type="neo4j", uri=uri, username="neo4j", password_env="NEO4J_PASSWORD", database="neo4j")
    for make in (create_graph_database, create_graph_reader):
        when = "made"
        try:
            graph = make(config, password="p")
            when = "connected"
            asyncio.run(graph.connect())
        except Exception as refused:
            print(when, "|", refused)
"""


def alone(program: str) -> str:
    """What `program` printed, run by an interpreter of its own."""
    ran = subprocess.run([sys.executable, "-c", program], capture_output=True, text=True, check=False)
    assert ran.returncode == 0, ran.stderr
    return ran.stdout


def test_the_package_its_codec_and_the_store_in_memory_import_no_part_of_a_databases_client() -> None:
    assert alone(ASKING_FOR_NEITHER) == "MemoryGraphDatabase [] False False\n"


def test_asking_for_the_neo4j_store_is_what_imports_the_client_and_making_it_dials_nothing() -> None:
    # The other half: the program above would print the same of a package that never imported the client at all.
    assert alone(ASKING_FOR_NEO4J) == "Neo4jGraphDatabase False True True\n"


def test_without_the_client_the_neo4j_store_fails_naming_the_extra_and_the_store_in_memory_is_made() -> None:
    said = "The neo4j store needs Neo4j's `neo4j` client, which is not installed. It comes with the extra: install `xynolog-graph[neo4j]`."
    assert alone(WITHOUT_THE_CLIENT).splitlines() == [
        f"the factory | ModuleNotFoundError | neo4j | ModuleNotFoundError | {said}",
        f"the module | ModuleNotFoundError | neo4j | ModuleNotFoundError | {said}",
        "MemoryGraphDatabase",
    ]


def test_the_neo4j_store_is_refused_without_its_password() -> None:
    assert alone(WITHOUT_A_PASSWORD).splitlines() == ["password is required for the neo4j store"] * 2


def test_a_reader_in_memory_imports_no_part_of_a_databases_client() -> None:
    assert alone(ASKING_FOR_A_READER_IN_MEMORY) == "MemoryGraphDatabase [] False\n"


def test_a_reader_of_each_kind_is_made_and_dials_nothing_and_neo4js_is_refused_without_its_password() -> None:
    # Neo4j has a reader of its own. A JanusGraph is read by its store, whose connecting makes nothing.
    assert alone(ASKING_FOR_EACH_READER).splitlines() == [
        "Neo4jGraphReader",
        "JanusGraphDatabase",
        "MemoryGraphDatabase",
        "password is required for the neo4j reader",
        "password is required for the neo4j reader",
    ]


def test_the_neo4j_store_and_reader_speak_bolt_and_refuse_a_uri_at_the_query_api_by_its_member_and_do_not_say_it() -> None:
    said = "graph.uri is the Query API's, over HTTP: this store speaks Bolt only, at bolt:// or bolt+s://"
    assert alone(AT_THE_QUERY_API).splitlines() == [said] * 4


def test_an_address_neo4js_client_would_refuse_by_repeating_it_is_refused_when_the_store_is_made_and_is_not_said() -> None:
    signs_in = "graph.uri holds a user or a password, where the configuration names the user and the environment holds the password"
    query = "graph.uri has a query, where a Neo4j is named by its scheme, its host and its port alone"
    unread = "graph.uri is no address of a server"
    assert alone(AT_AN_ADDRESS_THE_CLIENT_REFUSES).splitlines() == [
        f"made | {said}" for said in (signs_in, signs_in, query, unread, unread) for _ in ("store", "reader")
    ]
