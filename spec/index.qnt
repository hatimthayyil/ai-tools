// The specification of `ai memory index` and `ai thread index`: which words the notes use, so that
// a reader can learn a word to search for.
//
//   ai memory index license     the words found together with "license", strongest link first
//   ai memory index 2048+256    the words that set notes 2048 to 2303 apart from the rest
//
// Both forms are one computation. Take part of the store: what holds the word, or what is in the
// span. Count how often each other word occurs there, and compare that with how often it occurs in
// the whole store. A word that occurs there more often than chance would have it is linked, and a
// score says how strongly.
//
// For a word that is not written in the notes, the answer says so, and suggests words of the notes
// that are close to it in spelling, or that contain it.
//
// "The store" is the memory, or a thread's branch. A "note" is a message of the memory or an item
// of the thread: what grep finds and zoom opens. Of a thread, only the messages are counted, not the
// tool calls or their output. A "piece" is what is counted: a whole note, or one of the lengths of
// text that a long note is cut into.
//
// What is not fixed here: how the forms of a word are joined, which words are close in spelling, how
// a link is scored, the minimum score, and how notes are cut into pieces. Each is a parameter, with
// what it must satisfy.
//
// Check it with Quint's Veil backend. The first command checks every property in every state of the
// small example at the end of the file, the second that the example reaches a situation:
//   quint verify spec/index.qnt --backend veil --main index_small
//   quint verify spec/index.qnt --backend veil --main index_small --no-invariant \
//     --observation aListIsCut
// `index_replay.qnt` has fixed sequences of its steps, which the tests repeat on the code.
module index {

  // ===== Properties =====
  // Each speaks of the answer to one question. `ofList` holds of an answer that is not a list.

  // ----- What a list says is true -----

  // The numbers beside each word are right: how many pieces of the part hold it, in any form, how
  // many of the whole store do, and in how many different notes each of these are. A piece or a note
  // that holds the word twice, or in two forms, counts once.
  invariant countsMatchTheNotes = ofList(answer, l => entriesOf(l).forall(e => and {
    e.shared == sharing(question, e.word).size(),
    e.inAll == holding(question, e.word).size(),
    e.inNotes == notesOf(question, sharing(question, e.word)).size(),
    e.inAllNotes == notesOf(question, holding(question, e.word)).size(),
  }))

  // The sizes that the numbers are read against are right: how many pieces the part and the store
  // have, and how many notes these are of. A note that is not counted is in none of them.
  invariant sizesMatchTheNotes = answered(answer) implies and {
    answer.ofStore == piecesOf(question.notes).length(),
    answer.storeNotes == question.notes.select(n => n.length() > 0).length(),
    ofList(answer, l => l.ofPart == partOf(question).size() and
      l.partNotes == notesOf(question, partOf(question)).size()),
  }

  // The numbers of notes fit each other, and the numbers of pieces. Every word listed is in a note
  // of the part, and the store has it in as many notes at least.
  invariant numbersOfNotesFitTheOthers = answer.storeNotes <= answer.ofStore and ofList(answer, l =>
    l.partNotes <= answer.storeNotes and l.partNotes <= l.ofPart and entriesOf(l).forall(e => and {
      1 <= e.inNotes, e.inNotes <= e.inAllNotes,
      e.inNotes <= l.partNotes, e.inAllNotes <= answer.storeNotes,
      e.inNotes <= e.shared, e.inAllNotes <= e.inAll,
    }))

  // The word asked about is not in its own list, in any of its forms.
  invariant askedWordIsNotListed = ofList(answer, l =>
    entriesOf(l).forall(e => not(askedWord(question).contains(e.word))))

  // No two entries are one word: license and licensed never stand on two lines.
  invariant noWordIsListedTwice = ofList(answer, l => pairsInOrder(l).forall(p =>
    p.first.word != p.second.word))

  // Every word listed is more common in the part than in the whole store.
  invariant everyListedWordIsAboveChance = ofList(answer, l => entriesOf(l).forall(e =>
    e.shared * answer.ofStore > e.inAll * l.ofPart))

  // Every word listed reaches the minimum score.
  invariant everyListedWordReachesTheMinimum = ofList(answer, l => entriesOf(l).forall(e =>
    scoreOf(question, e.word) >= MINIMUM))

  // No link between two words rests on one note, however many of its pieces hold both.
  invariant noLinkRestsOnOneNote = ofList(answer, l => askedWord(question) != Set() implies
    entriesOf(l).forall(e => e.inNotes >= 2))

  // ----- The order, and what is left out -----

  // Of two words equally rare in the store, the one shared more often does not come later. Of two
  // shared equally often, the one rarer in the store does not come later, unless both score the
  // same.
  invariant rarerAndMoreSharedComeFirst = ofList(answer, l => pairsInOrder(l).forall(p => and {
    p.first.inAll == p.second.inAll implies p.first.shared >= p.second.shared,
    p.first.shared == p.second.shared implies or {
      p.first.inAll <= p.second.inAll,
      scoreOf(question, p.first.word) == scoreOf(question, p.second.word),
    },
  }))

  // Only one order is possible: by score, then by how often the word is shared, then by the
  // alphabet. So one store and one question always print the same list.
  invariant onlyOneOrderIsPossible = ofList(answer, l => pairsInOrder(l).forall(p => or {
    scoreOf(question, p.first.word) > scoreOf(question, p.second.word),
    scoreOf(question, p.first.word) == scoreOf(question, p.second.word) and or {
      p.first.shared > p.second.shared,
      p.first.shared == p.second.shared and placeOf(p.first.forms[0]) < placeOf(p.second.forms[0]),
    },
  }))

  // Every other word of the part is accounted for: it is shown, or counted as cut from the end of
  // the list, or counted as too weakly linked to list. Nothing is left out in silence.
  invariant everyOtherWordIsAccountedFor = ofList(answer, l => and {
    l.shown.length() + l.more == strongWords(question).size(),
    l.shown.length() + l.more + l.weak == otherWords(question).size(),
  })

  // The list is cut only at LIMIT words.
  invariant listIsCutOnlyAtTheLimit = ofList(answer, l =>
    l.shown.length() <= LIMIT and (l.more > 0 implies l.shown.length() == LIMIT))

  // No word cut from the list has a higher score than a word shown.
  invariant wordsCutAreNoStronger = ofList(answer, l => strongWords(question).forall(k =>
    entriesOf(l).exists(e => e.word == k) or
      entriesOf(l).forall(e => scoreOf(question, k) <= scoreOf(question, e.word))))

  // ----- The forms of a word -----

  // Any form of a word gives the same answer, also a form that no note uses. Only the suggestions
  // can differ, since they are near what was typed.
  invariant everyFormGivesTheSameAnswer = answered(answer) implies words.forall(w =>
    askedWord(question).contains(question.keyOf.get(w)) implies
      withoutSuggestions(indexOf({ ...question, asked: Text(Set(w)) })) ==
        withoutSuggestions(answer))

  // The answer says how it read the argument. For a word it names every form that it counted, so the
  // reader can see a wrong join.
  invariant answerSaysHowItReadTheArgument = answered(answer) implies match answer.read {
    | AsWord(forms) => askedWord(question) != Set() and forms == words.filter(w =>
        askedWord(question).contains(question.keyOf.get(w)) and isWritten(question, w))
    | AsSpan(s) => question.asked == Id(s)
    | AsNeither => match question.asked {
        | Id(_) => false
        | Text(ws) => ws.size() != 1
      }
  }

  // ----- What a listed word promises to whoever searches for it -----

  // `grep -i` for the forms that an entry shows finds every note that the entry counts.
  invariant grepForTheFormsShownFindsEveryNoteCounted = ofList(answer, l => entriesOf(l).forall(e =>
    notesOf(question, sharing(question, e.word)).forall(n =>
      e.forms.indices().exists(i => grepFinds(question.notes[n], e.forms[i])))))

  // No form is shown for nothing: each finds a counted note that the forms before it do not.
  invariant everyFormShownIsNeeded = ofList(answer, l => entriesOf(l).forall(e =>
    e.forms.indices().forall(i => notesOf(question, sharing(question, e.word)).exists(n =>
      grepFinds(question.notes[n], e.forms[i]) and e.forms.indices().forall(j =>
        j < i implies not(grepFinds(question.notes[n], e.forms[j])))))))

  // Every form shown is a form of the entry's word that is written in the part. It is not a stem,
  // or the key that the forms share.
  invariant everyFormShownIsWrittenThere = ofList(answer, l => entriesOf(l).forall(e =>
    e.forms.indices().forall(i => question.keyOf.get(e.forms[i]) == e.word and
      sharing(question, e.word).exists(p =>
        piecesOf(question.notes)[p].text.contains(e.forms[i])))))

  // Any form shown can be the next question. It is answered as a word that the notes hold, and that
  // as many of them hold as the entry says.
  invariant everyListedWordCanBeAskedInTurn = ofList(answer, l => entriesOf(l).forall(e =>
    e.forms.indices().forall(i => {
      val followUp = indexOf({ ...question, asked: typed(e.forms[i]) })
      and {
        match followUp.read {
          | AsWord(forms) => forms.contains(e.forms[i])
          | AsSpan(_) => false
          | AsNeither => false
        },
        notesWithIt(followUp) == e.inAllNotes,
      }
    })))

  // A link shows from both sides, with the same numbers. If "copying" is linked to "license" in 6
  // pieces, then "license" is linked to "copying" in 6. Either list may still cut it at LIMIT.
  invariant linkShowsFromBothSides = ofList(answer, _ => askedWord(question).forall(asked =>
    strongLinks(question, asked).forall(c => strongLinks(question, c.word).exists(back =>
      back.word == asked and back.shared == c.shared and back.inNotes == c.inNotes))))

  // ----- When there is no list -----

  // An answer without a list gives a reason, and the reason is true.
  invariant everyReasonForNoListIsTrue = match answer.said {
    | Words(_) => true
    | NotOneWord(n) => match question.asked {
        | Id(_) => false
        | Text(ws) => n == ws.size() and n != 1
      }
    | NoSuchSpan(n) => match question.asked {
        | Id(s) => n == question.notes.length() and (s.count == 0 or s.first + s.count > n)
        | Text(_) => false
      }
    | NoWordsThere => spanIsThere(question) and not(anyWordIn(question, partOf(question)))
    | NotWritten(_) => askedWord(question).exists(k => holding(question, k) == Set())
    | InOneNote(n) => askedWord(question).exists(k =>
        notesOf(question, holding(question, k)) == Set(n))
    | IsWholeStore => (spanIsThere(question) or askedWord(question) != Set()) and
        partOf(question) == piecesOf(question.notes).indices()
    | NotYet => true
  }

  // A list, also an empty one, is given only when there was something to compare: the part has a
  // word in it and is not the whole store. A span is all there, and a word is in two notes or more.
  invariant listMeansThereWasSomethingToCompare = ofList(answer, _ => and {
    anyWordIn(question, partOf(question)),
    partOf(question) != piecesOf(question.notes).indices(),
    spanIsThere(question) or notesOf(question, partOf(question)).size() >= 2,
  })

  // An empty list tells apart "no other word is there" from "other words are there, and none is
  // linked strongly enough".
  invariant emptyListSaysWhetherAnyWordIsThere = ofList(answer, l => l.shown.length() == 0 implies
    l.more == 0 and (l.weak == 0 iff otherWords(question) == Set()))

  // ----- Suggestions, for a word that is not written -----
  // Only the answer that a word is not written has suggestions. `ofSuggestions` holds of any other.

  // Every suggestion is a word of the notes, in a form that some counted note uses, and the number
  // beside it is how many notes hold that word in any form.
  invariant everySuggestionIsInTheNotes = ofSuggestions(answer, l =>
    suggestionsOf(l).forall(s => and {
      question.keyOf.get(s.form) == s.word,
      isWritten(question, s.form),
      s.inNotes == notesOf(question, holding(question, s.word)).size(),
    }))

  // Every suggestion is close in spelling to what was typed, or contains it.
  invariant everySuggestionIsNearWhatWasTyped = ofSuggestions(answer, l =>
    suggestionsOf(l).forall(s => typedWord(question).forall(t =>
      CHANGES.keys().contains((t, s.form)) or INSIDE.contains((s.form, t)))))

  // No two suggestions are one word.
  invariant noWordIsSuggestedTwice = ofSuggestions(answer, l =>
    l.suggested.indices().forall(i => l.suggested.indices().forall(j =>
      i != j implies l.suggested[i].word != l.suggested[j].word)))

  // The form shown is the nearest of its word: no other form in the notes is of an earlier group.
  invariant everySuggestionShowsTheNearestForm = ofSuggestions(answer, l =>
    suggestionsOf(l).forall(s => typedWord(question).forall(t => words.forall(w =>
      isNear(t, w) and isWritten(question, w) and question.keyOf.get(w) == s.word
        implies groupOf(t, s.form) <= groupOf(t, w)))))

  // Every near word of the notes is suggested, or counted as cut. So "no suggestion" is said
  // exactly when the notes have no near word.
  invariant everyNearWordIsAccountedFor = ofSuggestions(answer, l =>
    l.suggested.length() + l.more == nearWords(question).size())

  // The suggestions are cut only at LIMIT words, as a list is.
  invariant suggestionsAreCutOnlyAtTheLimit = ofSuggestions(answer, l =>
    l.suggested.length() <= LIMIT and (l.more > 0 implies l.suggested.length() == LIMIT))

  // Only one order is possible. The words one change away come first, then those that contain what
  // was typed, then those more changes away. In each group the word in the most notes comes first,
  // then the alphabet decides.
  invariant onlyOneOrderOfSuggestionsIsPossible = ofSuggestions(answer, l =>
    typedWord(question).forall(t => l.suggested.indices().forall(i =>
      l.suggested.indices().forall(j => i < j implies or {
        groupOf(t, l.suggested[i].form) < groupOf(t, l.suggested[j].form),
        groupOf(t, l.suggested[i].form) == groupOf(t, l.suggested[j].form) and or {
          l.suggested[i].inNotes > l.suggested[j].inNotes,
          l.suggested[i].inNotes == l.suggested[j].inNotes and
            placeOf(l.suggested[i].form) < placeOf(l.suggested[j].form),
        },
      }))))

  // No word cut from the suggestions is of an earlier group than one shown, or of the same group and
  // in more notes.
  invariant suggestionsCutAreNoBetter = ofSuggestions(answer, l => typedWord(question).forall(t =>
    words.filter(w => isNear(t, w) and isWritten(question, w)).forall(w =>
      suggestionsOf(l).exists(s => s.word == question.keyOf.get(w)) or
        suggestionsOf(l).forall(s => groupOf(t, s.form) < groupOf(t, w) or and {
          groupOf(t, s.form) == groupOf(t, w),
          s.inNotes >= notesOf(question, holding(question, question.keyOf.get(w))).size(),
        }))))

  // Any suggestion can be the next question. It is answered as a word that the notes hold, that as
  // many of them hold as the suggestion says, and as being in one note exactly when it says one.
  invariant everySuggestionCanBeAskedInTurn = ofSuggestions(answer, l =>
    suggestionsOf(l).forall(s => {
      val followUp = indexOf({ ...question, asked: typed(s.form) })
      and {
        match followUp.read {
          | AsWord(forms) => forms.contains(s.form)
          | AsSpan(_) => false
          | AsNeither => false
        },
        notesWithIt(followUp) == s.inNotes,
        isInOneNote(followUp) iff s.inNotes == 1,
      }
    }))

  // If `grep -i` finds what was typed in a counted note all the same, inside a longer word, then
  // the answer suggests a word.
  invariant wordThatGrepStillFindsHasASuggestion = ofSuggestions(answer, l =>
    typedWord(question).forall(t =>
      question.notes.indices().exists(n => grepFinds(question.notes[n], t))
        implies l.suggested.length() > 0))

  // ----- Notes added while it runs -----

  // The answer is of one moment between the command's start and its end. It counts every note there
  // was at the start, and never mixes two moments, also in how it joins the forms of a word.
  invariant answerIsOfOneMomentOfTheRun = answered(answer) implies
    startedAt.to(notes.length()).exists(n => answer ==
      indexOf({ ...question, notes: notes.slice(0, n), keyOf: joins.get(n) }))

  // ===== How the existing code behaves =====
  // A line id is `id+n`, or `id` for `id+1`, all digits (src/tree.rs:61-70). The memory's zoom takes
  //   only a node of the tree within the notes: n a power of two, id a multiple of n
  //   (src/tree.rs:55-58), else "No line 3+2." (src/memory/cli.rs:444-449).
  // A thread's id is `t`, `t+n`, `t.i` or `t.i+n`; n is 1 or more, and any run of turns or items on
  //   the branch is one (src/thread/id.rs:48-69, src/thread/view.rs:421-435).
  // Both refuse a span that ends past the last note, and do not shorten it.
  // The memory's grep searches the text of every message, without its kind, and the summaries only
  //   with -t (src/memory/grep.rs:184-210).
  // A thread's grep searches messages, replies, tool calls, and the words of some markers; tool
  //   output only with --tool-output (src/thread/render.rs:71-80). It also searches the summary
  //   lines. One item is one match, however often it matches (src/thread/view.rs:351-403).
  // A pattern matches anywhere in the text, inside a longer word too, unless -w is given. Case
  //   matters unless -i is given (src/grep.rs:57-60, 72-99).
  // The memory's snapshot reads notes.jsonl once, and a later append does not change it
  //   (src/memory/store.rs:276-311). So does a thread's (src/thread/store.rs:686-709).
  // Notes and items are only ever appended (src/memory/store.rs:401-403).
  // Off a terminal, output over 20,000 bytes is printed in parts, each naming the command for the
  //   next (src/page.rs:21, 95-151).

  // ===== What is assumed or abstracted =====
  // A text is the set of strings it is made of. How often a string occurs in a piece is left out,
  //   since nothing counts it.
  // Two forms that differ only in case are one form here, as they are to grep -i.
  // Words in different pieces of one note do not count as found together.
  // A span is a run of notes here. In a thread an id can also name turns: the notes are their items.
  //   How many turns the thread and the span have is no part of the answer.
  // Which words are close in spelling is a relation between the word typed and a word of the notes,
  //   with a number of changes, 1 or more. It needs this much:
  //   - It depends on the two words only, and not on the notes or on how forms are joined.
  //   It need not hold both ways, or carry over: if a is close to b, and b to c, a may not be to c.
  // How forms are joined is a function from a written word to a key. No property depends on its
  //   joining the right words. They need this much of it:
  //   - It gives each word one key. So if a joins b, and b joins c, then a joins c.
  //   - It gives a key to every word, also one that no note uses.
  //   - One run uses one function, for the argument, the part and the whole store. If the function
  //     depends on the notes, it is the one for the notes that the run read.
  //   - No word needs to be its own key, and no key is shown.
  // The score is a function of a link's four numbers that `isAcceptable` holds of. A log-likelihood
  //   ratio is one, and so is shared * log(shared * ofStore / (ofPart * inAll)).
  // Splitting a text into words is not modelled. A string of a note is a word, or reads as an id.

  // ===== What the index code must do for this specification to describe it =====
  // It reads one snapshot, takes no lock, and computes the answer from the notes each time.
  // It counts the text of every message of the memory, and no summaries. Of a thread it counts the
  //   messages that the user, the assistant and other agents wrote, and no tool calls, tool output,
  //   markers or summaries. An item not counted has no pieces, but keeps its place in a span.
  // Its answers about a thread speak of messages: "in no message", "only this message has it". The
  //   thread's grep searches more, and may still find the word in a tool call.
  // The words are ranked by pieces. A reader cannot open a piece, so each number of pieces has the
  //   number of notes that they are of beside it, for the answer about a thread to tell.
  // It leaves out no word for being common. A word is listed or not by its link alone.
  // A piece is cut between words, and holds text of one note.
  // It reads an argument that is an id as a span, as zoom does, and splits any other as it splits a
  //   note. A word has a letter in it, so no word is an id: 2026, 12.3 and 8+4 are not words.
  // A span is any run of notes within the store. It need not be a line of the tree, or summarised.
  // No character of a word but the full stop is special in a basic regex, so grep finds a word
  //   where it is written.
  // Scores that differ only by rounding count as equal.
  // It asks for two notes of a link between two words, and one of a word that sets a span apart.
  // The number of changes between two words is the fewest letters to add, drop or replace, or
  //   neighbours to swap, that turn one into the other, in lower case. Words are close if it is at
  //   most 1 for a typed word of 3 to 5 letters, and at most 2 for a longer one. No word is close to
  //   a typed word of 1 or 2 letters. A longer word that contains it is suggested at any length.
  // Both are asked of the words without accents, without the marks of Arabic and Hebrew, a hamza or
  //   a madda on a letter among them, and without the Arabic tatweel; with an alef for an alef wasla,
  //   and with one sigma, at the end of a word or not. The marks of other scripts stay, such as the
  //   vowel signs of Devanagari, and a letter and its marks are one where Unicode has one for them.
  // Two words that are then the same are nearer than any others, and come before the group of one
  //   change, however short the typed word is. ALPHABET has no two such words, so that the group is
  //   not in the model.
  // One number that the user can give is the limit of a list and of the suggestions.
  // For a word that is not written it prints that first, then the suggestions, or that it has none.
  //   It never answers for a suggestion in place of what was typed.

  // ===== The model =====

  type Word = str                    // a word as it is written, in lower case
  type Key = int                     // what the forms of one word have in common
  type Span = { first: int, count: int }

  // A note: the pieces it is cut into, each the set of strings of its text. A note that is not
  // counted, such as tool output, has none.
  type Note = List[Set[str]]

  // How strongly two words are linked depends on these numbers of pieces: those with both, those
  // of the part (with the word asked about), those with the other word, and all of them.
  type Link = { shared: int, ofPart: int, inAll: int, ofStore: int }

  // Every word, in alphabetical order.
  const ALPHABET: List[Word]
  // The strings of a note that are no words, since each reads as the id of a span.
  const IDS: str -> Span
  // (a, b) for each string a that has the string b inside it.
  const INSIDE: Set[(str, str)]
  // (typed, word) -> how many changes apart they are, for each pair that is close in spelling.
  const CHANGES: (str, str) -> int
  // The notes that can be added, and how many notes there are at most.
  const NOTES: Set[Note]
  const MAX_NOTES: int
  // The word-form functions: for each number of notes in the store, a function from word to key.
  const JOINS: Set[int -> (Word -> Key)]
  // The score: how strong each link is. A link below MINIMUM is too weak to list. A list shows at
  // most LIMIT words, and as many are suggested at most.
  const SCORE: Link -> int
  const MINIMUM: int
  const LIMIT: int
  // What can be asked: texts, each as the words it splits into, and spans.
  const ASKED_TEXTS: Set[Set[Word]]
  const ASKED_SPANS: Set[Span]

  type Argument =
    | Id(Span)
    | Text(Set[Word])

  // How the answer says it read the argument. A word comes with its forms found in the notes.
  type Reading =
    | AsWord(Set[Word])
    | AsSpan(Span)
    | AsNeither

  // One line of a list: "license, licensing   7 of the 20 notes that have it". `word` is not
  // printed.
  type Entry = {
    word: Key, forms: List[Word],
    shared: int, inAll: int,          // how many pieces of the part hold it, and of the store
    inNotes: int, inAllNotes: int,    // how many notes these are of
  }

  type Listing = {
    ofPart: int,         // how many pieces the part has
    partNotes: int,      // how many notes these are of
    shown: List[Entry],
    more: int,           // words linked strongly enough, but cut from the end of the list
    weak: int,           // words of the part not linked strongly enough
  }

  // "stopped   in 7 messages". `word` is not printed.
  type Suggestion = { word: Key, form: Word, inNotes: int }
  type Suggestions = {
    suggested: List[Suggestion],
    more: int,           // near words cut from the end
  }

  type Said =
    | Words(Listing)
    | NotOneWord(int)    // the argument holds this many words, not one
    | NoSuchSpan(int)    // the store has this many notes, and the span is not within them
    | NoWordsThere       // the span has no words to count
    // No counted note has the word in any form, as a word of its own. It may be inside another.
    | NotWritten(Suggestions)
    | InOneNote(int)     // only this note has the word: open it
    | IsWholeStore       // the part is the whole store, so nothing in it can be above chance
    | NotYet             // the command has not answered yet

  // `ofStore` is how many pieces the store has, and `storeNotes` how many notes these are of.
  type Answer = { read: Reading, ofStore: int, storeNotes: int, said: Said }

  // What the command answers from: the notes it read, the word-form function for them, and
  // what was asked.
  type Question = { notes: List[Note], keyOf: Word -> Key, asked: Argument }

  var notes: List[Note]              // the store, in the order the notes were added
  var joins: int -> (Word -> Key)
  var phase: str                     // "idle", "started", "read" or "answered"
  var question: Question             // its notes and word-form function are set when it reads
  var startedAt: int                 // how many notes there were when the command started
  var answer: Answer

  // ----- Words and pieces -----

  pure val words: Set[Word] = ALPHABET.indices().map(i => ALPHABET[i])
  pure def placeOf(w: Word): int =
    ALPHABET.indices().fold(0, (acc, i) => if (ALPHABET[i] == w) acc + i else acc)
  pure def wordsIn(text: Set[str]): Set[Word] = text.filter(s => not(IDS.keys().contains(s)))
  // What typing one string means: a span if it reads as an id.
  pure def typed(s: str): Argument = if (IDS.keys().contains(s)) Id(IDS.get(s)) else Text(Set(s))
  // Whether `grep -i <form>` finds the note.
  pure def grepFinds(note: Note, form: Word): bool = note.indices().exists(i =>
    note[i].exists(s => s == form or INSIDE.contains((s, form))))

  type Piece = { note: int, text: Set[str] }
  pure def piecesOf(ns: List[Note]): List[Piece] = range(0, ns.length()).foldl([], (acc, i) =>
    acc.concat(ns[i].foldl([], (ps, t) => ps.append({ note: i, text: t }))))
  pure def keysIn(p: Piece, keyOf: Word -> Key): Set[Key] = wordsIn(p.text).map(w => keyOf.get(w))

  // ----- The computation -----

  // A word of the part with its numbers.
  type Count = { word: Key, shared: int, inAll: int, inNotes: int, inAllNotes: int }

  // How many of the pieces hold each word.
  pure def tally(ps: List[Piece], keyOf: Word -> Key): Key -> int = ps.foldl(Map(), (counts, p) =>
    keysIn(p, keyOf).fold(counts, (acc, k) =>
      acc.put(k, if (acc.keys().contains(k)) acc.get(k) + 1 else 1)))

  // The pieces of each note as one.
  pure def perNote(ps: List[Piece]): List[Piece] = ps.foldl([], (acc, p) =>
    if (acc.length() > 0 and acc[acc.length() - 1].note == p.note)
      acc.replaceAt(acc.length() - 1,
        { note: p.note, text: acc[acc.length() - 1].text.union(p.text) })
    else acc.append(p))

  // Every word of the part but `asked`, with its numbers.
  pure def countsIn(part: List[Piece], store: List[Piece], keyOf: Word -> Key,
                    asked: Set[Key]): Set[Count] = {
    val there = tally(part, keyOf)
    val everywhere = tally(store, keyOf)
    val inNotes = tally(perNote(part), keyOf)
    val inAllNotes = tally(perNote(store), keyOf)
    there.keys().exclude(asked).map(k => {
      word: k, shared: there.get(k), inAll: everywhere.get(k),
      inNotes: inNotes.get(k), inAllNotes: inAllNotes.get(k),
    })
  }

  pure def linkOf(c: Count, ofPart: int, ofStore: int): Link =
    { shared: c.shared, ofPart: ofPart, inAll: c.inAll, ofStore: ofStore }

  // Whether a word is linked strongly enough to list: above chance, at or above the minimum score,
  // and in `least` different notes.
  pure def isStrong(c: Count, ofPart: int, ofStore: int, least: int): bool = and {
    isAboveChance(linkOf(c, ofPart, ofStore)),
    SCORE.get(linkOf(c, ofPart, ofStore)) >= MINIMUM,
    c.inNotes >= least,
  }

  // The words linked to word k strongly enough.
  pure def strongLinks(q: Question, k: Key): Set[Count] = {
    val store = piecesOf(q.notes)
    val part = store.select(p => keysIn(p, q.keyOf).contains(k))
    countsIn(part, store, q.keyOf, Set(k))
      .filter(c => isStrong(c, part.length(), store.length(), 2))
  }

  // The forms to show for a word: the one that grep finds most of its notes with, then the one that
  // finds most of the rest, until every note is found. Ties go to the form that more pieces use,
  // then to the alphabet.
  pure def formsToShow(part: List[Piece], q: Question, k: Key): List[Word] = {
    val mine = part.select(p => keysIn(p, q.keyOf).contains(k))
    val written = ALPHABET.select(w =>
      q.keyOf.get(w) == k and mine.select(p => p.text.contains(w)).length() > 0)
    val inNotes = perNote(mine).foldl([], (acc, p) => acc.append(p.note))
    written.foldl({ shown: [], left: inNotes }, (st, _) =>
      if (st.left.length() == 0) st
      else {
        val best = written.foldl({ form: "", finds: 0, uses: 0 }, (b, w) => {
          val finds = st.left.select(n => grepFinds(q.notes[n], w)).length()
          val uses = mine.select(p => p.text.contains(w)).length()
          if (finds > b.finds or (finds == b.finds and uses > b.uses))
            { form: w, finds: finds, uses: uses }
          else b
        })
        { shown: st.shown.append(best.form),
          left: st.left.select(n => not(grepFinds(q.notes[n], best.form))) }
      }).shown
  }

  // Whether an entry of score sa goes before an entry of score sb.
  pure def goesBefore(a: Entry, sa: int, b: Entry, sb: int): bool = or {
    sa > sb,
    sa == sb and a.shared > b.shared,
    sa == sb and a.shared == b.shared and placeOf(a.forms[0]) < placeOf(b.forms[0]),
  }

  type Scored = { entry: Entry, score: int }
  pure def insert(l: List[Scored], e: Scored): List[Scored] = {
    val before = l.select(x => goesBefore(x.entry, x.score, e.entry, e.score))
    before.append(e).concat(l.slice(before.length(), l.length()))
  }

  pure def listFor(q: Question, part: List[Piece], asked: Set[Key], least: int): Said = {
    val store = piecesOf(q.notes)
    val counts = countsIn(part, store, q.keyOf, asked)
    val strong = counts.filter(c => isStrong(c, part.length(), store.length(), least))
    val sorted = strong.fold([], (l, c) => insert(l, {
      entry: { word: c.word, forms: formsToShow(part, q, c.word),
               shared: c.shared, inAll: c.inAll, inNotes: c.inNotes, inAllNotes: c.inAllNotes },
      score: SCORE.get(linkOf(c, part.length(), store.length())),
    }))
    val shown = if (sorted.length() > LIMIT) sorted.slice(0, LIMIT) else sorted
    Words({
      ofPart: part.length(),
      partNotes: perNote(part).length(),
      shown: shown.foldl([], (l, x) => l.append(x.entry)),
      more: sorted.length() - shown.length(),
      weak: counts.size() - strong.size(),
    })
  }

  pure def answerToSpan(q: Question, s: Span): Said = {
    val store = piecesOf(q.notes)
    val part = store.select(p => s.first <= p.note and p.note < s.first + s.count)
    if (s.count == 0 or s.first + s.count > q.notes.length()) NoSuchSpan(q.notes.length())
    else if (part.select(p => wordsIn(p.text) != Set()).length() == 0) NoWordsThere
    else if (part.length() == store.length()) IsWholeStore
    else listFor(q, part, Set(), 1)
  }

  // The groups that near words are suggested in, in this order: those one change away from what was
  // typed, the others that contain it, and the others that are close.
  pure val ONE_CHANGE = 1
  pure val CONTAINS_IT = 2
  pure val MORE_CHANGES = 3
  pure def isNear(t: Word, w: Word): bool =
    CHANGES.keys().contains((t, w)) or INSIDE.contains((w, t))
  pure def groupOf(t: Word, w: Word): int =
    if (CHANGES.keys().contains((t, w)) and CHANGES.get((t, w)) == 1) ONE_CHANGE
    else if (INSIDE.contains((w, t))) CONTAINS_IT
    else MORE_CHANGES

  // Every near form in the notes, best first, then for each word its first form only.
  pure def suggestionsFor(q: Question, t: Word): Suggestions = {
    val store = piecesOf(q.notes)
    val inNotes = tally(perNote(store), q.keyOf)
    val near = ALPHABET.select(w =>
      isNear(t, w) and store.select(p => p.text.contains(w)).length() > 0)
    val sorted = near.foldl([], (l, w) => {
      val s = { word: q.keyOf.get(w), form: w, inNotes: inNotes.get(q.keyOf.get(w)) }
      val before = l.select(x => groupOf(t, x.form) < groupOf(t, w) or
        (groupOf(t, x.form) == groupOf(t, w) and x.inNotes >= s.inNotes))
      before.append(s).concat(l.slice(before.length(), l.length()))
    })
    val once = sorted.foldl([], (l, s) =>
      if (l.select(x => x.word == s.word).length() > 0) l else l.append(s))
    val shown = if (once.length() > LIMIT) once.slice(0, LIMIT) else once
    { suggested: shown, more: once.length() - shown.length() }
  }

  pure def answerToWord(q: Question, t: Word): Said = {
    val asked = q.keyOf.get(t)
    val store = piecesOf(q.notes)
    val part = store.select(p => keysIn(p, q.keyOf).contains(asked))
    if (part.length() == 0) NotWritten(suggestionsFor(q, t))
    else if (perNote(part).length() == 1) InOneNote(part[0].note)
    else if (part.length() == store.length()) IsWholeStore
    else listFor(q, part, Set(asked), 2)
  }

  // The whole command, as a function of what it answers from.
  pure def indexOf(q: Question): Answer = {
    val store = piecesOf(q.notes)
    pure def answerOf(read: Reading, said: Said): Answer =
      { read: read, ofStore: store.length(), storeNotes: perNote(store).length(), said: said }
    match q.asked {
      | Id(s) => answerOf(AsSpan(s), answerToSpan(q, s))
      | Text(ws) =>
          if (ws.size() != 1) answerOf(AsNeither, NotOneWord(ws.size()))
          else {
            val typedOne = ws.fold("", (_, w) => w)
            val forms = store.foldl(Set(), (acc, p) =>
              acc.union(wordsIn(p.text).filter(w => q.keyOf.get(w) == q.keyOf.get(typedOne))))
            answerOf(AsWord(forms), answerToWord(q, typedOne))
          }
    }
  }

  // ----- What is true of the notes, stated apart from the computation -----

  // The word asked about, as a set: empty for a span.
  pure def askedWord(q: Question): Set[Key] = match q.asked {
    | Id(_) => Set()
    | Text(ws) => if (ws.size() == 1) ws.map(w => q.keyOf.get(w)) else Set()
  }
  // The word as it was typed, as a set: empty unless the question is one word.
  pure def typedWord(q: Question): Set[Word] = match q.asked {
    | Id(_) => Set()
    | Text(ws) => if (ws.size() == 1) ws else Set()
  }
  // The words of the notes that have a form near what was typed.
  pure def nearWords(q: Question): Set[Key] = words.filter(w =>
    isWritten(q, w) and typedWord(q).exists(t => isNear(t, w))).map(w => q.keyOf.get(w))
  // Whether the question is of a span that the store has all the notes of.
  pure def spanIsThere(q: Question): bool = match q.asked {
    | Id(s) => s.count > 0 and s.first + s.count <= q.notes.length()
    | Text(_) => false
  }
  // The pieces that hold a word, and those of the part, by number.
  pure def holding(q: Question, k: Key): Set[int] = piecesOf(q.notes).indices().filter(p =>
    wordsIn(piecesOf(q.notes)[p].text).exists(w => q.keyOf.get(w) == k))
  pure def partOf(q: Question): Set[int] = match q.asked {
    | Id(s) => piecesOf(q.notes).indices().filter(p => {
        val note = piecesOf(q.notes)[p].note
        s.first <= note and note < s.first + s.count
      })
    | Text(_) => askedWord(q).map(k => holding(q, k)).flatten()
  }
  // The pieces of the part that hold a word.
  pure def sharing(q: Question, k: Key): Set[int] = partOf(q).intersect(holding(q, k))
  pure def notesOf(q: Question, ps: Set[int]): Set[int] = ps.map(p => piecesOf(q.notes)[p].note)
  pure def anyWordIn(q: Question, ps: Set[int]): bool =
    ps.exists(p => wordsIn(piecesOf(q.notes)[p].text) != Set())
  pure def isWritten(q: Question, w: Word): bool =
    piecesOf(q.notes).indices().exists(p => piecesOf(q.notes)[p].text.contains(w))

  // The other words of the part, and those of them linked strongly enough.
  pure def otherWords(q: Question): Set[Key] =
    words.map(w => q.keyOf.get(w)).exclude(askedWord(q)).filter(k => sharing(q, k) != Set())
  pure def trueLink(q: Question, k: Key): Link = {
    shared: sharing(q, k).size(), ofPart: partOf(q).size(),
    inAll: holding(q, k).size(), ofStore: piecesOf(q.notes).length(),
  }
  pure def scoreOf(q: Question, k: Key): int = SCORE.get(trueLink(q, k))
  pure def strongWords(q: Question): Set[Key] = otherWords(q).filter(k => and {
    isAboveChance(trueLink(q, k)),
    scoreOf(q, k) >= MINIMUM,
    askedWord(q) != Set() implies notesOf(q, sharing(q, k)).size() >= 2,
  })

  pure def answered(a: Answer): bool = a.said != NotYet
  pure def ofList(a: Answer, p: (Listing) => bool): bool = match a.said {
    | Words(l) => p(l)
    | NotOneWord(_) => true
    | NoSuchSpan(_) => true
    | NoWordsThere => true
    | NotWritten(_) => true
    | InOneNote(_) => true
    | IsWholeStore => true
    | NotYet => true
  }
  pure def ofSuggestions(a: Answer, p: (Suggestions) => bool): bool = match a.said {
    | Words(_) => true
    | NotOneWord(_) => true
    | NoSuchSpan(_) => true
    | NoWordsThere => true
    | NotWritten(l) => p(l)
    | InOneNote(_) => true
    | IsWholeStore => true
    | NotYet => true
  }
  pure def withoutSuggestions(a: Answer): Answer =
    if (ofSuggestions(a, _ => false)) a
    else { ...a, said: NotWritten({ suggested: [], more: 0 }) }
  pure def isInOneNote(a: Answer): bool = match a.said {
    | Words(_) => false
    | NotOneWord(_) => false
    | NoSuchSpan(_) => false
    | NoWordsThere => false
    | NotWritten(_) => false
    | InOneNote(_) => true
    | IsWholeStore => false
    | NotYet => false
  }
  // How many notes have the word asked about, as the answer to it tells.
  pure def notesWithIt(a: Answer): int = match a.said {
    | Words(l) => l.partNotes
    | NotOneWord(_) => 0
    | NoSuchSpan(_) => 0
    | NoWordsThere => 0
    | NotWritten(_) => 0
    | InOneNote(_) => 1
    | IsWholeStore => a.storeNotes
    | NotYet => 0
  }
  pure def suggestionsOf(l: Suggestions): Set[Suggestion] =
    l.suggested.indices().map(i => l.suggested[i])
  pure def entriesOf(l: Listing): Set[Entry] = l.shown.indices().map(i => l.shown[i])
  // Every two entries, the one listed first given first.
  pure def pairsInOrder(l: Listing): Set[{ first: Entry, second: Entry }] =
    l.shown.indices().map(i => l.shown.indices().filter(j => i < j)
      .map(j => { first: l.shown[i], second: l.shown[j] })).flatten()

  // ----- What a score must satisfy -----

  pure def isAboveChance(a: Link): bool = a.shared * a.ofStore > a.inAll * a.ofPart

  // Of links above chance: the rarer of two words shared equally often does not score lower, the
  // more shared of two equally rare does not score lower, and a link scores the same from both
  // sides.
  pure def isAcceptable(score: Link -> int): bool = {
    val links = score.keys().filter(a => isAboveChance(a))
    links.forall(a => and {
      score.get(a) == score.get({ ...a, ofPart: a.inAll, inAll: a.ofPart }),
      links.forall(b => a.ofPart == b.ofPart and a.ofStore == b.ofStore implies and {
        a.shared == b.shared and a.inAll < b.inAll implies score.get(a) >= score.get(b),
        a.inAll == b.inAll and a.shared > b.shared implies score.get(a) >= score.get(b),
      }),
    })
  }

  // ----- Actions -----

  // A step that chooses its values takes them from an action beside it, so that a fixed sequence
  // can give them.

  action init = {
    nondet js = JOINS.oneOf()
    all { isAcceptable(SCORE), initWith(js) }
  }

  action initWith(js) = all {
    notes' = [], joins' = js, phase' = "idle", startedAt' = 0,
    question' = { notes: [], keyOf: js.get(0), asked: Text(Set()) },
    answer' = { read: AsNeither, ofStore: 0, storeNotes: 0, said: NotYet },
  }

  // A note is added. This can happen at any time, also while the command runs.
  action add = {
    nondet note = NOTES.oneOf()
    addNote(note)
  }

  action addNote(note) = all {
    notes.length() < MAX_NOTES,
    phase != "answered",
    notes' = notes.append(note),
    joins' = joins, phase' = phase, question' = question, startedAt' = startedAt,
    answer' = answer,
  }

  action start = {
    nondet asked = ASKED_TEXTS.map(ws => Text(ws)).union(ASKED_SPANS.map(s => Id(s))).oneOf()
    startWith(asked)
  }

  action startWith(asked) = all {
    phase == "idle",
    phase' = "started", startedAt' = notes.length(), question' = { ...question, asked: asked },
    notes' = notes, joins' = joins, answer' = answer,
  }

  // The command reads the notes, all at once.
  action read = all {
    phase == "started",
    phase' = "read", question' = { ...question, notes: notes, keyOf: joins.get(notes.length()) },
    notes' = notes, joins' = joins, startedAt' = startedAt, answer' = answer,
  }

  // It computes the answer from what it read, and prints it.
  action reply = all {
    phase == "read",
    phase' = "answered", answer' = indexOf(question),
    notes' = notes, joins' = joins, question' = question, startedAt' = startedAt,
  }

  action step = any { add, start, read, reply }

  // ----- Situations that must be reachable, so that the properties speak of something -----

  pure def isList(a: Answer, p: (Listing) => bool): bool = not(ofList(a, l => not(p(l))))
  observation aListIsCut = isList(answer, l => l.more > 0)
  observation aListIsOrderedByTheAlphabet = isList(answer, l => pairsInOrder(l).exists(p =>
    scoreOf(question, p.first.word) == scoreOf(question, p.second.word) and
      p.first.shared == p.second.shared))
  observation anEntryShowsTwoForms =
    isList(answer, l => entriesOf(l).exists(e => e.forms.length() > 1))
  observation anEntryCountsTwoPiecesOfOneNote =
    isList(answer, l => entriesOf(l).exists(e => e.shared > e.inNotes))
  observation anEntryIsInNotesOutsideThePart =
    isList(answer, l => entriesOf(l).exists(e => e.inNotes < e.inAllNotes))
  observation aNoteHasBothWordsOnlyInDifferentPieces =
    isList(answer, l => askedWord(question) != Set() and entriesOf(l).exists(e =>
      e.inNotes < notesOf(question, partOf(question))
        .intersect(notesOf(question, holding(question, e.word))).size()))
  observation aLinkRestingOnOneNoteIsLeftOut = isList(answer, _ => askedWord(question) != Set() and
    otherWords(question).exists(k => sharing(question, k).size() > 1 and
      notesOf(question, sharing(question, k)).size() == 1))
  observation aListIsEmptyAndLinksAreWeak =
    isList(answer, l => l.shown.length() == 0 and l.weak > 0)
  observation aListIsEmptyAndNoOtherWordIsThere =
    isList(answer, l => l.shown.length() == 0 and l.weak == 0)
  observation aWordThatNoNoteUsesHasAList = isList(answer, _ => match question.asked {
    | Text(ws) => ws.forall(w => not(isWritten(question, w)))
    | Id(_) => false
  })
  observation notesAreAddedBeforeAndAfterItReads = answered(answer) and
    question.notes.length() > startedAt and notes.length() > question.notes.length()
  observation theArgumentIsNotOneWord = answer.said == NotOneWord(2)
  observation theSpanIsNotThere = answer.said == NoSuchSpan(3)
  observation theSpanHasNoWords = answer.said == NoWordsThere
  pure def hasSuggestions(a: Answer, p: (Suggestions) => bool): bool =
    not(ofSuggestions(a, l => not(p(l))))
  observation noNoteHasANearWord =
    answer.ofStore > 0 and hasSuggestions(answer, l => l.suggested.length() == 0)
  observation suggestionsAreCut = hasSuggestions(answer, l => l.more > 0)
  observation aWordOneChangeAwayComesBeforeALongerOne = hasSuggestions(answer, l =>
    typedWord(question).exists(t => l.suggested.length() > 1 and
      groupOf(t, l.suggested[0].form) == ONE_CHANGE and
      groupOf(t, l.suggested[1].form) == CONTAINS_IT))
  observation aLongerWordComesBeforeOneMoreChangesAway = hasSuggestions(answer, l =>
    typedWord(question).exists(t => l.suggested.length() > 1 and
      groupOf(t, l.suggested[0].form) == CONTAINS_IT and
      groupOf(t, l.suggested[1].form) == MORE_CHANGES))
  observation suggestionsAreOrderedByTheirNotes = hasSuggestions(answer, l =>
    typedWord(question).exists(t => l.suggested.length() > 1 and
      groupOf(t, l.suggested[0].form) == groupOf(t, l.suggested[1].form) and
      l.suggested[0].inNotes > l.suggested[1].inNotes))
  observation suggestionsAreOrderedByTheAlphabet = hasSuggestions(answer, l =>
    typedWord(question).exists(t => l.suggested.length() > 1 and
      groupOf(t, l.suggested[0].form) == groupOf(t, l.suggested[1].form) and
      l.suggested[0].inNotes == l.suggested[1].inNotes))
  observation twoNearFormsAreOneSuggestion = hasSuggestions(answer, l =>
    suggestionsOf(l).exists(s => typedWord(question).exists(t => words.exists(w =>
      w != s.form and isNear(t, w) and isWritten(question, w) and
        question.keyOf.get(w) == s.word))))
  observation aSuggestedWordIsInOtherFormsToo = hasSuggestions(answer, l =>
    suggestionsOf(l).exists(s => s.inNotes > question.notes.indices().filter(n =>
      grepFinds(question.notes[n], s.form)).size()))
  observation oneNoteHasTheWord = answer.said == InOneNote(1)
  observation thePartIsTheWholeStore = answer.said == IsWholeStore
}

/// Four words in six forms, one more form that no note uses, four strings typed by mistake or in
/// part ("icensi", "licens", "st", "stoped"), and up to four notes. The forms are joined always, or
/// only until there are three notes, or in a way that joins two unrelated words.
module index_small {
  // The words, the strings that are none, and which words contain another or are close to it.
  pure val WORDS = ["api", "cost", "icensi", "licens", "license", "licensing", "st", "stop",
    "stoped", "stopped", "stops"]
  pure val SPANS = Map("0" -> { first: 0, count: 1 })
  pure val CONTAINS = Set(
    ("license", "licens"), ("licensing", "licens"), ("licensing", "icensi"),
    ("stopped", "stop"), ("stops", "stop"), ("stoped", "stop"),
    ("cost", "st"), ("stop", "st"), ("stoped", "st"), ("stopped", "st"), ("stops", "st"))
  pure val CLOSE = Map(
    ("licens", "license") -> 1, ("license", "licens") -> 1,
    ("stop", "stops") -> 1, ("stops", "stop") -> 1,
    ("stoped", "stopped") -> 1, ("stopped", "stoped") -> 1,
    ("stoped", "stop") -> 2, ("stoped", "stops") -> 2,
    ("icensi", "licens") -> 2, ("licens", "icensi") -> 2,
    ("icensi", "license") -> 2, ("license", "icensi") -> 2)
  pure val JOINED = Map("api" -> 7, "cost" -> 1, "license" -> 2, "licensing" -> 2,
    "stop" -> 3, "stopped" -> 3, "stops" -> 3,
    "licens" -> 8, "st" -> 9, "stoped" -> 10, "icensi" -> 11)
  pure val APART = Map("api" -> 7, "cost" -> 1, "license" -> 2, "licensing" -> 4,
    "stop" -> 3, "stopped" -> 5, "stops" -> 6,
    "licens" -> 8, "st" -> 9, "stoped" -> 10, "icensi" -> 11)
  pure val WRONG = Map("api" -> 7, "cost" -> 1, "license" -> 2, "licensing" -> 2,
    "stop" -> 1, "stopped" -> 3, "stops" -> 3,
    "licens" -> 8, "st" -> 9, "stoped" -> 10, "icensi" -> 11)
  pure val LINKS = tuples(1.to(8), 1.to(8), 1.to(8), 1.to(8))
    .filter(((c, s, d, n)) => c <= s and c <= d and s <= n and d <= n)
    .map(((c, s, d, n)) => { shared: c, ofPart: s, inAll: d, ofStore: n })
  pure val SCORES =
    LINKS.mapBy(a => (a.shared * a.shared * a.ofStore) / (a.ofPart * a.inAll))

  import index(
    ALPHABET = WORDS, IDS = SPANS, INSIDE = CONTAINS, CHANGES = CLOSE,
    NOTES = Set(
      [Set("cost", "license", "stop")],
      [Set("api", "cost", "licensing", "stopped")],
      [Set("cost", "license", "licensing"), Set("cost", "license")],
      [Set("cost", "0")],
      [Set("0")],
      [Set("stop")],
      []),
    MAX_NOTES = 4,
    JOINS = Set(
      0.to(4).mapBy(_ => JOINED),
      0.to(4).mapBy(n => if (n < 3) JOINED else APART),
      0.to(4).mapBy(_ => WRONG)),
    SCORE = SCORES,
    MINIMUM = 2,
    LIMIT = 2,
    ASKED_TEXTS = Set(
      Set("cost"), Set("license"), Set("licensing"), Set("stops"),
      Set("licens"), Set("icensi"), Set("st"), Set("stoped"), Set(), Set("cost", "license")),
    ASKED_SPANS = Set(
      { first: 0, count: 1 }, { first: 0, count: 2 }, { first: 1, count: 2 },
      { first: 0, count: 3 }, { first: 2, count: 2 }, { first: 1, count: 0 })
  ).*
}
