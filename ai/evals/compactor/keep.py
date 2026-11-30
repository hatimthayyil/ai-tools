"""Hard-fact keep rate per level of each run's tree.

Usage: keep.py <home>...: each <home> an `AI_HOME` a run built, its tree the current one.
"""

import functools
import json
import re
import sys
from pathlib import Path

FACT = re.compile(r"\b[0-9a-f]{7}\b|#\d+|\b\d+(?:\.\d+)?[A-Za-z%]*\b|[\w.-]+/[\w./*-]+|\"[^\"]{3,60}\"")


def tree(home):
    """The file of the current tree of the memory in `home`, an `AI_HOME`: `trees/<n>.jsonl` for
    the `n` its `state` names."""
    record = Path(home) / "ai/memory"
    state = record / "state"
    # A memory without a `state` has only tree 1, which is current.
    n = json.loads(state.read_text())["current"] if state.exists() else 1
    return record / "trees" / f"{n}.jsonl"


@functools.cache
def nodes(home):
    """(level, index) -> (model, text) for every built node of the current tree of `home`, each
    as the last `put` naming it left it; none without the tree's file or once the tree is dropped.
    A `stale` line keeps the node's text."""
    p = tree(home)
    if not p.exists():
        return {}
    out = {}
    # Only complete lines count, each ending at "\n": a text may hold characters `splitlines` breaks at.
    for line in p.read_text().split("\n")[:-1]:
        d = json.loads(line)
        if d["op"] == "put":
            out[d["l"], d["i"]] = (d.get("model", ""), d["text"])
        elif d["op"] == "drop":
            out = {}
    return out


def level(home, l):
    """Node index -> (model, text) for level `l` of the current tree of `home`; unbuilt nodes left out."""
    return {i: v for (k, i), v in sorted(nodes(home).items()) if k == l}


def levels(home):
    return sorted({l for l, _ in nodes(home)})


def facts(s):
    return set(FACT.findall(s))


if __name__ == "__main__":
    for home in sys.argv[1:]:
        leaves = level(home, 0)
        for l in levels(home)[1:]:
            r = []
            for i, (_, text) in level(home, l).items():
                src = set().union(*(facts(leaves[j][1]) for j in range(i << l, (i + 1) << l) if j in leaves))
                if src:
                    r.append(len(src & facts(text)) / len(src))
            if r:
                print(f"{Path(home).name} level {l} ({1 << l} notes): {100 * sum(r) / len(r):.0f}% of hard facts kept, {len(r)} lines")
