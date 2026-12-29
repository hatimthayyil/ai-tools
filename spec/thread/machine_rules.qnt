// The rules, checked on the machine at a small size.
//
// `quint run` checks every invariant here in every state of a run. What each
// rule says is at its definition, in the file that its line names. The cases
// that the rules need are in `machine_small.qnt` and `machine_changes.qnt`.
module machine_rules {
  import sessions_and_thread.SessionsAndThread from "./sessions_and_thread"
  import id_rules from "./id_rules"
  import address_rules from "./address_rules"
  import turn_rules from "./turn_rules"
  import branch_rules from "./branch_rules"
  import sidethread_rules from "./sidethread_rules"
  import session_change_rules from "./session_change_rules"
  import segment_change_rules from "./segment_change_rules"
  import change_rules from "./change_rules"
  import deleted_change_rules from "./deleted_change_rules"
  import sidethread_change_rules from "./sidethread_change_rules"
  import machine(MOST_BRANCHES = 2, MOST_SESSIONS = 3) as small
    from "./machine"

  // The sessions and the thread as they were before the last operation, for the
  // rules about change. Empty until the first operation. It is no part of the
  // model: the machine does not know of it, and no operation reads it.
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

  // Ids, keys, counts and addresses.
  invariant noTwoThingsShareAnId = id_rules::noTwoThingsShareAnId(now)
  invariant noTwoSessionsShareAKey =
    id_rules::noTwoSessionsShareAKey(now.sessions)
  invariant noTwoBranchesShareACount =
    id_rules::noTwoBranchesShareACount(now.thread)
  invariant noTwoSidethreadsShareACount =
    id_rules::noTwoSidethreadsShareACount(now.thread)
  invariant noTwoThingsShareAnAddress =
    address_rules::noTwoThingsShareAnAddress(now.thread)

  // Items, turns and their copies.
  invariant onlyTheLastTurnOfASessionMayBeOpen =
    turn_rules::onlyTheLastTurnOfASessionMayBeOpen(now.sessions)
  invariant aTurnHasAnItem =
    turn_rules::aTurnHasAnItem(now.sessions, now.thread)
  invariant anItemIsInOneTurn = turn_rules::anItemIsInOneTurn(now.sessions)
  invariant aSegmentIsAPartOfItsSession =
    turn_rules::aSegmentIsAPartOfItsSession(now.sessions, now.thread)
  invariant onlyTheLastOfAnOpenSegmentMayBeBehind =
    turn_rules::onlyTheLastOfAnOpenSegmentMayBeBehind(now.sessions, now.thread)
  invariant aSessionIsCopiedFromItsStart =
    turn_rules::aSessionIsCopiedFromItsStart(now.sessions, now.thread)
  invariant aTurnIsCopiedOnce = turn_rules::aTurnIsCopiedOnce(now.thread)
  invariant noTurnIsCutAcrossTwoSegments =
    turn_rules::noTurnIsCutAcrossTwoSegments(now.sessions, now.thread)
  invariant anEndedSegmentHasATurn =
    turn_rules::anEndedSegmentHasATurn(now.thread)
  invariant noTwoOpenSegmentsNameOneSession =
    turn_rules::noTwoOpenSegmentsNameOneSession(now.thread)

  // Places, the trunk, stacks and bases.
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
  invariant aFoldedBranchIsAtTheTip =
    branch_rules::aFoldedBranchIsAtTheTip(now.sessions, now.thread)
  invariant aLandedBranchIsAtTheTip =
    branch_rules::aLandedBranchIsAtTheTip(now.sessions, now.thread)

  // Deleted branches.
  invariant aDeletedBranchIsInOnePlace =
    branch_rules::aDeletedBranchIsInOnePlace(now.thread)
  invariant aDeletedBranchHasNothingOpen =
    branch_rules::aDeletedBranchHasNothingOpen(now.thread)

  // Sidethreads and their links.
  invariant aSidethreadIsOpen = sidethread_rules::aSidethreadIsOpen(now.thread)
  invariant aSidethreadsFirstItemIsLinked =
    sidethread_rules::aSidethreadsFirstItemIsLinked(now.sessions, now.thread)
  invariant aLinkHasOneItemOutside =
    sidethread_rules::aLinkHasOneItemOutside(now.thread)
  invariant noTwoLinksHaveTheSameIds =
    sidethread_rules::noTwoLinksHaveTheSameIds(now.thread)

  // Change of sessions, from before the last operation to now.
  invariant noOperationChangesBoth = before.forall(old =>
    session_change_rules::noOperationChangesBoth(old, now))
  invariant aSessionKeepsItsHarnessAndKey = before.forall(old =>
    session_change_rules::aSessionKeepsItsHarnessAndKey(
      old.sessions, now.sessions))
  invariant aSessionGrowsAtItsEnd = before.forall(old =>
    session_change_rules::aSessionGrowsAtItsEnd(old.sessions, now.sessions))
  invariant anEndedTurnNeverChanges = before.forall(old =>
    session_change_rules::anEndedTurnNeverChanges(old.sessions, now.sessions))

  // Change of numbers and addresses.
  invariant noAddressChanges = before.forall(old =>
    address_rules::noAddressChanges(old.thread, now.thread))
  invariant aTurnKeepsItsNumberOnTheTrunk = before.forall(old =>
    address_rules::aTurnKeepsItsNumberOnTheTrunk(old.thread, now.thread))
  invariant aTurnKeepsItsNumberOnItsBranch = before.forall(old =>
    address_rules::aTurnKeepsItsNumberOnItsBranch(old.thread, now.thread))
  invariant aTurnKeepsItsNumberInItsSidethread = before.forall(old =>
    address_rules::aTurnKeepsItsNumberInItsSidethread(old.thread, now.thread))
  invariant anItemKeepsItsNumber = before.forall(old =>
    address_rules::anItemKeepsItsNumber(old.thread, now.thread))

  // Change of segments.
  invariant aNewSegmentHoldsWhatNoSegmentHeld = before.forall(old =>
    segment_change_rules::aNewSegmentHoldsWhatNoSegmentHeld(old, now))
  invariant aSegmentGrowsAtItsEnd = before.forall(old =>
    segment_change_rules::aSegmentGrowsAtItsEnd(old.thread, now.thread))
  invariant anEndedSegmentNeverChanges = before.forall(old =>
    segment_change_rules::anEndedSegmentNeverChanges(old.thread, now.thread))
  invariant aSegmentEndsWithAllThatWasSaid = before.forall(old =>
    segment_change_rules::aSegmentEndsWithAllThatWasSaid(old.thread, now))
  invariant aSegmentEndsAsItWas = before.forall(old =>
    segment_change_rules::aSegmentEndsAsItWas(old.thread, now.thread))
  invariant aStackLandsWithAllThatItsLastSessionSaid = before.forall(old =>
    segment_change_rules::aStackLandsWithAllThatItsLastSessionSaid(
      old.thread, now))
  invariant aNewerSessionComesInAfterAllOfTheOlder = before.forall(old =>
    segment_change_rules::aNewerSessionComesInAfterAllOfTheOlder(
      old.thread, now))

  // Change of the trunk and the branches.
  invariant noIdIsLost = before.forall(old =>
    change_rules::noIdIsLost(old, now))
  invariant theTrunkGrowsAtItsEnd = before.forall(old =>
    change_rules::theTrunkGrowsAtItsEnd(old.thread, now.thread))
  invariant theTrunkGainsAWholeStack = before.forall(old =>
    change_rules::theTrunkGainsAWholeStack(old.thread, now.thread))
  invariant aStackKeepsItsOrder = before.forall(old =>
    change_rules::aStackKeepsItsOrder(old.thread, now.thread))
  invariant aNewBranchStartsAtTheTip = before.forall(old =>
    change_rules::aNewBranchStartsAtTheTip(old.thread, now.thread))
  invariant aCountNeverChanges = before.forall(old =>
    change_rules::aCountNeverChanges(old.thread, now.thread))
  invariant aNameChangesAlone = before.forall(old =>
    change_rules::aNameChangesAlone(old.thread, now.thread))
  invariant aBaseNeverGoesDown = before.forall(old =>
    change_rules::aBaseNeverGoesDown(old.thread, now.thread))
  invariant aBaseMovesOnlyToTheTip = before.forall(old =>
    change_rules::aBaseMovesOnlyToTheTip(old.thread, now.thread))
  invariant anOperationChangesAtMostOneBranch = before.forall(old =>
    change_rules::anOperationChangesAtMostOneBranch(old.thread, now.thread))
  invariant aViewGrowsAtItsEndWhileTheBaseStays = before.forall(old =>
    change_rules::aViewGrowsAtItsEndWhileTheBaseStays(old.thread, now.thread))

  // Change of the deleted branches.
  invariant deletedBranchesStayAsTheyAre = before.forall(old =>
    deleted_change_rules::deletedBranchesStayAsTheyAre(old.thread, now.thread))
  invariant aBranchIsDeletedAsItIs = before.forall(old =>
    deleted_change_rules::aBranchIsDeletedAsItIs(old.thread, now.thread))
  invariant aBranchIsRestoredAsItWas = before.forall(old =>
    deleted_change_rules::aBranchIsRestoredAsItWas(old.thread, now.thread))

  // Change of sidethreads and their links.
  invariant aNewSidethreadHoldsItsWholeSession = before.forall(old =>
    sidethread_change_rules::aNewSidethreadHoldsItsWholeSession(
      old.thread, now))
  invariant aNewSidethreadHasOneLinkToItsSender = before.forall(old =>
    sidethread_change_rules::aNewSidethreadHasOneLinkToItsSender(
      old.thread, now.thread))
  invariant aSidethreadsLinksGrowAtTheEnd = before.forall(old =>
    sidethread_change_rules::aSidethreadsLinksGrowAtTheEnd(
      old.thread, now.thread))
  invariant aSidethreadChangesAlone = before.forall(old =>
    sidethread_change_rules::aSidethreadChangesAlone(old.thread, now.thread))
}
