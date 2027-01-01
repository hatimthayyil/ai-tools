# AGENTS.md (`ai-tools`)

## Prototype, then specification with refactoring

First build a working prototype, without formalizing it.

Then formalize and refactor together, one aspect at a time and as the need arises. The Quint specification states what we want the program to do, and it guides the refactoring of the Rust code. The specification has logical precedence: where the two differ, settle the specification first, and the code follows.

Do not formalize the prototype. A detail of the prototype is not a reason to write it into the specification. The specification holds only what we can arrive at independently: each part needs a reason that does not point at the prototype.
