/// Fixed sequences of the steps of `index.qnt`, which the tests in `src/index/replay.rs` repeat on
/// a memory and on a thread. Every step is given its values, so a sequence always runs the same.
///
/// The words, the ways to join them, the score and the limits are those of the small example of
/// `index.qnt`. Together the sequences reach every situation that `index.qnt` observes, and each
/// says which it is in.
///
/// A sequence is of a memory and of a thread, but for those named `…OnAThreadTest`, with a long
/// note in two pieces or a note that is not counted, which a memory has none of, and those named
/// `…OnAMemoryTest`, with a span that a thread has no id for.
///
/// `quint test spec/index_replay.qnt --max-samples 1` runs them without a store.
module index_replay {
  import index_small.* from "./index"
  import index(
    ALPHABET = WORDS, IDS = SPANS, INSIDE = CONTAINS, CHANGES = CLOSE,
    MAX_NOTES = 8,
    SCORE = SCORES, MINIMUM = 2, LIMIT = 2,
    // What a step can choose from. These sequences leave it no choice.
    NOTES = Set(), JOINS = Set(), ASKED_TEXTS = Set(), ASKED_SPANS = Set()
  ).* from "./index"

  /// What the specification leaves open and the code uses in place of its own. `ownJoins` tells that
  /// the code joins the forms of a word itself.
  type Values = {
    scores: Link -> int, minimum: int, limit: int, ownJoins: bool,
  }
  /// What the code's own must give for the words of the example.
  type Tables = {
    alphabet: List[Word], ids: str -> Span, inside: Set[(str, str)],
    changes: (str, str) -> int,
  }

  /// What the last step did, for the tests to do the same.
  type Step =
    | Begun({ name: str, values: Values, tables: Tables })
    | Added({ note: Note })
    | Started({ asked: Argument })
    | HasRead({ keys: Word -> Key })
    | Replied({ answer: Answer })
    | Over

  // Quint Connect reads each step from this variable.
  var lastAction: Step

  /// The store of the sequence `name` is empty. `joinsAt` has how the forms are joined for each
  /// number of notes.
  action beginsWith(name, ownJoins, joinsAt) = all {
    initWith(0.to(MAX_NOTES).mapBy(n => joinsAt(n))),
    lastAction' = Begun({
      name: name,
      values: {
        scores: SCORE, minimum: MINIMUM, limit: LIMIT, ownJoins: ownJoins,
      },
      tables: { alphabet: ALPHABET, ids: IDS, inside: INSIDE, changes: CHANGES },
    }),
  }
  action begins(name, joinsAt) = beginsWith(name, false, joinsAt)

  action adds(note) = all { addNote(note), lastAction' = Added({ note: note }) }
  action starts(asked) = all { startWith(asked), lastAction' = Started({ asked: asked }) }
  action reads = all { read, lastAction' = HasRead({ keys: joins.get(notes.length()) }) }
  action replies = all { reply, lastAction' = Replied({ answer: indexOf(question) }) }
  /// The command has ended, and another can start, as it could if the notes were added anew.
  action ends = all {
    phase == "answered", phase' = "idle",
    notes' = notes, joins' = joins, question' = question, startedAt' = startedAt,
    answer' = answer, lastAction' = Over,
  }

  /// Each of `texts` is added as a note of one piece.
  run says(texts) = texts.length().reps(i => adds([texts[i]]))
  /// A whole run of the command, to which no note is added.
  run asks(asked) = starts(asked).then(reads).then(replies).then(ends)

  pure def span(first, count) = Id({ first: first, count: count })

  // ----- Lists -----

  /// "license" scores 5 and is first. "stop" and "api" score 2, the least that is listed; "stop" is
  /// shared more often, so "api" is cut. "cost" scores 3, but every note has it, so it says nothing.
  run aListIsCutTest = begins("a list is cut", _ => JOINED)
    .then(says([
      Set("cost", "license", "stop"), Set("api", "cost", "license"), Set("cost", "stop"),
      Set("cost", "stop"), Set("cost", "stop"), Set("cost"), Set("cost"), Set("cost"),
    ]))
    .then(asks(span(0, 3)))
    .expect(aListIsCut)
    .expect(isList(answer, l => l.shown.length() == 2 and l.more == 1 and l.weak == 1))
    .then(asks(typed("license")))
    .expect(aListIsEmptyAndLinksAreWeak)
    .then(asks(typed("stop")))
    .expect(aListIsEmptyAndLinksAreWeak)

  /// Four words score the same and are shared as often, and the notes have them in another order
  /// than the alphabet. Then two of them score less, and what is left just fits.
  run theAlphabetOrdersAListTest = begins("the alphabet orders a list", _ => JOINED)
    .then(says([Set("stopped"), Set("api", "cost", "licensing"), Set("0"), Set("0"), Set("0")]))
    .then(asks(span(0, 2)))
    .expect(aListIsOrderedByTheAlphabet)
    .expect(isList(answer, l => l.shown.length() == 2 and l.more == 2 and l.weak == 0))
    .then(says([Set("api", "licensing"), Set("api", "licensing")]))
    .then(asks(span(0, 2)))
    .expect(isList(answer, l => l.shown.length() == 2 and l.more == 0 and l.weak == 2))

  /// A word that is above chance and scores 1 is not listed, nor is one in a single note with the
  /// word asked about, though it scores 3.
  run aLinkIsTooWeakTest = begins("a link is too weak", _ => JOINED)
    .then(says([Set("cost"), Set("cost"), Set("api")]))
    .then(asks(span(0, 1)))
    .expect(aListIsEmptyAndLinksAreWeak)
    .then(says([Set("cost"), Set("api", "license"), Set("0")]))
    .then(asks(typed("api")))
    .expect(aListIsEmptyAndLinksAreWeak)

  /// Only one word is in the notes that hold it, in either of its forms.
  run noOtherWordIsThereTest = begins("no other word is there", _ => JOINED)
    .then(says([Set("stop"), Set("0", "stops"), Set("cost")]))
    .then(asks(typed("stopped")))
    .expect(aListIsEmptyAndNoOtherWordIsThere)
    .expect(aWordThatNoNoteUsesHasAList)

  // ----- The forms of a word -----

  /// "stopped" is used most, but a search for "stop" finds every note. Of "license" and "licensing"
  /// each finds only its own, so both are shown, the one that finds more first.
  run theFormsShownFindEveryNoteTest = begins("the forms shown find every note", _ => JOINED)
    .then(says([
      Set("cost", "licensing", "stopped"), Set("cost", "license", "stopped"),
      Set("cost", "licensing", "stop"), Set("api"), Set("api"), Set("api"),
    ]))
    .then(asks(typed("cost")))
    .expect(anEntryShowsTwoForms)
    .then(asks(typed("licensing")))
    .then(asks(typed("license")))
    .then(asks(typed("stops")))
    .expect(aWordThatNoNoteUsesHasAList)
    .then(asks(span(1, 2)))

  /// Two forms find as many notes, in as many pieces, so the alphabet orders them. The notes have
  /// the later one first.
  run theAlphabetOrdersTheFormsTest = begins("the alphabet orders the forms", _ => JOINED)
    .then(says([Set("cost", "licensing"), Set("cost", "license"), Set("api"), Set("api")]))
    .then(asks(typed("cost")))
    .expect(anEntryShowsTwoForms)

  /// "stop" is counted as a form of "cost". The answer names both, also where nobody asked.
  run formsAreJoinedWronglyTest = begins("forms are joined wrongly", _ => WRONG)
    .then(says([
      Set("cost", "license"), Set("license", "stop"), Set("api"), Set("api", "stopped"),
    ]))
    .then(asks(typed("cost")))
    .expect(answer.read == AsWord(Set("cost", "stop")))
    .then(asks(typed("license")))
    .expect(anEntryShowsTwoForms)
    .then(asks(typed("stops")))
    .expect(answer.said == InOneNote(3))

  // ----- Notes added while the command runs -----

  /// From three notes on, the forms of "license" stand apart. The third is added before the command
  /// reads, and one more that has "license" before it answers. The answer is of three notes.
  run notesAreAddedWhileItRunsTest =
    begins("notes are added while it runs", n => if (n < 3) JOINED else APART)
    .then(says([Set("cost", "license"), Set("cost", "licensing")]))
    .then(asks(typed("license")))
    .expect(thePartIsTheWholeStore)
    .then(starts(typed("license")))
    .then(says([Set("api")]))
    .then(reads)
    .then(says([Set("cost", "license")]))
    .then(replies)
    .expect(notesAreAddedBeforeAndAfterItReads and answer.said == InOneNote(0))
    .then(ends)
    .then(asks(typed("license")))
    .expect(isList(answer, l => l.shown.length() == 1))

  /// The same with a list, whose every number would differ if the last notes were counted. Then a
  /// span ends at a note that is added when the command has started.
  run aListOfNotesAddedMeanwhileTest =
    begins("a list of notes added meanwhile", n => if (n < 4) APART else JOINED)
    .then(says([Set("cost", "license"), Set("api")]))
    .then(starts(typed("cost")))
    .then(says([Set("cost", "licensing"), Set("api")]))
    .then(reads)
    .then(says([Set("cost", "license"), Set("cost"), Set("api")]))
    .then(replies)
    .expect(notesAreAddedBeforeAndAfterItReads)
    .expect(isList(answer, l => l.ofPart == 2 and l.shown.length() == 1))
    .then(ends)
    .then(starts(span(6, 2)))
    .then(says([Set("stop")]))
    .then(reads)
    .then(replies)
    .expect(isList(answer, l => l.shown.length() == 1 and l.weak == 1))

  /// The code joins the forms by its own rule, which has "stops" and "stopped" as forms of "stop",
  /// also before a note has "stop". It has "stoped" as a form of none, so that brings suggestions.
  run theCodeJoinsTheFormsTest = beginsWith("the code joins the forms", true, _ => JOINED)
    .then(says([Set("api", "stops"), Set("api", "stopped"), Set("license")]))
    .then(asks(typed("stop")))
    .expect(aWordThatNoNoteUsesHasAList)
    .then(asks(typed("stoped")))
    .expect(twoNearFormsAreOneSuggestion)
    .then(starts(typed("stopped")))
    .then(says([Set("api", "stop")]))
    .then(reads)
    .then(says([Set("cost"), Set("licensing")]))
    .then(replies)
    .expect(notesAreAddedBeforeAndAfterItReads)
    .expect(isList(answer, l => l.ofPart == 3 and l.shown.length() == 1))
    .then(ends)
    .then(asks(typed("licensing")))
    .expect(aListIsEmptyAndNoOtherWordIsThere)
    .then(asks(span(0, 2)))

  // ----- When there is no list -----

  run thereIsNoListTest = begins("there is no list", _ => JOINED)
    .then(asks(typed("cost")))
    .then(says([Set("cost")]))
    .then(asks(typed("cost")))
    .expect(answer.said == InOneNote(0))
    .then(asks(span(0, 1)))
    .expect(thePartIsTheWholeStore)
    .then(says([Set("api", "cost"), Set("0", "cost")]))
    .then(asks(typed("cost")))
    .expect(thePartIsTheWholeStore)
    .then(asks(span(0, 3)))
    .expect(thePartIsTheWholeStore)
    .then(asks(typed("api")))
    .expect(oneNoteHasTheWord)
    .then(asks(Text(Set("cost", "license"))))
    .expect(theArgumentIsNotOneWord)
    .then(asks(Text(Set())))
    .expect(answer.said == NotOneWord(0))
    .then(asks(span(1, 3)))
    .expect(theSpanIsNotThere)
    .then(asks(span(3, 1)))
    .expect(theSpanIsNotThere)
    .then(says([Set("0")]))
    .then(asks(typed("0")))
    .then(asks(span(3, 1)))
    .expect(theSpanHasNoWords)

  /// "1+0" is an id to the memory, and none to a thread.
  run aSpanOfNoNotesOnAMemoryTest = begins("a span of no notes", _ => JOINED)
    .then(asks(span(0, 1)))
    .then(says([Set("cost"), Set("api"), Set("cost")]))
    .then(asks(span(1, 0)))
    .expect(theSpanIsNotThere)

  // ----- Suggestions -----

  run noWordIsNearTest = begins("no word is near", _ => JOINED)
    .then(says([Set("api"), Set("0", "api")]))
    .then(asks(typed("st")))
    .expect(noNoteHasANearWord)
    .then(asks(typed("licens")))
    .expect(noNoteHasANearWord)

  /// Four words contain "st". The one in the most notes is first, and the alphabet orders the
  /// others, of which two are cut.
  run suggestionsAreCutTest = begins("suggestions are cut", _ => APART)
    .then(says([Set("stopped"), Set("api", "stops"), Set("stops"), Set("stop"), Set("cost")]))
    .then(asks(typed("st")))
    .expect(suggestionsAreCut and suggestionsAreOrderedByTheirNotes)
    .then(says([Set("0", "stop")]))
    .then(asks(typed("st")))
    .expect(suggestionsAreCut and suggestionsAreOrderedByTheAlphabet)

  /// "licensing" contains "licens" and is in more notes, but "license" is one change away from it.
  /// Then "license" is in more notes, but it is two changes away from "icensi", which "licensing"
  /// contains.
  run aLongerWordComesSecondTest = begins("a longer word comes second", _ => APART)
    .then(says([Set("licensing"), Set("cost", "licensing"), Set("cost", "license")]))
    .then(asks(typed("licens")))
    .expect(aWordOneChangeAwayComesBeforeALongerOne)
    .then(says([Set("license"), Set("license")]))
    .then(asks(typed("icensi")))
    .expect(aLongerWordComesBeforeOneMoreChangesAway)

  /// "stop" and "stops" are two changes away from "stoped", and in as many notes. Then "stopped" is
  /// one change away, and first.
  run fewerChangesComeFirstTest = begins("fewer changes come first", _ => APART)
    .then(says([Set("stops"), Set("stop")]))
    .then(asks(typed("stoped")))
    .expect(suggestionsAreOrderedByTheAlphabet)
    .then(says([Set("stop"), Set("stopped")]))
    .then(asks(typed("stoped")))
    .expect(suggestionsAreCut)

  /// "stopped" is the nearest of three forms, so it is shown for all of them, with the notes of all.
  run aSuggestionIsOfEveryFormTest = begins("a suggestion is of every form", _ => JOINED)
    .then(says([Set("cost", "stop"), Set("stops"), Set("stopped"), Set("api")]))
    .then(asks(typed("stoped")))
    .expect(twoNearFormsAreOneSuggestion and aSuggestedWordIsInOtherFormsToo)
    .then(asks(typed("st")))

  /// "stop" is counted as a form of "cost", so the two are one suggestion.
  run aSuggestionOfFormsJoinedWronglyTest =
    begins("a suggestion of forms joined wrongly", _ => WRONG)
    .then(says([Set("stops"), Set("stop"), Set("cost"), Set("api")]))
    .then(asks(typed("st")))
    .expect(twoNearFormsAreOneSuggestion)
    .then(asks(typed("stoped")))

  // ----- Long notes in pieces, and notes that are not counted -----

  /// "api" is with "cost" in two pieces of one note, which is no link. Of the forms of "license"
  /// each finds one note, and "licensing" is in more pieces, so it is shown first.
  run aLongNoteIsInTwoPiecesOnAThreadTest = begins("a long note is in two pieces", _ => JOINED)
    .then(adds([Set("api", "cost", "licensing"), Set("api", "cost", "licensing")]))
    .then(says([Set("cost", "license"), Set("stop"), Set("stop")]))
    .then(asks(typed("cost")))
    .expect(anEntryCountsTwoPiecesOfOneNote and anEntryShowsTwoForms)
    .expect(aLinkRestingOnOneNoteIsLeftOut)
    .then(asks(typed("api")))
    .expect(answer.said == InOneNote(0))
    .then(asks(span(0, 1)))
    .expect(aListIsCut and anEntryCountsTwoPiecesOfOneNote)
    .then(asks(span(1, 2)))

  /// Words in different pieces of one note are not found together: "stop" is in as many notes with
  /// "license" as "cost" is.
  run wordsOfTwoPiecesAreApartOnAThreadTest =
    begins("words of two pieces are apart", _ => JOINED)
    .then(adds([Set("cost", "license"), Set("stop")]))
    .then(adds([Set("cost", "license"), Set("stop")]))
    .then(says([Set("api")]))
    .then(asks(typed("license")))
    .expect(isList(answer, l => l.shown.length() == 1 and l.weak == 0))

  /// The third note has "cost" and "license" in different pieces, so it is not among the notes that
  /// have them together, and is among those that have either. The last is not counted.
  run aNoteHasTwoWordsApartOnAThreadTest = begins("a note has two words apart", _ => JOINED)
    .then(adds([Set("cost", "license"), Set("stop")]))
    .then(says([Set("cost", "license")]))
    .then(adds([Set("license"), Set("cost")]))
    .then(says([Set("api")]))
    .then(adds([]))
    .then(asks(typed("cost")))
    .expect(aNoteHasBothWordsOnlyInDifferentPieces)
    .expect(isList(answer, l => l.partNotes == 3 and l.shown.length() == 1 and
      l.shown[0].inNotes == 2 and l.shown[0].inAllNotes == 3))
    .expect(answer.storeNotes == 4)
    .then(asks(span(0, 2)))
    .expect(anEntryIsInNotesOutsideThePart)
    .expect(isList(answer, l => l.ofPart == 3 and l.partNotes == 2))

  /// "cost" is in two pieces of one note, and "stop" in two notes, so "stop" is suggested first.
  run suggestionsCountNotesOnAThreadTest = begins("suggestions count notes", _ => APART)
    .then(says([Set("stop")]))
    .then(adds([Set("cost"), Set("cost", "stops")]))
    .then(says([Set("stop")]))
    .then(asks(typed("st")))
    .expect(suggestionsAreCut and suggestionsAreOrderedByTheirNotes)

  /// A note that is not counted keeps its place in a span, and is in no number.
  run aNoteIsNotCountedOnAThreadTest = begins("a note is not counted", _ => JOINED)
    .then(says([Set("cost")]))
    .then(adds([]))
    .then(asks(typed("cost")))
    .expect(answer.said == InOneNote(0))
    .then(asks(span(0, 1)))
    .expect(thePartIsTheWholeStore)
    .then(asks(span(1, 1)))
    .expect(theSpanHasNoWords)
    .then(says([Set("cost", "stop"), Set("api")]))
    .then(adds([]))
    .then(asks(span(1, 2)))
    .then(asks(typed("stop")))
    .expect(answer.said == InOneNote(2))
    .then(asks(span(2, 2)))
    .then(asks(span(3, 3)))
}
