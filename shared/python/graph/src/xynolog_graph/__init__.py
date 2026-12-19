"""The graph databases Xynolog's Python services read, behind one interface.

Every name is imported from the module that has it, and from nowhere else:
what a graph database is asked and answers (`xynolog_graph.interface`); how a
resource and an annotation become stored properties and back, and what the
graph is meant to hold of each (`xynolog_graph.codec`); and making a reader
from what a configuration names (`xynolog_graph.factory`).

Each database's reader is a module too: `xynolog_graph.neo4j` and
`xynolog_graph.janusgraph`. So is the store in memory,
`xynolog_graph.memory`, which holds its graph in the process, for tests.
Importing this package imports none of them, so it imports no database's
client: a reader that asks its database through a client comes with an extra
of this package, and only whoever asks for that reader needs it.
"""
