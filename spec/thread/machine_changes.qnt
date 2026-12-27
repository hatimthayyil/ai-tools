// The cases that some rules about change need. Such a rule says little if its
// case never comes.
//
// `quint run` counts the runs that reach each observation here. It checks the
// rules of `machine_rules` too.
module machine_changes {
  import trunk.tip from "./trunk"
  import branch.view from "./branch"
  import change_rules.branchesInBoth from "./change_rules"
  // The machine, with `now` and with what was there `before` the last act.
  import machine_rules.* from "./machine_rules"

  // Two or more segments landed in one act. Only then does it matter in which
  // order they land.
  observation severalSegmentsLandedTogether = before.exists(old =>
    tip(now.thread.trunk) >= tip(old.thread.trunk) + 2)

  // The trunk grew while a branch with something in its view kept its base.
  observation theTrunkGrewPastAView = before.exists(old => and {
    tip(now.thread.trunk) > tip(old.thread.trunk),
    branchesInBoth(old.thread, now.thread).exists(((was, is)) =>
      was.base == is.base and view(old.thread.trunk, was) != List()),
  })
}
