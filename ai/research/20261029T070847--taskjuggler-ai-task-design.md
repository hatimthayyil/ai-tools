# TaskJuggler as a reference for ai task

Author: GPT-6 (Codex). Reviewed 2026-10-29.

Build a small `ai task` compiler around an authored plan and explicit recorded work outcomes. Use TaskJuggler as a reference for staged validation, source diagnostics, declared versus derived data, and the distinction between a plan and actual work. Use Beads as the closer reference for work lifecycle and readiness. This recommendation stays within the agreed v1 scope: hierarchy, validation, ready tasks and execution order. The design choices below remain proposals.

This research extends the [task compiler survey](20261020T215728--ai-task-compiler-survey.md) and [Beads comparison](20261028T185346--beads-memory-agent-comparison.md). It reviews TaskJuggler 3.7.2 at `c0c4cea1f00ce590333ef073739c4e9855d3fdc0`, its source manual and test fixtures, alongside official documentation. The live manual identifies version 3.8.4; pinned source links below support claims about the local 3.7.2 checkout. Ruby and `tj3` were unavailable, so no runtime execution or tests took place.

**The useful compiler model.** TaskJuggler reads project files, builds a project model, resolves dependencies, checks constraints, calculates schedules and renders reports. Its preparation step constructs dependency references, propagates initial values and checks loops before allocating time. It performs further checks after scheduling. These explicit stages help separate invalid declarations from failed calculations and make the resulting plan inspectable. See the [public facade](https://github.com/taskjuggler/TaskJuggler/blob/c0c4cea1f00ce590333ef073739c4e9855d3fdc0/lib/taskjuggler/TaskJuggler.rb#L42-L176) and [preparation/checking sequence](https://github.com/taskjuggler/TaskJuggler/blob/c0c4cea1f00ce590333ef073739c4e9855d3fdc0/lib/taskjuggler/Project.rb#L1094-L1165).

The implementation mutates one shared `Project` model throughout these stages. Parser reductions create task objects and copy inherited attributes as they read declarations. Attributes track whether the author supplied a value or a parent supplied it; later assignment modes distinguish inherited and computed values. This supports useful explanations without establishing an immutable syntax-tree/intermediate-representation architecture. For ai task, the transferable principle is to keep authored declarations distinguishable from their derived consequences. See [task construction](https://github.com/taskjuggler/TaskJuggler/blob/c0c4cea1f00ce590333ef073739c4e9855d3fdc0/lib/taskjuggler/TjpSyntaxRules.rb#L6112-L6129) and [attribute provenance](https://github.com/taskjuggler/TaskJuggler/blob/c0c4cea1f00ce590333ef073739c4e9855d3fdc0/lib/taskjuggler/AttributeBase.rb#L24-L103).

TaskJuggler's `--check-syntax` stops after parsing. Dependency resolution and cycle checking occur during scheduling preparation. `--no-reports` runs scheduling and skips report generation. Thus its syntax-check mode supplies only part of the proposed ai task validation contract. A useful ai task check should resolve identities and validate the work graph independently of calendar calculations. See the [CLI control flow](https://github.com/taskjuggler/TaskJuggler/blob/c0c4cea1f00ce590333ef073739c4e9855d3fdc0/lib/taskjuggler/apps/Tj3.rb#L181-L213).

| Treatment | TaskJuggler idea | Suggested ai task use |
| --- | --- | --- |
| Borrow | Staged preparation and checking | Parse, resolve, validate, derive and explain a plan |
| Borrow | Source-aware diagnostic codes and cycle paths | Identify the task and prerequisite declaration responsible |
| Borrow | Authored, inherited and computed distinctions | Explain the origin of a constraint or derived blocker |
| Adapt | Plan versus actual resource work | Keep intended work separate from recorded outcomes |
| Adapt | Hierarchical authoring and references | Preserve containment while giving tasks identity independent of location |
| Design for ai task | Runtime readiness and revised plans | Combine explicit prerequisites with retained, accepted results |
| Defer | Dates, effort, staffing and resource criticalness | Evaluate when calendar or capacity planning becomes necessary |
| Defer | Scenario inheritance and full template machinery | Add after ordinary plans and revisions work end to end |

**The dependency graph has different semantics.** TaskJuggler represents temporal relationships between task endpoints. `B depends A` constrains B's start by A's end; `B depends A { onstart }` constrains B's start by A's start. `A precedes B { onend }` constrains A's end by B's end. Calendar gaps, working-time gaps and ASAP/ALAP scheduling direction add further meaning. The implementation builds separate predecessor/successor lists for starts and ends. See [endpoint cross-references](https://github.com/taskjuggler/TaskJuggler/blob/c0c4cea1f00ce590333ef073739c4e9855d3fdc0/lib/taskjuggler/TaskScenario.rb#L154-L178) and [dependency modifiers](https://github.com/taskjuggler/TaskJuggler/blob/c0c4cea1f00ce590333ef073739c4e9855d3fdc0/lib/taskjuggler/TjpSyntaxRules.rb#L6015-L6066).

That graph can describe overlapping scheduled work. An ai task prerequisite should instead say that another task's required result must be available before this work can begin. A calculated predecessor end date supplies a forecast; accepted completion supplies evidence about what happened. Converting these meanings into the same edge would obscure the distinction.

Containment also needs care. TaskJuggler leaves siblings unordered unless declarations constrain them, but it inherits `depends` and `precedes` from parents. Children copy these attributes during parsing, and their own list declarations append to inherited values. Some declarations must appear before children. The earlier survey's separation of containment and prerequisites therefore needs this qualification: TaskJuggler's hierarchy can carry execution constraints through inheritance. See the [attribute definitions](https://github.com/taskjuggler/TaskJuggler/blob/c0c4cea1f00ce590333ef073739c4e9855d3fdc0/lib/taskjuggler/Project.rb#L240-L313) and [inheritance implementation](https://github.com/taskjuggler/TaskJuggler/blob/c0c4cea1f00ce590333ef073739c4e9855d3fdc0/lib/taskjuggler/PropertyTreeNode.rb#L216-L261).

For ai task v1, I recommend explicit prerequisites between actionable leaves, with containers grouping scope and summarising progress. Sibling order would control presentation. The compiler would introduce no implicit inherited prerequisites. If container prerequisites later prove useful, their expansion and completion policy should appear in the compiled plan so users can inspect the consequences.

TaskJuggler rejects unknown dependencies, self-dependencies, ancestor/descendant targets and duplicate targets. Its cycle detector follows endpoint paths through hierarchy and reports where the loop continues. ai task can borrow the diagnostic approach while checking its simpler leaf prerequisite DAG. Retaining a source location on each edge would improve precision: TaskJuggler's dependency object lacks its own location, and scheduler errors often point to task declarations. See [dependency checks](https://github.com/taskjuggler/TaskJuggler/blob/c0c4cea1f00ce590333ef073739c4e9855d3fdc0/lib/taskjuggler/TaskScenario.rb#L2317-L2360), [loop reporting](https://github.com/taskjuggler/TaskJuggler/blob/c0c4cea1f00ce590333ef073739c4e9855d3fdc0/lib/taskjuggler/TaskScenario.rb#L616-L644) and [dependency fields](https://github.com/taskjuggler/TaskJuggler/blob/c0c4cea1f00ce590333ef073739c4e9855d3fdc0/lib/taskjuggler/TaskDependency.rb#L18-L42).

**Scheduled, reported and accepted are different facts.** TaskJuggler calls a task ready when it has enough start/end and duration information to calculate its schedule. It schedules selected tasks into time slots and propagates newly calculated dates. The algorithm orders candidates by priority, path criticalness and source sequence, scanning again after each scheduled task. Its manual describes a heuristic rather than a global optimisation search. See [ready-for-scheduling](https://github.com/taskjuggler/TaskJuggler/blob/c0c4cea1f00ce590333ef073739c4e9855d3fdc0/lib/taskjuggler/TaskScenario.rb#L910-L974), [candidate selection](https://github.com/taskjuggler/TaskJuggler/blob/c0c4cea1f00ce590333ef073739c4e9855d3fdc0/lib/taskjuggler/Project.rb#L1169-L1238) and [scheduler internals](https://taskjuggler.org/tj3/manual/TaskJuggler_Internals.html).

An authored `complete` percentage affects reporting without changing scheduling. When no percentage is supplied, TaskJuggler can derive it from dates or scheduled effort: a task whose end lies before `now` becomes 100% complete. Its calculated status then reads “done.” These values cannot establish whether an agent delivered the required result. See [percentage semantics](https://github.com/taskjuggler/TaskJuggler/blob/c0c4cea1f00ce590333ef073739c4e9855d3fdc0/lib/taskjuggler/TjpSyntaxRules.rb#L6322-L6338) and [completion/status calculation](https://github.com/taskjuggler/TaskJuggler/blob/c0c4cea1f00ce590333ef073739c4e9855d3fdc0/lib/taskjuggler/TaskScenario.rb#L2422-L2495).

Bookings provide the stronger transferable idea: the author supplies resource/time records for performed work, and the compiler loads them before calculating the future. Freeze exports bookings and a new `now` boundary for inclusion in later runs. Users must review those inputs; freezing a forecast does not establish acceptance. Time sheets report work and variance, but this review did not establish the documented automatic sheet-to-booking conversion in the inspected source. The recommendation rests on verified explicit bookings. See [actuals loading](https://github.com/taskjuggler/TaskJuggler/blob/c0c4cea1f00ce590333ef073739c4e9855d3fdc0/lib/taskjuggler/TaskScenario.rb#L2003-L2140), [freeze/export](https://github.com/taskjuggler/TaskJuggler/blob/c0c4cea1f00ce590333ef073739c4e9855d3fdc0/lib/taskjuggler/TaskJuggler.rb#L218-L283) and the [day-to-day workflow](https://taskjuggler.org/tj3/manual/Day_To_Day_Juggling.html).

For ai task, preserve recorded outcomes and recalculate their implications under the current plan. A successful `done` outcome should mean the completion criterion was satisfied, with suitable evidence. Cancellation records abandoned scope and should leave normal dependents blocked until an explicit plan change removes or replaces the requirement. This proposal needs no universal human approval stage; acceptance can follow the rule appropriate to the task.

**Identity and revision require ai-specific choices.** TaskJuggler's explicit short ID survives a display-name change, but its full ID contains parent IDs. A move changes the address used by dependencies and bookings. Omitted IDs derive from property counts. These conventions are convenient for source files but unsuitable as the only persistent join between a plan and recorded progress. ai task should retain stable identity through renaming and moves, while deriving readable paths from containment. See [ID construction](https://github.com/taskjuggler/TaskJuggler/blob/c0c4cea1f00ce590333ef073739c4e9855d3fdc0/lib/taskjuggler/PropertyTreeNode.rb#L86-L128).

TaskJuggler scenarios vary attributes across one shared set of tasks and resources. They can compare allocations, estimates or dates, but cannot represent independent task decompositions. A scenario named “baseline” also receives inherited values according to its declarations; the name gives no snapshot guarantee. Retaining source and includes in version control can preserve a historical plan. Scenarios supply a different feature from comparing a proposed graph revision with retained work outcomes. See [scenario semantics](https://github.com/taskjuggler/TaskJuggler/blob/c0c4cea1f00ce590333ef073739c4e9855d3fdc0/lib/taskjuggler/TjpSyntaxRules.rb#L5089-L5110).

A coherent ai task model would distinguish three inputs/outputs:

- **Plan:** task identity, containment, title, completion criteria and declared prerequisites.
- **Progress:** recorded working, successful completion or cancellation, with result/evidence references.
- **Derived view:** ready tasks, direct and transitive blockers, container summaries and a canonical ordering.

Compilation could run again without losing progress because it would read retained outcomes as input. This is a semantic boundary, leaving file format, storage and revision representation open.

An illustrative authored plan could look like this; YAML and these fields are examples rather than selected syntax:

```yaml
tasks:
  - id: export
    title: Make exports recoverable
  - id: contract
    parent: export
    title: Agree recovery behavior
  - id: writer
    parent: export
    title: Implement recoverable writes
    needs: [contract]
  - id: reader
    parent: export
    title: Implement interrupted-export recovery
    needs: [contract]
  - id: verify
    parent: export
    title: Verify interruption cases
    needs: [writer, reader]
```

Initially only `contract` is ready. Successful completion releases `writer` and `reader`; both results release `verify`. A canonical topological order can print writer before reader, without requiring that execution order. A new task depending only on writer could start as soon as writer finishes, while reader remains active. The ready frontier should respond to individual outcomes without imposing global waves.

Revisions then need a small, reviewable policy:

1. Renaming writer or moving it into another container should preserve its result through stable identity. A preview can show the changed title/path without resetting progress.
2. Adding a prerequisite or changing acceptance criteria after writer is done should identify the affected completed work and ask for an explicit disposition. Preserve its evidence while deciding whether it still satisfies the revised task. Silent reuse and silent reset would each lose important meaning.
3. Removing started work, canceling contract or reopening writer should expose the effect on dependents. Completed verification remains part of history; whether it requires revalidation under the revised plan is a separate decision. Deleting a declaration should not erase evidence that work happened.

TaskJuggler can detect conflicts between supplied dates/bookings and a new schedule. It supplies no native accepted/canceled/reopened work lifecycle or semantic policy for these edits. The above rules extend the earlier survey's proposals; they require agreement before implementation.

**Determinism and scope.** TaskJuggler has an explicit scheduling tie-break, but source order affects inheritance and sequence. Its default `now` reads the clock, projection mode consumes it, and random resource selection exists. Reproducibility therefore depends on inputs and policies. For ai task v1, document a stable tie-break and derive the same semantic view from the same normalised plan, recorded outcomes and explicit policy. That leaves byte-identical output as a separate question. See [clock default](https://github.com/taskjuggler/TaskJuggler/blob/c0c4cea1f00ce590333ef073739c4e9855d3fdc0/lib/taskjuggler/Project.rb#L79-L105) and [resource selection](https://github.com/taskjuggler/TaskJuggler/blob/c0c4cea1f00ce590333ef073739c4e9855d3fdc0/lib/taskjuggler/Allocation.rb#L73-L124).

A required TaskJuggler backend would import Ruby and the temporal/resource model into a smaller work-state problem. Its strongest present value is as design reference and later calendar-scheduling candidate. Templates, claims and leases can follow reliable authored plans and outcomes; worker dispatch, resources, dates and cost accounting remain later layers. Beads already demonstrates the richer work coordination direction if that becomes necessary.

This review inspected fixtures for [endpoint dependencies and gaps](https://github.com/taskjuggler/TaskJuggler/blob/c0c4cea1f00ce590333ef073739c4e9855d3fdc0/test/TestSuite/Scheduler/Correct/Depends.tjp#L8-L41), [inherited attributes](https://github.com/taskjuggler/TaskJuggler/blob/c0c4cea1f00ce590333ef073739c4e9855d3fdc0/test/TestSuite/Scheduler/Correct/InheritedAttributes.tjp#L9-L28), start/end inheritance, bookings and scheduling modes, plus expected unknown/self/parent/child/duplicate dependency errors and endpoint loop diagnostics. Those assertions support the source reading; they were not executed. Compared with the earlier survey, the main refinements are inherited dependency constraints, the limited syntax-check phase, forecast-derived completion, shared-topology scenarios and the absence of edited-plan/outcome reconciliation. Authoring format, container work policy and the handling of changed completed work remain open decisions.
