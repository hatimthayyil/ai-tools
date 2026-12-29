# The architecture of ai-tools

A model of the system in [LikeC4](https://likec4.dev): its parts, how they are connected, where they run, and three flows. Every picture is drawn from the same model.

## Open it

In the repository:

```sh
devenv shell architecture
```

It prints an address, such as `http://localhost:5173/`, and opens it in your browser. The page follows the files as you edit them. Ctrl-C ends it. Click a part for its description, its specification and its source.

To check the files after an edit: `devenv shell -- likec4 validate spec/architecture`.

## What the colours say

| | Part | Line | Meaning |
|---|---|---|---|
| Built | green, a tick | solid | It exists and works today. |
| Planned | blue, a clock | dashed | Hatim has decided it. It is not built yet. |
| Proposed | amber, a question mark | dotted | A suggestion. Hatim has not ruled on it. |

## The files

- `specification.c4`: the kinds of parts, and the three stages.
- `model.c4`: the parts and their connections.
- `deployment.c4`: where the parts are, for each type of user.
- `views.c4`: the pictures.

## Keep it true

A branch that adds, removes or renames a part updates this model in the same branch. So does one that builds a planned part: it changes the tag to `#built` and links the specification and the source.

## Which tool draws what

- **LikeC4**: the system's parts and flows, here.
- **Mermaid** (`mmdc`): state machines, records, and other pictures.
- **PlantUML** (`plantuml`): what Mermaid has no notation for.
