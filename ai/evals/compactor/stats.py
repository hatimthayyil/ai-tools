"""What one summariser run took and how its lines came out.

Usage: stats.py <home>: <home> is the `AI_HOME` the run built, its calls/ in <home>/.ai/memory,
its tree the current one.
"""

import glob
import json
import sys

import prices
from keep import level, levels

LIMIT = 512
# In an `AI_HOME`: this machine's files of the memory, among them calls/.
LOCAL = ".ai/memory"
FILLER = {"lorem", "ipsum", "dolor", "consectetur", "adipiscing", "eiusmod", "tempor", "incididunt", "aliqua", "nostrud", "ullamco", "reprehenderit", "voluptate", "cillum"}


def calls(home):
    """What the calls in `home`'s calls/ took. `retries` counts every request after a
    conversation's first: the summariser's length retries."""
    s = dict(conversations=0, requests=0, retries=0, uncached=0, cache_write=0, cache_read=0, output=0, thinking=0, cost=0.0)
    for p in glob.glob(f"{home}/{LOCAL}/calls/*.jsonl"):
        n = 0
        session_cost = 0.0
        for line in open(p):
            d = json.loads(line)
            if d.get("type") == "ai.reply" and "usage" in d:
                b = d["body"]
                u = b["usage"]
                hit = u.get("prompt_cache_hit_tokens", 0)
                s["uncached"] += u["prompt_tokens"] - hit
                s["cache_read"] += hit
                s["output"] += u["completion_tokens"]
                s["thinking"] += (u.get("completion_tokens_details") or {}).get("reasoning_tokens", 0)
                s["cost"] += prices.cost(b["model"], b["created"], u)
                n += 1
            elif d.get("type") == "result":
                u = d["usage"]
                s["uncached"] += u["input_tokens"]
                s["cache_write"] += u["cache_creation_input_tokens"]
                s["cache_read"] += u["cache_read_input_tokens"]
                s["output"] += u["output_tokens"]
                s["thinking"] += (u.get("output_tokens_details") or {}).get("thinking_tokens", 0)
                # Claude Code's total_cost_usd is the session's running total; its usage is per turn.
                session_cost = d["total_cost_usd"]
                n += 1
        s["cost"] += session_cost
        s["conversations"] += 1
        s["requests"] += n
        s["retries"] += max(n - 1, 0)
    return s


def lines(home):
    leaves = level(home, 0)
    s = dict(lines=0, over=0, longest=0, unpunctuated=0, filler=0)
    for l in levels(home)[1:]:
        for i, (model, text) in level(home, l).items():
            if not model:
                continue
            src = " ".join(leaves[j][1] for j in range(i << l, (i + 1) << l) if j in leaves).lower()
            n = len(text)
            s["lines"] += 1
            s["over"] += n > LIMIT
            s["longest"] = max(s["longest"], n)
            s["unpunctuated"] += not text.rstrip().endswith((".", "!", "?", ")", '"', "'", "`"))
            words = set(text.lower().replace(",", " ").replace(".", " ").split())
            s["filler"] += any(w in words and w not in src for w in FILLER)
    return s


if __name__ == "__main__":
    home = sys.argv[1]
    out = {"calls": calls(home), "lines": lines(home)}
    print(json.dumps(out, indent=1))
