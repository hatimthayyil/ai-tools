# Rust release practice

Written by Claude Opus 5.5, 2026-11-27.

How Rust software is versioned, released, built and published in 2025–2026: the standards, the tools and what established projects do. Each option is judged against one project shape: a single-crate CLI binary, pre-1.0, one maintainer with agents preparing changes, Linux and Nix first, Conventional Commits, GitHub, release tags signed by the maintainer. Where libraries or large teams get a different answer, the note says so.

Numbers in brackets cite the sources listed at the end. Tool versions and dates come from each project's GitHub releases, read on 2026-11-27. Maintainer counts are human commit authors on the default branch over the 12 months to that date. **(u)** marks a claim taken from a secondary source, a source I could not open, or my own inference. Current stable Rust is 1.100.0, released 2026-11-12 [1].

## 1. Versioning

### SemVer and Cargo's 0.x rule

- SemVer reserves `0.y.z` for initial development: "Anything MAY change at any time" [2].
- Cargo is stricter than SemVer about 0.x. Cargo "uses the convention that only changes in the left-most non-zero component are considered incompatible": in `0.y.z` a change to `y` is breaking and a change to `z` is compatible, and every `0.0.z` release is breaking [3]. A requirement `0.2.3` means `>=0.2.3, <0.3.0` [4].
- Cargo's SemVer guide covers library APIs. For binaries it says "You will need to decide if and how you want to employ a SemVer contract with your users" [3].
- Raising `rust-version` is "assumed to be a minor incompatibility" [5]; the SemVer guide lists it as possibly breaking [3].

### How applications version

| Scheme | Projects | Rule |
|---|---|---|
| 0.x, minor means breaking | uv, ruff (stated policy); jj, nushell (breaking changes ship in minor releases [48] [42]) | uv bumps "the minor version number ... for breaking changes, and the patch version number ... for bug fixes, enhancements, and other non-breaking changes" [6]. Ruff does the same until its API is stable [7]. |
| Major means breaking, used freely | ripgrep 16.0.0, starship 1.27.0 | ripgrep 16 is "a new major version release" that is mostly bug fixes and a few new flags [8]. |
| CalVer | helix | `YY.0M(.MICRO)`, written in `Cargo.toml` as `22.7.0` because "Cargo only accepts SemVer versions" [9]. |
| 1.x with LTS lines | tokio | Patch releases "should only contain bug fixes or documentation changes"; minor releases may raise the MSRV [10]. |
| Tied to a release train | cargo | 0.x permanently; "The minor version is always 1 greater than the Rust release it is a part of" [11]. |
| Computed in CI | GitButler | CI reads the channel's current version from GitButler's release API and bumps patch, minor or major [12]. |

- uv calls itself "widely used in production and ... stable software" while staying at 0.x [6].
- uv and ruff version their internal crates `0.0.x`, incremented on every release, with "no stability guarantees" [6] [7].

### SemVer checking

- cargo-semver-checks lints a crate's public API against the previous release, using rustdoc JSON [13]. It has 245 lints [14]. v0.51.0 came out on 3 October; the releases page shows no year, and the sequence places it in 2026 [15].
- It checks libraries only. release-plz's docs say "cargo-semver-checks only works with packages containing a library" [16].
- It cannot see type changes yet, such as a parameter changing from `i64` to `String`, and its handling of cross-crate re-exports is unreliable. These two gaps block merging it into `cargo publish`. The 2026 project goal names "funding and development capacity" as the main blocker [14].
- tokio runs it in CI through `obi1kenobi/cargo-semver-checks-action@v2` [17]. release-plz runs it by default for libraries and uses the result to choose the version bump [18].
- A binary has no equivalent tool. Its contract is its flags, output, exit codes and file formats, and only the project's own tests check those **(u)**.

### MSRV

- `rust-version` in `[package]` makes Cargo refuse to build on older toolchains, and `cargo add` picks dependency versions that support it [5].
- The MSRV-aware resolver (resolver `"3"`) shipped in Rust 1.84 and is the default for edition 2024 [19]. It prefers dependency versions compatible with `rust-version`.
- Cargo's advice is to choose a policy and state it. "The simplest policy to support is to always use the latest Rust version"; "N-2" is one of its examples [5].
- Policies in use:
  - uv: never newer than N-2 [20];
  - nushell: a toolchain two releases behind stable, unless a new feature is wanted [21];
  - tokio: at least six months old, raised only in a minor release [22];
  - serde: `rust-version = "1.56"`, with CI on 1.56, 1.60 and 1.71 [23] [24];
  - jj requires 1.97.1, starship 1.95 and helix 1.90, each set in the project's `Cargo.toml`.
- Tools: cargo-msrv finds the lowest working version; its latest release is 0.20.0-beta.7 (2026-11-24) [25]. cargo-hack runs any cargo command on `package.rust-version` [26].
- MSRV matters most for libraries, because a dependency's MSRV bump passes to every crate that uses it. Users of a prebuilt binary never see it: uv's MSRV "is only relevant to users who build uv from source" [20]. Distributions that build from source do see it.

### When to go 1.0

- SemVer's FAQ: "If your software is being used in production, it should probably already be 1.0.0", and "If you're worrying a lot about backward compatibility, you should probably already be 1.0.0" [2].
- Conventional Commits, on initial development: "proceed as if you've already released the product" [27].
- Cargo's documentation gives no advice on when to reach 1.0 [3].
- Widely used Rust CLIs stay at 0.x for years: uv 0.13, ruff 0.17, jj 0.47, nushell 0.117, zellij 0.46 [28]. jj's README warns of "backward-incompatible changes to the on-disk formats before version 1.0.0" [29].
- Libraries feel 1.0 more. Dependents pin with caret ranges, so every 0.x minor and every new major is a forced upgrade for the whole ecosystem **(u)**. tokio (1.54) and serde (1.0.229) have stayed on 1.x for years [28].

## 2. Changelogs and release notes

### Standards

- Keep a Changelog 1.1.0: "Changelogs are *for humans*, not machines"; latest version first, each with a date; an `Unreleased` section at the top; the change types `Added`, `Changed`, `Deprecated`, `Removed`, `Fixed`, `Security` [30]. It warns: "Using commit log diffs as changelogs is a bad idea: they're full of noise" [30]. It has no type for breaking changes.
- Conventional Commits 1.0.0: `fix` maps to a patch release, `feat` to a minor release, and a `BREAKING CHANGE:` footer or a `!` before the colon to a major release [27]. The spec says nothing about 0.x.
- Tools fill in the 0.x mapping themselves:
  - release-please has `bump-minor-pre-major` and `bump-patch-for-minor-pre-major` [31];
  - release-plz follows Cargo's rule by default and warns that `features_always_increment_minor` "violates the Cargo SemVer rules" [16].

### Where entries come from

| Source | Tools | Projects |
|---|---|---|
| Commit messages | git-cliff 2.14.2 (2026-09-18) [32]; release-plz, which uses git-cliff [18]; release-please [33]; cocogitto [34]; cargo-smart-release [35] | starship (release-please) [36] |
| Change files in the repo | knope change files, whose frontmatter sets each package's bump (`knope: major`) [37]; changesets, for npm [38]; jj's own `changelog/<type>/` notes, compiled by a script at release [39] [40] | jj, knope |
| PR descriptions and labels | rooster, Astral's tool, builds entries from PR titles and labels [41]; nushell's "Release notes summary" PR section with `notes:*` labels [42] | uv, ruff, nushell |
| Written by hand | none | ripgrep [43], helix [9], tokio [44], cargo [11], serde, whose GitHub release notes are one line [45] |

### The editing pass

Every large project edits generated entries before release.
- jj copy-edits the compiled section, for example to "Catch any miscategorized changelog items, such as a breaking change that was filed as a new feature" [40].
- Cargo reviews each PR and rewrites it "from the user's perspective"; "Most PRs are deleted, since they are not relevant to users of Cargo" [11].
- uv generates entries with rooster, then a maintainer edits them [46]. Its `release-prepare` workflow now runs Codex with a fixed prompt to rewrite the new changelog section and commits the result to the release PR [47].
- nushell does "an editing pass to add highlights, reorder sections, and tweak things" [42].

### Breaking changes and upgrade notes

- A "Breaking changes" section in each release: jj [48], uv [49], nushell through its `notes:breaking-changes` label [42].
- Ruff also keeps `BREAKING_CHANGES.md`, one section per breaking release. Each item says what changed and which setting restores the old behaviour [50].
- uv 0.13.0 opens with what users will see and what to do: dependencies may be rebuilt after upgrading, and `uv_build` upper bounds must be widened [49].
- Deprecation before removal: jj warns first and removes in `v<current> + 6`, six months at a monthly cadence. It keeps its repo format backward-compatible for 12 releases [39]. In jj 0.47.1 a deprecated option is migrated to its replacement automatically [48].
- Highlights first: jj adds "Release highlights" [40]; ripgrep opens each major release with a list of highlights [8].

## 3. Release automation tools

| Tool | Model | What it does | Latest | Maintainers | For a single-crate binary |
|---|---|---|---|---|---|
| cargo-release [51] [52] | Local CLI; a dry run unless `--execute` | Checks branch, clean tree and remote; bumps; replaces text; runs a pre-release hook; commits; `cargo publish`; tags; pushes | 1.1.7 (2026-10-21) | Ed Page (181 of 194) | Tags are signed by the user's git (`sign-tag`); the hook can run git-cliff; publishing can be turned off |
| release-plz [18] [16] | Release PR from a GitHub Action, or CLI (GitHub, Gitea, GitLab) | Bumps from Conventional Commits and cargo-semver-checks; writes the changelog with git-cliff; on merge, tags `v<version>` (or `<package>-v<version>` in workspaces), publishes, makes the forge release | 0.4.3 (2026-11-02) | Marco Ieni (171 of 193) | Reads the current version from the registry by default; `git_only = true` reads it from tags and skips `cargo publish` |
| release-please [33] [31] | Release PR from a GitHub Action | Conventional Commits to changelog, version, tag and GitHub release; "does not handle publication to package managers" | 17.11.2 (2026-08-24); action 5.0.0 (2026-04-22) | Google (googleapis); spread over several people | Has a Rust strategy; workspaces need manifest mode and the cargo-workspace plugin; recommends squash merges |
| knope [37] [53] [54] | CLI workflows, or the Knope Bot GitHub App | Change files and Conventional Commits; `PrepareRelease` updates versions and changelog; `Release` tags `v{version}` and makes the forge release; updates `Cargo.toml` and workspace versions | 0.24.0 (2026-11-13) | Dylan Anthony (32 of 41) | Same config works locally and in CI; the bot fails PRs that record no change |
| cargo-smart-release [35] | Local CLI | Releases crates in dependency order; writes changelog scaffolding from Conventional Commits for hand editing; `--dry-run-cargo-publish` | 0.22.0 (2026-11-01) | Sebastian Thiel (Byron), Eliah Kagan | Built for gitoxide's many crates; "works just as well for single-crate workspaces" |
| cargo-workspaces [55] | Local CLI, modelled on Lerna | Version, publish, list changed crates | 0.4.2 (2025-12-03); last commit 2026-01 | Pavan Kumar Sunkara (5 commits) | Workspace-oriented; little activity |
| cocogitto [34] | Local CLI | `cog bump`: hooks, changelog, version commit and tag; commit linting | 7.0.0 (2026-03-04); last commit 2026-04 | not counted | Language-neutral |
| dist [56] | Generates a tag-triggered CI workflow | Builds, installers, GitHub Release, package publishing (section 5) | 0.34.0 (2026-11-01) | Misty De Meo (63 of 115) | Does not bump versions; dist itself uses cargo-release for that [56] |
| Project scripts | Checklists and scripts | ripgrep's `cargo-up` [43]; Astral's `scripts/release.sh` with rooster [57]; nushell's `make_release` scripts [58]; GitButler's version computed in CI [12] | n/a | n/a | n/a |

Models:
- **Local.** cargo-release, cargo-smart-release, cocogitto, cargo-workspaces and the knope CLI make the release commit and tag on the maintainer's machine, so the maintainer's own key signs the tag.
- **Release PR.** release-plz, release-please and Knope Bot keep a PR open with the next version and changelog, and merging it releases. CI makes the tag. release-plz pushes tags through the GitHub API, which "doesn't support signed tags". If `tag.gpgSign` is set it pushes with the git CLI instead, which needs `persist-credentials: true` and a signing key in CI [59].
- **Manual dispatch.** uv and GitButler start a release from `workflow_dispatch`, with a dry-run input [60] [12].
- **Tag push.** dist, ripgrep, helix and nushell build when a version tag arrives [56] [61] [62] [63].

Release PR tools pay off in workspaces with many crates and many contributors, where nobody wants to work out version bumps by hand. release-plz compares against crates.io, so it suits libraries that are published there. For one maintainer who signs tags, a local tool keeps tag creation on the maintainer's machine **(u)**.

## 4. Version control and branches

### Trunk, release branches and backports

- trunkbaseddevelopment.com (2017–2020, older than the rest of this survey): "Releasing from a tag on the trunk is a decent optimization for many teams, if possible." A branch is cut from the tag only once a fix is needed. Fixes land on trunk first and are cherry-picked to the branch: "You should not fix bugs on the release branch in the expectation of cherry-picking them back to the trunk" [64].
- Most applications surveyed release from their default branch: ripgrep, jj, uv, starship, nushell and helix [61] [65] [60] [36] [63] [62].
- Backport branches appear where old versions still get fixes:
  - rustup cuts `release/X.Y` after each `X.Y.0` beta and backports PRs labelled `backport` [66];
  - tokio keeps branches such as `tokio-1.51.x` for its LTS lines, with "at least a year" of backported fixes [22] [67];
  - Rust and Cargo use the nightly, beta and stable train, with beta backports for regressions [11].
- Cargo warns that "backporting new functionality between minor versions" can break SemVer [5].
- Release PRs: jj writes one by hand [40]; uv's workflow opens a "Bump version to …" PR [46]; the bots in section 3 do the same automatically.

### Tags and signing

- Git: "Annotated tags are meant for release while lightweight tags are meant for private or temporary object labels." `git tag -s` signs with the backend set by `gpg.format`: OpenPGP, X.509 or SSH [68].
- GitHub verifies signed tags as well as commits. SSH signatures need Git 2.34 or later [69].
- gitsign signs commits and tags without long-lived keys, using an OIDC identity and Sigstore's Rekor log. GitHub does not show gitsign signatures as verified, and its online mode needs the network to sign [70].

Latest tags, read through GitHub's tag API [71]:

| Project | Tag | Kind | Signature | Who tags |
|---|---|---|---|---|
| ripgrep | `16.0.0` | annotated | GPG, verified | maintainer: "create a new signed tag" [43] |
| serde | `v1.0.229` | annotated | GPG, verified | maintainer |
| helix | `25.07.1` | annotated | SSH, verified | maintainer: `git tag -s` [9] |
| rustup | `1.29.3` | annotated | GPG, verified | maintainer after release; `-s` optional [66] |
| cargo | `0.101.0` | annotated | GPG; GitHub reports `no_user`, as the signer is no GitHub account | `rust-lang/promote-release` automation [11] |
| zellij | `v0.46.1` | annotated | unsigned | maintainer |
| jj | `v0.47.1` | lightweight | none | GitHub's "Draft a new release" form [40] |
| uv, ruff | `0.13.10`, `0.17.6` | lightweight | none | CI, `gh release create --target` [60] |
| tokio | `tokio-1.54.1` | lightweight | none | not documented |
| nushell | `0.117.0` | lightweight | none | maintainer: `git tag 0.xx.0` [58] |
| starship | `v1.27.0` | lightweight | none | release-please [36] |
| GitButler | `release/0.23.5` | lightweight | none | CI after smoke tests; an existing tag is deleted and recreated [12] |

### Protecting tags and releases

- GitHub replaced tag protection rules with rulesets and migrated the old rules on 2024-08-30 [72]. A ruleset can restrict who creates, updates or deletes matching tags, block force pushes and require status checks [73].
- Immutable releases became generally available on 2025-10-28 [74]:
  - once a release is published, its tag is locked to its commit and its assets cannot change;
  - a deleted immutable release's tag name cannot be reused;
  - publishing produces a release attestation;
  - GitHub's recommended order is draft, attach every asset, then publish [75].

### Stacked-branch tools

- **GitButler.** Each branch in a stack gets its own PR, which targets the nearest branch below it that has one. Stacks merge bottom-up, or through GitHub's native stacks, which merge "a higher pull request together with the pull requests below it" [76]. `but` 0.23.5 has no tag command, so tags are made with git (checked with `but --help`).
- **GitHub stacked PRs** became generally available on 2026-10-06 [77].
- **Graphite** provides stacked PRs and a merge queue. Cursor acquired it in December 2025, and Graphite says it will keep operating independently [78].
- **Jujutsu.** `jj tag set` (0.35.0, 2025-11-05) makes lightweight tags only [48]. "You can also create lightweight tags, but you cannot create annotated tags" [79]. A signed release tag therefore needs git.
- All three end with changes landed on the target branch, and release tools read only that branch and its tags. release-please recommends squash merges so that each PR becomes one commit [33]. A stack merged bottom-up keeps each branch's commits unless it is squashed **(u)**.

## 5. Building and publishing binaries

### dist (formerly cargo-dist)

- `dist init` generates `release.yml` [56]. The workflow:
  - waits for a version tag;
  - plans which apps to release;
  - builds binaries and installers on one machine per platform;
  - uploads them to a GitHub Release, with notes from the changelog;
  - publishes to package managers.
- Installers: shell (`curl | sh`), PowerShell, npm, Homebrew and MSI [80].
- Supply chain: GitHub attestations, cargo-auditable, a CycloneDX SBOM from cargo-cyclonedx, OmniBOR IDs and Windows code signing [81]. Release 0.33.0 added Azure Artifact Signing for x86_64 Windows [82]; the book's supply-chain page still lists macOS signing and Sigstore as planned [81].
- The npm installer downloads the binary after `npm install` and needs an `NPM_TOKEN` secret [83].
- Maintenance: a release every one to four months through 2025–2026, with 0.34.0 on 2026-11-01 [82]. Most of the past year's commits are Misty De Meo's.
- uv's and ruff's workflows both say "Originally generated by `cargo-dist`. This workflow is now maintained manually." uv still uses dist 0.32.0 to build archives, installers and hashes [60] [124] [84].

### Cross-compilation

- **cross** runs cargo inside a container per target. Its last release is v0.2.5 (2023-02-04), and the README says to install from git [85]. ripgrep pins it because "new releases of 'cross' have broken CI" [61].
- **cargo-zigbuild** uses zig as the linker. A suffix on the target, such as `aarch64-unknown-linux-gnu.2.17`, sets the oldest glibc to support. Latest is 0.24.1 (2026-11-04) [86].
- **Native runners.** jj builds each target on a runner of that platform: Linux x86_64 and aarch64 (musl), macOS, and Windows x86_64 and aarch64 [65]. dist now uses GitHub's native Windows ARM64 runners by default [82].
- **Static Linux binaries** are the usual Linux artifact. jj ships only musl builds for Linux [65]; ripgrep, uv and nushell ship both gnu and musl [61] [84] [63].

### GitHub Releases

- Draft first, publish after: ripgrep creates a draft and uploads assets to it [61]; nushell's workflow creates draft releases [63]; starship's release-please config sets `"draft": true` [87]. Immutable releases require this order [75].
- ripgrep uploads a `.sha256` file beside every asset [61].

### cargo-binstall

- It installs prebuilt binaries, guided by crates.io metadata. Its default URL patterns match GitHub, GitLab and Codeberg releases, and `[package.metadata.binstall]` overrides them. Without a match it falls back to cargo-quickinstall, then to `cargo install` [88].
- It reads metadata from crates.io: "We always pull the metadata from crates.io over HTTPS" [89].
- It verifies minisign signatures only, against a key the crate declares in `[package.metadata.binstall.signing]`. `--only-signed` refuses unsigned packages [90] [89].
- Latest is 1.28.0 (2026-11-21).

### Other channels

- **Homebrew.**
  - A tap is a repo named `homebrew-<name>`, installed with `brew install user/repo/formula` [91].
  - Homebrew prefers homebrew-core for eligible software, and "is not willing to remove software packaged in Homebrew/homebrew-core in favour of an upstream tap" [91].
  - ripgrep keeps a formula in its own repo [43]; helix updates the homebrew-core formula's hashes by hand [9]; starship bumps it with an action [36].
- **PyPI.** maturin's `bin` bindings package a Rust binary as a wheel [92]. uv and ruff ship this way, with PyPI trusted publishing [93].
- **Windows.** starship updates winget and Chocolatey packages [36].
- **Linux packages.** ripgrep builds a `.deb` with cargo-deb [61]; helix and GitButler build AppImages [62] [12].

### crates.io

- `cargo publish` packages the crate, uploads it and waits for the index; `--dry-run` "Perform[s] all checks without uploading" [94].
- `cargo package` always includes `Cargo.lock`, which `cargo install --locked` uses [95].
- `cargo package` also records the commit and a dirty flag in `.cargo_vcs_info.json`, though "the provenance of the package is not verified" [95].
- `cargo package` then rebuilds the crate from the extracted `.crate` file [95].
- `cargo publish --workspace` has been stable since Rust 1.90 (2025-09-18) [96].
- jj publishes from a fresh clone, because `cargo publish` "will archive ignored files if they match the patterns in `[include]`" [40].
- Trusted publishing:
  - GitHub Actions since July 2025 [97]; GitLab.com, but not self-hosted GitLab, since January 2026 [98];
  - owners can make it the only way to publish, disabling API tokens [98];
  - `pull_request_target` and `workflow_run` triggers are blocked from it [98];
  - the first release must be published by hand [97];
  - the workflow needs `id-token: write`, a `rust-lang/crates-io-auth-action@v1` step, and its token passed as `CARGO_REGISTRY_TOKEN`; a `release` environment is optional [97];
  - Rust Forge calls it "the recommended way to publish Rust Project crates" and requires an environment for them [99];
  - uv and starship use it [100] [36].
- crates.io in 2026:
  - a "Security" tab shows RustSec advisories [98];
  - usernames independent of GitHub (RFC 3946, accepted May 2026) are being implemented [101];
  - a version-to-version diff viewer is in the works [101].

### Nix

- nixpkgs `buildRustPackage` takes either `cargoHash`, a hash over the vendored sources, or `cargoLock.lockFile`. The manual suggests `cargoLock` inside a project, because `cargoHash` "requires that the hash is updated after every change to `Cargo.lock`" [102].
- `buildRustPackage` builds with cargo-auditable unless that package is marked broken (`auditable ? !cargo-auditable.meta.broken`) [103].
- crane builds workspace dependencies once and reuses them for the build, clippy, tests and docs, and it integrates cargo-audit, cargo-deny, cargo-nextest and cargo-llvm-cov [104]. Latest is 0.24.0 (2026-08-21).
- naersk is still maintained, with commits on 2026-11-24, and publishes no GitHub releases [105].
- crate2nix with `buildRustCrate` builds each crate as its own derivation [102].
- Toolchains come from rust-overlay or fenix [102].
- jj and GitButler ship flakes, and jj runs a Nix CI workflow [65] [12]. A package in nixpkgs is written and updated in nixpkgs, separately from any upstream flake **(u)**.

### Distribution packages

- Debian packages every crate separately, generating most packaging with debcargo from one `debcargo-conf` repository [106]. Vendoring is avoided, and exceptions are a question of Debian-wide policy rather than the Rust team's (u: from search summaries of a September 2025 debian-rust thread, which returned 503).
- Fedora also packages crates individually, and treats a build from a `cargo vendor` tarball as "a last resort" (u: from search summaries; the guidelines page refused automated access). A FOSDEM 2026 talk gives the reasons: "Security issues in library code are patched once", and "Audits can happen once per crate / version instead of once per vendored copy" [107].
- Alpine, NixOS, openSUSE, Void, Chimera and Wolfi build their Rust packages with cargo-auditable [108].

## 6. Supply chain

| Measure | What it gives | State | Used by |
|---|---|---|---|
| crates.io trusted publishing | Publishing without a long-lived token | GitHub (2025-07), GitLab.com (2026-01), optional trusted-publishing-only mode [97] [98] | uv, starship |
| GitHub artifact attestations | Signed provenance linking each artifact to its workflow, repo, commit and trigger. SLSA Build L2; L3 when built in a shared reusable workflow. Public repos use Sigstore's public instance and its transparency log. Verify with `gh attestation verify` [109] | Generally available | ripgrep [61], uv [60], helix [62], nushell [63], dist [81] |
| Immutable releases | Locked tag and assets, plus a release attestation [75] | Generally available since 2025-10-28 [74] | n/a |
| Detached signatures | minisign; Sigstore `cosign sign-blob`, which writes a bundle with signature, certificate and log proof [110] | Mature | cargo-binstall [90]; GitButler, for its updater [12] |
| Crate signing on crates.io | None. RFC 3403 (Sigstore for crates.io) was closed without merging [111] | Not available (u: absence inferred from the 2025–2026 crates.io updates) | n/a |
| cargo-auditable | Dependency list embedded in the binary, under 4 kB, read by `cargo audit bin`, trivy, grype and syft [108] | 0.7.8 (2026-11-25) | Distributions above; dist |
| cargo-audit | RustSec advisories against `Cargo.lock` or a binary; `cargo audit fix` [112] | rustsec 0.34.1 (2026-11-10) | n/a |
| cargo-deny | Checks licenses, banned or duplicate crates, advisories and sources [113] | 0.22.1 (2026-11-24) | tokio runs it in its audit workflow [123]; GitButler and starship have a `deny.toml` |
| cargo-vet | Records audits by trusted entities; shares audits between projects; exemptions shrink over time [114] | 0.10.4 (2026-11-18), the first release since 0.10.0 (2024-10) | n/a |
| SBOM | cargo-cyclonedx [115]; cargo's unstable `-Zsbom` precursor files (RFC 3553) [116]; GitHub SBOM attestations [109] | cargo-cyclonedx 0.5.10 (2026-11-10); `-Zsbom` nightly only | dist [81] |
| Reproducible builds | Others can rebuild and compare | See below | n/a |
| CI hardening | zizmor, "a static analysis tool for your CI/CD" [117]; actions pinned by commit SHA; `permissions: {}` by default; approval gates | In use | uv, GitButler, starship, jj and dist run zizmor or pin actions [60] [12] [36] [65] [56] |

- SLSA's current spec is v1.2. Build L1 generates provenance, L2 adds a hosted platform that signs it, and L3 keeps signing secrets away from user build steps [118].
- uv's release needs approval from a second team member through a `release-gate` environment; "Dry-runs also require approval because they use the real signing keys" [60].
- Reproducible builds:
  - "Programs written in Rust are often already reproducible by default" when the toolchain matches and build paths are normalized [119];
  - builds should use `--locked` [119], and any embedded time should come from `SOURCE_DATE_EPOCH` [120];
  - cargo's `trim-paths` profile option, which removes local paths from output, is marked "stabilized in Rust 1.101" on cargo's master branch [116]. Rust 1.101 is not yet stable [1];
  - Google's OSS Rebuild, announced 2025-07-21, rebuilds crates.io packages to check them [121];
  - Nix builds are hermetic, which addresses the same goal from the build side **(u)**.
- Libraries publish source only, so trusted publishing, cargo-deny and cargo-vet cover most of what they can do. Attestations, auditable binaries and signatures apply to built artifacts **(u)**.

## 7. CI around releases

| Project | Before or during a release |
|---|---|
| ripgrep | `cargo update` and `cargo outdated` reviewed; `cargo package` must succeed. The release commit is pushed first, and the tag only once CI on master passes, because pushing both at once "seems to result in GitHub Actions not seeing the tag push" [43]. |
| tokio | cargo-semver-checks, minimal-versions, MSRV and cargo-hack feature jobs [17]. |
| serde | Builds on old toolchains and with `-Z minimal-versions` [24]. |
| nushell | cargo-hack feature powerset and per-crate builds before tagging [58]; `check-msrv.nu`, a pre-release checkup workflow and nightly builds in a separate `nushell/nightly` repo [63]. |
| uv | Release binaries are built and tested on the release PR [46]. The release workflow refuses a version that already has a GitHub release, and a `dry-run` input builds without publishing [60]. |
| GitButler | The full Tauri test suite runs before anything is built; a version-compatibility smoke test runs before tagging; a release fails without a Windows build; a `dry_run` input; a nightly every day at 01:00 UTC [12]. |
| jj | The release workflow runs when a GitHub release is published, and uploads binaries to it [65]. |
| Tools | cargo-release runs as a dry run by default [51]. cargo-smart-release has `--dry-run-cargo-publish` [35]. release-plz runs semver checks on the release PR [18]. |

Recurring checks:
- tests, clippy and rustfmt on the release commit;
- `cargo package` or `cargo publish --dry-run`;
- semver checks, for libraries;
- an MSRV build and feature combinations;
- building every release target before the tag (on the release PR, or nightly), so the tag-triggered build does not fail;
- dependency audits;
- linting the workflows themselves.

When a build fails after tagging, ripgrep deletes the tag, fixes, re-tags and deletes the release [43]. GitButler's CI deletes and recreates its tag [12]. With immutable releases this works only while the release is still a draft, because publishing locks the tag [75].

## 8. Case studies

| Project | Versioning | Branches | Tooling | Channels | Signing and provenance | Cadence |
|---|---|---|---|---|---|---|
| ripgrep | SemVer; majors used freely (15.0.0 2025-10, 16.0.0 2026-11) | master | Checklist, `cargo-up` script, tag-push workflow | GitHub Releases (16 targets), `.deb`, Homebrew formula in repo, crates.io by hand | GPG-signed tag, build provenance, `.sha256` per asset | Irregular; 15.1.0 2025-10-22, 15.2.0 2026-07-15, 16.0.0 2026-11-22 |
| uv / ruff | 0.x, minor = breaking; internal crates 0.0.x | main; release PR from a `release/<version>` branch | `scripts/release.sh` with rooster; Codex rewrites the changelog; `workflow_dispatch` release behind an approval gate; dist builds | GitHub Releases, shell and PowerShell installers, PyPI, crates.io, Docker | macOS and Windows code signing, build provenance, trusted publishing on PyPI and crates.io; tags unsigned, made by CI | Weekly: uv 0.13.7 to 0.13.10 between 2026-11-03 and 2026-11-24; ruff 0.17.3 to 0.17.6 between 2026-10-27 and 2026-11-19 |
| jj | 0.x, minor = breaking; six-release deprecations | main | Hand-written release PR; `changelog/` notes compiled by script; tag and release made in GitHub's UI | GitHub Releases, crates.io by hand (`cargo publish --workspace` from a fresh clone) | Lightweight, unsigned tags | Monthly ("we currently release monthly") |
| GitButler | SemVer, computed in CI | master; tags `release/x.y.z`, `nightly/x.y.z` | `workflow_dispatch` (channel, bump, dry run) and a daily cron | Own S3 bucket and release API, Tauri updater, AppImage, MSI, standalone `but` for Linux x64 and arm64 | minisign signatures for the updater and `but`; Apple signing and notarization; Windows EV signing; AppImage GPG key; tags made by CI | Nightly daily; releases 0.23.2 to 0.23.5 between 2026-11-02 and 2026-11-20 |
| cargo | 0.x tied to Rust | master, synced into rust-lang/rust weekly; beta and stable | Promote-release automation tags; a workflow runs `publish.py`, which publishes crates not yet published | Ships with Rust; crates.io | Annotated, GPG-signed tags made by the automation | Six weeks |
| rustup | SemVer, minor each release | main, `release/X.Y` backports, `stable` force-pushed to the release commit | Checklist; the release team runs `ci/sync-dist.py` | `static.rust-lang.org`; a beta channel through `dev-static` and `rustup self update` | `git tag -as` after release (signing optional) | Irregular; 1.28.0 2025-03-04, 1.29.0 2026-03-12, 1.29.3 2026-11-03 |
| tokio | 1.x SemVer; LTS minors | master; `tokio-1.NN.x` branches | Hand-written "chore: prepare Tokio vX" PRs | crates.io | Lightweight tags | About one minor a month |
| serde | 1.0.x, 229 patches | master | By hand | crates.io; one-line GitHub release notes | GPG-signed tags | As needed; 1.0.228 2025-09-27, 1.0.229 2026-07-18 |
| helix | CalVer | master | Checklist; signed tag push triggers the build | GitHub Releases, AppImage, homebrew-core | SSH-signed tag, build provenance | Twice a year in 2025; none since 25.07.1 (2025-07-18) |
| nushell | 0.x | main | `nu_scripts/make_release` checklist; dependencies (reedline, nu-ansi-term) released first; tag push triggers the build | GitHub Releases, MSI, winget, crates.io by hand, nightly repo | Build provenance, sha256 files; lightweight tags | About every six weeks in 2026 (0.111.0 2026-03-01 to 0.117.0 2026-11-10) |
| starship | SemVer 1.x | main | release-please on push to main | GitHub Releases, crates.io, Homebrew, winget, Chocolatey, notarized macOS pkg | SignPath Windows signing, Apple notarization, trusted publishing; lightweight tags | Irregular; 1.25.0 2026-04-18, 1.26.0 2026-06-28, 1.27.0 2026-10-17 |

Notes per project:
- **ripgrep** [43] [61] [8]. After updating the library crates in dependency order, the maintainer sets the version, makes "a new signed tag", runs `cargo package`, pushes the commit, waits for CI, pushes the tag, pastes the changelog into the draft release, runs `cargo publish` and updates the Homebrew formula's hashes. The workflow is triggered by an `x.y.z` tag, creates a draft with `--verify-tag`, builds with a pinned cross, attests each archive with `actions/attest-build-provenance` and builds the `.deb`.
- **uv and ruff** [6] [7] [46] [47] [57] [60] [84] [100] [93]. `release.sh` runs rooster, bumps the crates, updates lockfiles and commits on `release/<version>`, and CI opens the PR. After the merge, a maintainer dispatches the release workflow. The workflow waits for the second approval, plans with dist, builds, signs macOS and Windows binaries, attests, publishes to PyPI, crates.io and Docker, then creates the GitHub release and its tag.
- **jj** [39] [40] [65] [48]. A maintainer opens the release PR (compiled changelog, version bump), then makes the tag and release in GitHub's "Draft a new release" form, which triggers the binary build. Crates are published by hand from a fresh clone, and the release is announced on Discord.
- **GitButler** [12]. One workflow builds desktop packages and the `but` CLI for each channel, signs and notarizes them, uploads to S3, tells its release API, runs a compatibility smoke test and then tags. Nightlies come from a daily cron.
- **cargo** [11]. Changes reach rust-lang/rust through a weekly submodule update and ride the train to stable six to twelve weeks later. The changelog is written by hand from the user's point of view.
- **rustup** [66] [122]. Each `X.Y.0` goes out as a beta first, through a separate update root. `stable` is hard-reset to the release commit and force-pushed, the release team publishes, and the maintainer then tags. Version strings come from `git-testament`, so an untagged build shows commits since the last tag.
- **tokio** [22] [10] [17] [44]. LTS minors get backported fixes for at least a year; the current LTS lines are 1.51.x (to March 2027) and 1.53.x (to September 2027). The README recommends a tilde requirement to pin an LTS minor.
- **serde** [45] [23] [24]. The repo has only a CI workflow. Releases are made by hand, with signed tags and one-line release notes.
- **helix** [9] [62]. The release PR updates the version, the changelog and the AppStream metadata. A maintainer pushes `git tag -s`. CI builds binaries and AppImages and attests them. The changelog is curated by hand from GitHub's compare view.
- **nushell** [58] [42] [63]. Dependencies are released before nushell itself. `bump-version.nu` bumps every crate. The maintainer runs cargo-hack checks, then pushes the tag, which builds a draft release with attestations and sha256 files. Release notes for the blog are compiled from PR sections and labels, then edited.
- **starship** [36] [87]. release-please runs on every push to main. When a release is cut, the same workflow builds 12 targets, signs and notarizes them, publishes to crates.io through trusted publishing, and updates Homebrew, winget and Chocolatey.

## Findings

- Applications version their CLI and file formats, not a Rust API. Cargo's 0.x rule gives 0.x tools two levels to work with. The large 0.x tools (uv, ruff, jj) publish written policies that say what counts as breaking and how long deprecations last.
- Changelog entries are captured when the change is made, as commit messages, fragment files or PR sections, and a person edits them at release time. No large project publishes a raw commit log. uv now also hands that editing pass to an AI agent in CI, followed by human review on the release PR.
- Breaking changes get their own section in the notes. The best notes also say what the user must do: which setting to change, which bound to widen, and what happens automatically.
- Two release models dominate. In the first, a maintainer pushes a tag and CI builds from it (ripgrep, helix, nushell, rustup). In the second, CI does everything, from a release PR or a manual dispatch (uv, GitButler, starship). Every maintainer-signed tag seen in this survey comes from the first model. The CI-made tags seen are lightweight and unsigned, except cargo's, which the Rust release automation signs with its own key. release-plz signs only if CI is given a key.
- Trusted publishing is replacing API tokens wherever crates are published from CI (uv, starship, Rust project crates). Projects that publish by hand from a maintainer's machine (jj, ripgrep, nushell, serde) still need a token there **(u)**.
- Build provenance attestations are now common among binary projects (ripgrep, uv, helix, nushell, and dist by default). Checksums are almost universal. Detached signatures appear mainly where a client verifies them: GitButler's updater, and cargo-binstall.
- dist is the usual starting point for a release workflow. The largest adopter, uv, has taken over its generated workflow and keeps dist only for builds.
- Native runners for each OS and architecture are replacing containerized cross-compilation. cross has had no release since 2023; cargo-zigbuild is maintained and handles glibc versions.
- Release PR tools assume CI makes the tag and a forge merge triggers the release. Local tools (cargo-release, cargo-smart-release, cocogitto) keep the commit and tag on the maintainer's machine, under the maintainer's git configuration.
- Stacked-branch tools sit upstream of the release. GitButler, Graphite and GitHub's native stacks land changes on trunk, and releases are cut from trunk. Neither jj nor GitButler can make an annotated or signed tag, so release tags come from git.
- Libraries add cargo-semver-checks, minimal-versions builds, a stated MSRV policy and sometimes LTS branches (tokio). Applications add installers, code signing, attestations and package-manager channels. Large teams add approval gates (uv), release-team automation (cargo, rustup) and release PR bots.
- Distributions rebuild from source with the lockfile, often package each crate separately, and audit binaries through cargo-auditable. What they need from upstream is a clean source release that builds offline **(u)**.

## Uncertain

- cargo-semver-checks' release page shows no year; 2026 for v0.51.0 is inferred from the sequence.
- Debian's vendoring stance and Fedora's "last resort" wording come from search summaries: the debian-rust archive returned 503, and the Fedora guidelines page refused automated access.
- That crates.io has no crate signing is inferred from its 2025–2026 development updates, which do not mention it.
- dist's supply-chain page still lists macOS signing as planned, while its changelog has added Windows signing since. The page may be out of date.
- Graphite's continued independence is its own statement from December 2025.
- How tokio and zellij make their release tags is not documented in their repos.

## Sources

1. https://github.com/rust-lang/rust/releases
2. https://semver.org/
3. https://doc.rust-lang.org/cargo/reference/semver.html
4. https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html
5. https://doc.rust-lang.org/cargo/reference/rust-version.html
6. https://github.com/astral-sh/uv/blob/main/docs/reference/policies/versioning.md
7. https://github.com/astral-sh/ruff/blob/main/docs/versioning.md
8. https://github.com/BurntSushi/ripgrep/blob/master/CHANGELOG.md
9. https://github.com/helix-editor/helix/blob/master/docs/releases.md
10. https://github.com/tokio-rs/tokio/blob/master/CONTRIBUTING.md
11. https://doc.crates.io/contrib/process/release.html
12. https://github.com/gitbutlerapp/gitbutler/blob/master/.github/workflows/publish.yaml
13. https://github.com/obi1kenobi/cargo-semver-checks
14. https://goals.rust-lang.org/2026/cargo-semver-checks.html
15. https://github.com/obi1kenobi/cargo-semver-checks/releases
16. https://release-plz.dev/docs/config
17. https://github.com/tokio-rs/tokio/blob/master/.github/workflows/ci.yml
18. https://github.com/release-plz/release-plz/blob/main/README.md
19. https://blog.rust-lang.org/2025/01/09/Rust-1.84.0/
20. https://github.com/astral-sh/uv/blob/main/docs/reference/policies/rust.md
21. https://github.com/nushell/nushell/blob/main/rust-toolchain.toml
22. https://github.com/tokio-rs/tokio/blob/master/README.md
23. https://github.com/serde-rs/serde/blob/master/serde/Cargo.toml
24. https://github.com/serde-rs/serde/blob/master/.github/workflows/ci.yml
25. https://github.com/foresterre/cargo-msrv/releases
26. https://github.com/taiki-e/cargo-hack
27. https://www.conventionalcommits.org/en/v1.0.0/
28. Releases pages: https://github.com/astral-sh/uv/releases, https://github.com/astral-sh/ruff/releases, https://github.com/jj-vcs/jj/releases, https://github.com/nushell/nushell/releases, https://github.com/zellij-org/zellij/releases, https://github.com/tokio-rs/tokio/releases, https://github.com/serde-rs/serde/releases
29. https://github.com/jj-vcs/jj/blob/main/README.md
30. https://keepachangelog.com/en/1.1.0/
31. https://github.com/googleapis/release-please/blob/main/docs/manifest-releaser.md
32. https://github.com/orhun/git-cliff/releases
33. https://github.com/googleapis/release-please
34. https://github.com/cocogitto/cocogitto
35. https://github.com/GitoxideLabs/cargo-smart-release
36. https://github.com/starship/starship/blob/main/.github/workflows/release.yml
37. https://knope.tech/reference/concepts/change/
38. https://github.com/changesets/changesets
39. https://github.com/jj-vcs/jj/blob/main/docs/contributing.md
40. https://github.com/jj-vcs/jj/blob/main/docs/releasing.md
41. https://github.com/zanieb/rooster
42. https://github.com/nushell/nushell/blob/main/devdocs/release_notes_generation.md
43. https://github.com/BurntSushi/ripgrep/blob/master/RELEASE-CHECKLIST.md
44. https://github.com/tokio-rs/tokio/blob/master/tokio/CHANGELOG.md
45. https://github.com/serde-rs/serde/releases/tag/v1.0.229
46. https://github.com/astral-sh/uv/blob/main/CONTRIBUTING.md
47. https://github.com/astral-sh/uv/blob/main/.github/workflows/release-prepare.yml
48. https://github.com/jj-vcs/jj/blob/main/CHANGELOG.md
49. https://github.com/astral-sh/uv/blob/main/CHANGELOG.md
50. https://github.com/astral-sh/ruff/blob/main/BREAKING_CHANGES.md
51. https://github.com/crate-ci/cargo-release
52. https://github.com/crate-ci/cargo-release/blob/master/docs/reference.md
53. https://github.com/knope-dev/knope/blob/main/docs/src/content/docs/reference/Config%20File/Steps/release.md
54. https://github.com/knope-dev/knope/blob/main/docs/src/content/docs/reference/Knope%20Bot%20(GitHub%20App)/features.md
55. https://github.com/pksunkara/cargo-workspaces
56. https://github.com/axodotdev/cargo-dist/blob/main/README.md
57. https://github.com/astral-sh/uv/blob/main/scripts/release.sh
58. https://github.com/nushell/nu_scripts/blob/main/make_release/Readme.md
59. https://github.com/release-plz/release-plz/blob/main/website/docs/github/persist-credentials.md
60. https://github.com/astral-sh/uv/blob/main/.github/workflows/release.yml
61. https://github.com/BurntSushi/ripgrep/blob/master/.github/workflows/release.yml
62. https://github.com/helix-editor/helix/blob/master/.github/workflows/release.yml
63. https://github.com/nushell/nushell/tree/main/.github/workflows (release.yml, nightly-build.yml, check-msrv.nu, pre-release-checkup.yml)
64. https://trunkbaseddevelopment.com/branch-for-release/
65. https://github.com/jj-vcs/jj/blob/main/.github/workflows/release.yml (and the sibling nix.yml, zizmor.yml)
66. https://github.com/rust-lang/rustup/blob/main/doc/dev-guide/src/release-process.md
67. https://github.com/tokio-rs/tokio/tree/tokio-1.51.x
68. https://git-scm.com/docs/git-tag
69. https://docs.github.com/en/authentication/managing-commit-signature-verification/about-commit-signature-verification
70. https://github.com/sigstore/gitsign
71. https://docs.github.com/en/rest/git/tags (queried for each project's latest release tag)
72. https://github.blog/changelog/2024-05-29-sunset-notice-tag-protections
73. https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-rulesets/available-rules-for-rulesets
74. https://github.blog/changelog/2025-10-28-immutable-releases-are-now-generally-available/
75. https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases
76. https://docs.gitbutler.com/features/branch-management/stacked-branches
77. https://github.blog/changelog/2026-10-06-stacked-pull-requests-generally-available
78. https://graphite.com/blog/graphite-joins-cursor ; https://siliconangle.com/2025/12/19/cursor-acquires-ai-code-review-startup-graphite/
79. https://github.com/jj-vcs/jj/blob/main/docs/git-compatibility.md
80. https://axodotdev.github.io/cargo-dist/book/installers/index.html
81. https://axodotdev.github.io/cargo-dist/book/supplychain-security/index.html
82. https://github.com/axodotdev/cargo-dist/blob/main/CHANGELOG.md
83. https://axodotdev.github.io/cargo-dist/book/installers/npm.html
84. https://github.com/astral-sh/uv/blob/main/dist-workspace.toml
85. https://github.com/cross-rs/cross
86. https://github.com/rust-cross/cargo-zigbuild
87. https://github.com/starship/starship/blob/main/release-please-config.json
88. https://github.com/cargo-bins/cargo-binstall/blob/main/SUPPORT.md
89. https://github.com/cargo-bins/cargo-binstall/blob/main/README.md
90. https://github.com/cargo-bins/cargo-binstall/blob/main/SIGNING.md
91. https://docs.brew.sh/How-to-Create-and-Maintain-a-Tap
92. https://www.maturin.rs/bindings.html
93. https://github.com/astral-sh/uv/blob/main/.github/workflows/publish-pypi.yml
94. https://doc.rust-lang.org/cargo/commands/cargo-publish.html
95. https://doc.rust-lang.org/cargo/commands/cargo-package.html
96. https://blog.rust-lang.org/2025/09/18/Rust-1.90.0/
97. https://blog.rust-lang.org/2025/07/11/crates-io-development-update-2025-07/
98. https://blog.rust-lang.org/2026/01/21/crates-io-development-update
99. https://forge.rust-lang.org/infra/docs/trusted-publishing.html
100. https://github.com/astral-sh/uv/blob/main/.github/workflows/publish-crates.yml
101. https://blog.rust-lang.org/2026/07/13/crates-io-development-update
102. https://github.com/NixOS/nixpkgs/blob/master/doc/languages-frameworks/rust.section.md
103. https://github.com/NixOS/nixpkgs/blob/master/pkgs/build-support/rust/build-rust-package/default.nix
104. https://crane.dev/
105. https://github.com/nix-community/naersk
106. https://wiki.debian.org/Teams/RustPackaging
107. https://archive.fosdem.org/2026/schedule/event/HZFHZV-distributing-rust-in-rpms-for-fun-and-profit/
108. https://github.com/rust-secure-code/cargo-auditable
109. https://docs.github.com/en/actions/concepts/security/artifact-attestations
110. https://docs.sigstore.dev/cosign/signing/signing_with_blobs/
111. https://github.com/rust-lang/rfcs/pull/3403
112. https://github.com/rustsec/rustsec/tree/main/cargo-audit
113. https://github.com/EmbarkStudios/cargo-deny
114. https://mozilla.github.io/cargo-vet/
115. https://github.com/CycloneDX/cyclonedx-rust-cargo
116. https://github.com/rust-lang/cargo/blob/master/doc/book/src/reference/unstable.md (sections `sbom`, `trim-paths`, `package-workspace`)
117. https://docs.zizmor.sh/
118. https://slsa.dev/spec/v1.1/levels
119. https://reproducible-builds.org/docs/rust/
120. https://reproducible-builds.org/docs/source-date-epoch/
121. https://blog.google/security/introducing-oss-rebuild-open-source/
122. https://github.com/rust-lang/rustup/blob/main/doc/dev-guide/src/version-numbers.md
123. https://github.com/tokio-rs/tokio/blob/master/.github/workflows/audit.yml
124. https://github.com/astral-sh/ruff/blob/main/.github/workflows/release.yml
