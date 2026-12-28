// The rules, checked on the machine at a small size.
//
// `quint run` checks every invariant here in every state of a run. What each
// rule says is at its definition, in the file that its line names. The cases
// that some rules about change need are in `machine_changes.qnt`.
module machine_rules {
  import sessions_and_thread.SessionsAndThread from "./sessions_and_thread"
  import id_rules from "./id_rules"
  import turn_rules from "./turn_rules"
  import branch_rules from "./branch_rules"
  import sidethread_rules from "./sidethread_rules"
  import change_rules from "./change_rules"
  import deleted_change_rules from "./deleted_change_rules"
  import sidethread_change_rules from "./sidethread_change_rules"
  import machine(BRANCH_NAMES = Set("a", "b")) as small from "./machine"

  // The sessions and the thread as they were before the last act, for the rules
  // about change. Empty until the first act. It is no part of the model: the
  // machine does not know of it, and no act reads it.
  var before: Set[SessionsAndThread]

  val now: SessionsAndThread = small::sessionsAndThread

  action init: bool = all {
    small::init,
    before' = Set(),
  }

  action step: bool = all {
    before' = Set(now),
    small::step,
  }

  // Ids and names.
  invariant noTwoThingsShareAnId = id_rules::noTwoThingsShareAnId(now)
  invariant noTwoSessionsShareAName =
    id_rules::noTwoSessionsShareAName(now.sessions)
  invariant noBranchHasTwoNames = id_rules::noBranchHasTwoNames(now.thread)

  // Items, turns, sessions and segments.
  invariant aSessionEndsWhereItsOpenSegmentEnds =
    turn_rules::aSessionEndsWhereItsOpenSegmentEnds(now.sessions, now.thread)
  invariant aSegmentIsAPartOfItsSession =
    turn_rules::aSegmentIsAPartOfItsSession(now.sessions, now.thread)
  invariant noTwoOpenSegmentsNameOneSession =
    turn_rules::noTwoOpenSegmentsNameOneSession(now.thread)
  invariant aSessionIsWhollyInItsSegments =
    turn_rules::aSessionIsWhollyInItsSegments(now.sessions, now.thread)
  invariant aSegmentHasATurn = turn_rules::aSegmentHasATurn(now.thread)
  invariant aTurnHasAnItem = turn_rules::aTurnHasAnItem(now.sessions)
  invariant aTurnIsInAtMostOneSegment =
    turn_rules::aTurnIsInAtMostOneSegment(now.thread)
  invariant anItemIsInOneTurn = turn_rules::anItemIsInOneTurn(now.sessions)

  // The trunk, stacks, bases and views.
  invariant aSegmentIsInOnePlace =
    branch_rules::aSegmentIsInOnePlace(now.thread)
  invariant aSessionIsInOnePlace =
    branch_rules::aSessionIsInOnePlace(now.thread)
  invariant aLandedSessionIsInNoStack =
    branch_rules::aLandedSessionIsInNoStack(now.thread)
  invariant aLandedSegmentHasItsBranch =
    branch_rules::aLandedSegmentHasItsBranch(now.thread)
  invariant everyTrunkSegmentIsEnded =
    branch_rules::everyTrunkSegmentIsEnded(now.thread)
  invariant onlyTheLastOfAStackMayBeOpen =
    branch_rules::onlyTheLastOfAStackMayBeOpen(now.thread)
  invariant aBaseIsWithinTheTrunk =
    branch_rules::aBaseIsWithinTheTrunk(now.thread)
  invariant foldSetsTheBaseToTheTip =
    branch_rules::foldSetsTheBaseToTheTip(now.thread)
  invariant foldLeavesNothingOpen =
    branch_rules::foldLeavesNothingOpen(now.thread)
  invariant landSetsTheBaseToTheTip =
    branch_rules::landSetsTheBaseToTheTip(now.thread)
  invariant aTrunkTurnHasOneNumber =
    branch_rules::aTrunkTurnHasOneNumber(now.thread)

  // Deleted branches.
  invariant aDeletedBranchIsInOnePlace =
    branch_rules::aDeletedBranchIsInOnePlace(now.thread)
  invariant aDeletedBranchHasNothingOpen =
    branch_rules::aDeletedBranchHasNothingOpen(now.thread)

  // Sidethreads and their links.
  invariant aSidethreadIsOpen = sidethread_rules::aSidethreadIsOpen(now.thread)
  invariant aSidethreadHasItsSessionToItself =
    sidethread_rules::aSidethreadHasItsSessionToItself(now.sessions, now.thread)
  invariant aSidethreadsFirstItemIsLinked =
    sidethread_rules::aSidethreadsFirstItemIsLinked(now.thread)
  invariant aLinkHasOneItemOutside =
    sidethread_rules::aLinkHasOneItemOutside(now.thread)
  invariant noTwoLinksHaveTheSameIds =
    sidethread_rules::noTwoLinksHaveTheSameIds(now.thread)

  // Change, from before the last act to now.
  invariant noIdIsLost = before.forall(old =>
    change_rules::noIdIsLost(old, now))
  invariant aSessionKeepsItsHarnessAndName = before.forall(old =>
    change_rules::aSessionKeepsItsHarnessAndName(old, now))
  invariant aSessionGrowsAtItsEnd = before.forall(old =>
    change_rules::aSessionGrowsAtItsEnd(old, now))
  invariant aNewSegmentHoldsWhatNoSegmentHeld = before.forall(old =>
    change_rules::aNewSegmentHoldsWhatNoSegmentHeld(old, now))
  invariant aSegmentGrowsAtItsEnd = before.forall(old =>
    change_rules::aSegmentGrowsAtItsEnd(old.thread, now.thread))
  invariant anEndedSegmentNeverChanges = before.forall(old =>
    change_rules::anEndedSegmentNeverChanges(old.thread, now.thread))
  invariant theTrunkGrowsAtItsEnd = before.forall(old =>
    change_rules::theTrunkGrowsAtItsEnd(old.thread, now.thread))
  invariant theTrunkGainsAWholeStack = before.forall(old =>
    change_rules::theTrunkGainsAWholeStack(old.thread, now.thread))
  invariant aStackKeepsItsOrder = before.forall(old =>
    change_rules::aStackKeepsItsOrder(old.thread, now.thread))
  invariant aNewBranchStartsAtTheTip = before.forall(old =>
    change_rules::aNewBranchStartsAtTheTip(old.thread, now.thread))
  invariant aBranchKeepsItsName = before.forall(old =>
    change_rules::aBranchKeepsItsName(old.thread, now.thread))
  invariant aBaseNeverGoesDown = before.forall(old =>
    change_rules::aBaseNeverGoesDown(old.thread, now.thread))
  invariant aBaseMovesOnlyToTheTip = before.forall(old =>
    change_rules::aBaseMovesOnlyToTheTip(old.thread, now.thread))
  invariant anActChangesAtMostOneBranch = before.forall(old =>
    change_rules::anActChangesAtMostOneBranch(old.thread, now.thread))
  invariant aTrunkTurnKeepsItsNumber = before.forall(old =>
    change_rules::aTrunkTurnKeepsItsNumber(old.thread, now.thread))
  invariant aViewKeepsItsNumbersWhileTheBaseStays = before.forall(old =>
    change_rules::aViewKeepsItsNumbersWhileTheBaseStays(old.thread, now.thread))

  // Change of the deleted branches.
  invariant deletedBranchesStayAsTheyAre = before.forall(old =>
    deleted_change_rules::deletedBranchesStayAsTheyAre(old.thread, now.thread))
  invariant aBranchIsDeletedAsItIs = before.forall(old =>
    deleted_change_rules::aBranchIsDeletedAsItIs(old.thread, now.thread))
  invariant aBranchIsRestoredAsItWas = before.forall(old =>
    deleted_change_rules::aBranchIsRestoredAsItWas(old.thread, now.thread))
  invariant theLastDeletedOfItsNameIsRestored = before.forall(old =>
    deleted_change_rules::theLastDeletedOfItsNameIsRestored(
      old.thread, now.thread))

  // Change of sidethreads and their links.
  invariant aNewSidethreadHoldsOneItem = before.forall(old =>
    sidethread_change_rules::aNewSidethreadHoldsOneItem(old.thread, now.thread))
  invariant aNewSidethreadHasOneLinkToItsSender = before.forall(old =>
    sidethread_change_rules::aNewSidethreadHasOneLinkToItsSender(
      old.thread, now.thread))
  invariant aSidethreadsLinksGrowAtTheEnd = before.forall(old =>
    sidethread_change_rules::aSidethreadsLinksGrowAtTheEnd(
      old.thread, now.thread))
  invariant aSidethreadChangesAlone = before.forall(old =>
    sidethread_change_rules::aSidethreadChangesAlone(old.thread, now.thread))
}
