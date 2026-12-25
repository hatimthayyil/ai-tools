#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# ///
"""Writes the two word tables that `ai memory index` joins the forms of a word with:
src/index/american.txt from VarCon, and src/index/inflections.txt from ESDB.

    tools/word-tables/generate.py <varcon.txt> <data>

Where the sources come from, in https://github.com/en-wl/wordlist:
  varcon.txt  varcon/varcon.txt in the branch master
  data        the folder data in the branch v2, at 92f7c7b7943e0f51d29a267cb5f402d5ed78f28b

Each file is checked against the hash below. For a newer source, read its licence and the changes
the table then has before changing the hash. THIRD-PARTY-NOTICES.txt holds the sources' notices.
"""

import hashlib
import pathlib
import re
import sys

VARCON = {"varcon.txt": "75af63da46ec12d7eb14b9f1ba8d3898d484dd6872755b73c921b215875a3629"}
ESDB = {
    "basic": "43254ef306b09d3e92871b28efeaa8a0bcc8c3fb7d6987e8bb335e34564f460d",
    "scowl-pre.txt": "a5fe3f11682a6ab9d31f2ea2a185833b1a01be7af83409c671bd0756a870f6c7",
    "extra": "9bdc3f148247cc4b570af3a0e0fefb7e9bf18e695ec3ea740601294ac645518b",
    "signature": "b355bc9c03756ae9f7f965fe0ffca24ad3bcd515b7e3ccf6cd8ce2b85035e16c",
    "coca": "6ff8f5e651fb680e0b0b06c3961424cca1147b3f3e120f0d452f577966116b8d",
    "coca_llm": "d834daf15c31f1e8cb94a601c452fe677b7efdbaa1ba5a53ce90fa09189fc2a8",
    "hacker": "31431b5f5d485b1e58d12651fcc0ba4e92cce8cc7aacce14fc24f5f3a2b165fa",
}

# The levels of VarCon's clusters go from common words (10) to words that may not be any (95).
LEVEL = 70
# Above this level, only words of LONG letters or more: a short rare word is more often an
# abbreviation, as "ret" is of "return" and not a spelling of "ert".
LEVEL_OF_SHORT = 60
LONG = 5
# The tags of British, Canadian and Australian spellings, and of their common variants.
OTHER = {"B", "Z", "C", "D", "Bv", "Zv", "Cv"}
# Different words that VarCon has as spellings of one, having read "re", "ae", "oe", "our" or "s" as
# the British letters for "er", "e", "or" or "z" where they are none: "prev", which abbreviates
# "previous", of "perv", "loesses" of "lesses", "pourer" of "porer". And "nanogrammes" of "micrograms".
MISTAKEN = set("""
    prev preformative previousness previousnesses areology areologies crees preacid vires
    areography areographies areometer areometers feres freity imprescriptible increate preambulatory
    prese renes threap verey
    aerogenic aerose carbonadoes claroes kyloes loesses proemial reshoes vetoer
    nanogrammes pourer pourers stentour stentours wisen
""".split())
# Latin plurals of a word in "a", which VarCon has as spellings of another word in "e": "costae" of
# "coste". The plural of a word in "e" stays, like "stelae".
MISTAKEN |= set("""
    anserinae areolae cardiae chelicerae costae cupulae exsiccatae formae fossae glebae globigerinae
    indigenae labiatae leporidae ligulae lodiculae lunulae maculae majusculae margaritae micellae
    mucosae novenae papulae patinae pennae pinnulae piscinae plagae plumulae ratitae siliquae
    spinulae squamae stipulae strobilae thermae turdinae valvulae venulae
""".split())
# VarCon writes a proper name with a capital. It is left out: "Spires", a spelling of "Spiers", would
# read as the plural of "spire". A word made from a name has a capital too and stays: these endings
# tell "Americanise" and "Judaean". A line marked ":upper" is of a word written both ways, "Manilla".
NAME = re.compile("[A-Z][a-z']+")
FROM_NAME = re.compile("(an|ic|is[mt]|i[sz](e[drs]?|ing|ation))s?$")

# The levels of ESDB go from common words (35) to words of no use today (85). Its author calls it
# vetted for errors up to FORMS, so neither a form nor its plain word is taken from above that. Nor is
# any from UKACD, whose words are all at 85: its notice would have to come with them. A form marked as
# rare counts as RARER levels above its line's.
FORMS = 60
RARER = 5
# Up to this level a word that is a form of no other is one of its own, like "news". Above it, it is
# more often a form that ESDB doesn't have as one, like "versioned".
OWN = 50
# A line of ESDB: "40 [3esl] 50 [12dicts]: A Cv: practice <v>: practiced, practicing, practices".
# What a word means and how it is used stand in {} and (). A "-" in place of the word is the word
# that another line of its group has for the same spelling.
LINE = re.compile(
    r"(?P<level>\d\d)[^:]*: (?:(?P<spelling>(?:[ABZCD_][^ :]? ?)+(?:{\d})?|\+): )?"
    r"(?P<word>.+?)(?: <(?P<pos>[^/>]*)(?:/(?P<kind>[^>]*))?>)?(?: {[^}]*})?(?: \([^)]*\))?"
    r"(?:: (?P<forms>.*))?"
)
# A form, or several to choose from: "(chided | V: chid)", each with the tags of its spelling.
FORM = re.compile(r"(?:(?P<tags>[^:]*): )?(?P<form>.*?)(?P<mark>[*~!@†-]?)")
# The letter that stands for a regular form in the table, its ending, and what the plain word has
# there. The last two double the letter before it: "stopped". src/index/forms.rs reads them.
ENDINGS = [
    ("s", "s", ""), ("e", "es", ""), ("i", "ies", "y"),
    ("d", "ed", ""), ("D", "ed", "e"), ("j", "ied", "y"),
    ("g", "ing", ""), ("G", "ing", "e"),
]
DOUBLED = [("t", "ed"), ("n", "ing")]

AMERICAN = """\
# A British or other spelling, then the American one. Written by tools/word-tables/generate.py.
# Selected and changed from VarCon 2020.12.07, Copyright 2000-2020 by Kevin Atkinson and Benjamin
# Titze, in part from Ispell, Copyright 1993 Geoff Kuenning: see THIRD-PARTY-NOTICES.txt.
"""
INFLECTIONS = """\
# Words with their forms. Written by tools/word-tables/generate.py, which says what the letters are
# for. After "=" are the words that a word is a form of, or nothing if it is one of its own.
# Selected and changed from the English Speller Database, Copyright 2000-2026 by Kevin Atkinson: see
# THIRD-PARTY-NOTICES.txt.
"""


def american(text: str) -> list[str]:
    spellings: dict[str, set[str]] = {}
    own, level = set(MISTAKEN), 0
    for line in text.splitlines():
        if line.startswith("#"):
            if m := re.search(r"level (\d+)", line):
                level = int(m[1])
            continue
        if not line.strip() or level > LEVEL:
            continue
        words, both_ways = [], ":upper" in line
        for entry in line.split("|")[0].split("#")[0].split(" / "):
            tags, word = entry.strip().split(": ")
            word = word.strip()
            if NAME.fullmatch(word) and not FROM_NAME.search(word) and not both_ways:
                continue
            word = word.lower()
            if level <= LEVEL_OF_SHORT or len(word) >= LONG:
                words.append((set(tags.split()), word))
        us = [w for tags, w in words if "A" in tags]
        own.update(us)
        for tags, w in words:
            plain = us and re.fullmatch("[^' ]+", w) and " " not in us[0]
            if plain and w != us[0] and tags & OTHER:
                spellings.setdefault(w, set()).add(us[0])
    # A spelling of two words, or one that is the American spelling of some word, is left alone.
    return [f"{w} {min(us)}" for w, us in sorted(spellings.items()) if len(us) == 1 and w not in own]


def lowered(word: str, abbreviation: bool) -> str | None:
    """`word` as the index writes it, or None for a name and for what is not one word of letters."""
    word = word.replace(".", "")
    if word != word.lower() and not (word.isupper() or abbreviation and word[0].isupper()):
        return None
    return word.lower() if re.fullmatch("[a-z]+(-[a-z]+)*", word.lower()) else None


def inflections(texts: list[str], american: dict[str, str]) -> list[str]:
    """The lines of the table, for words in their American spelling."""
    # Each form with its plain words. Of these the commonest is first, and a verb before a noun.
    plain: dict[str, dict[str, tuple[int, bool]]] = {}
    own: set[str] = set()
    for group in "\n\n".join(texts).split("\n\n"):
        lines = [LINE.fullmatch(line.split(" #")[0].rstrip()) for line in group.splitlines()]
        lines = [m for m in lines if m and int(m["level"]) <= FORMS]
        words = {m["spelling"]: m["word"] for m in lines if m["word"] != "-"}
        for m in lines:
            word = words.get(m["spelling"], "").lstrip("@!-").rstrip("*~!†")
            pos, level = m["pos"] or "", int(m["level"])
            w, upper = lowered(word, m["kind"] == "abbr"), word != word.lower()
            # Parts of words are left out, and what is no word, like "XIV".
            if not w or pos in ("pre", "suf", "we", "wes", "x", "wp"):
                continue
            if level <= OWN and (pos or upper):
                own.add(w)
            # "bigger" is not joined to "big".
            if pos not in ("n", "v", "m", "n_v"):
                continue
            for form in re.split(r", |\(| \| |\)", m["forms"] or ""):
                f = FORM.fullmatch(form)
                tags = f["tags"] or ""
                x = lowered(f["form"], m["kind"] == "abbr" or upper and not m["kind"])
                if not x or x == w or f["mark"] in ("@", "!") or "@" in tags or "x" in tags:
                    continue
                rare = f["mark"] or tags.endswith(("V", "-", "~"))
                key = level + RARER * bool(rare), "v" not in pos
                of = plain.setdefault(x, {})
                of[w] = min(key, of.get(w, key))
    # A form that is regular and of one word becomes a letter after that word. Any other gets a line.
    codes: dict[str, str] = {}
    bases: dict[str, list[str]] = {}
    for x, of in plain.items():
        ws = sorted((w for w, (level, _) in of.items() if level <= FORMS), key=of.get)
        ws = [w for w in dict.fromkeys(american.get(w, w) for w in ws) if w != x]
        if not ws or x in american:
            continue
        w = ws[0]
        code = [c for c, ending, end in ENDINGS if re.sub(f"{end}$", ending, w) == x]
        code += [c for c, ending in DOUBLED if w + w[-1] + ending == x]
        if len(ws) == 1 and code:
            codes[w] = codes.get(w, "") + code[0]
        else:
            bases[x] = ws
        own.discard(x)
    # A word that doesn't end as a form does is read as none in any case.
    for w in own - american.keys():
        if re.fullmatch(".{2,}[^s]s|.{2,}ed|.{2,}ing", w):
            bases[w] = []
    lines = []
    for w in sorted(codes.keys() | bases.keys()):
        letters = "".join(sorted(codes.get(w, "")))
        lines.append(f"{w} {letters}" + ("=" + " ".join(bases[w]) if w in bases else ""))
    return lines


def main() -> None:
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    varcon, data = map(pathlib.Path, sys.argv[1:])
    texts = []
    for path, want in [(varcon, *VARCON.values()), *((data / n, h) for n, h in ESDB.items())]:
        read = path.read_bytes()
        if hashlib.sha256(read).hexdigest() != want:
            sys.exit(f"{path} is not the file the tables are made from.")
        texts.append(read.decode("latin-1" if path == varcon else "utf-8"))
    spellings = american(texts[0])
    forms = inflections(texts[1:], dict(line.split() for line in spellings))
    out = pathlib.Path(__file__).resolve().parents[2] / "src/index"
    for name, head, lines in [
        ("american.txt", AMERICAN, spellings),
        ("inflections.txt", INFLECTIONS, forms),
    ]:
        (out / name).write_text(head + "\n".join(lines) + "\n", encoding="utf-8")
        print(f"{out / name}: {len(lines)} lines")


main()
