# Akasha Gate

Akasha Gate is the only way from an assistant to the outside, within limits
the person sets.

## How it is built

- **Test first.** Red → green → refactor. Write the failing test before the
  code that makes it pass.
- **Each layer holds one thing.** Put a fact in the one layer that owns it,
  and nowhere else.

  | Layer | Holds |
  | --- | --- |
  | `docs/concept.md` | what this is and for whom |
  | `docs/adr/` | one decision and why it was made |
  | `docs/spec/` | the behaviour users and other components can rely on |
  | Tests | the details that pin the behaviour down: rules, boundaries, tables |
  | Code | how it is done |
  | Commits | why a change was made |
  | Comments | why it is not done another way |

  Before writing, fixing or reviewing a record, read `docs/adr/README.md`;
  before writing, fixing or reviewing a spec, read `docs/spec/README.md`.
  Follow their writing order.
- **Dependencies are current.** Before adding or bumping one, look up its
  latest release in the registry. Do not copy a version from memory or from
  another repository.
- **Errors and logs never carry a person's text or a key.** Not a message, a
  reason or a field that was sent. Say which field is wrong, not what it
  held.
- **The centre knows no service.** What is particular to Slack stays in
  `src/slack`, what is particular to GitHub in `src/github`, and so for every
  service. The tests run the centre with a made-up service.
- **A state is kept before the world changes.** Write down that something is
  about to be sent, then send it. A change of this order needs a test that
  stops Gate in between; `tests/crash.rs` holds them.
- **What was not tried against a service says so.** For Slack it stays in
  `src/slack/mark.rs` and `may_be_a_program` in `src/slack/words.rs`. The
  others were built from their documentation alone; the head of each module
  names what that leaves open.

## Never in a test

- A real account, token or workspace. The stand-ins are in
  `tests/support/`.
- The person's keychain. Tests carry a key of their own. The real keychain
  is tried with `tests/keychain.sh`, in a virtual machine.
- The default directory. Point `AKASHA_DIR` at a temporary one whenever you run
  the command.

Use invented examples only.

## Quality gate

Run `just ci` before reporting a change as done. CI runs the same recipe.
A sandbox that forbids Unix sockets fails the tests that open them; run them in
a virtual machine then. CI does not run on macOS, so a change to the sockets
or the keychain is tried there by hand.

## Layout

| Path | What lives there |
| --- | --- |
| `docs/` | concept, ADRs and specs |
| `src/gate.rs`, `src/gate/` | the centre: accounts, requests, decisions, rules, arrivals, erasing, and what Gate says itself |
| `src/slack.rs`, `src/slack/` | everything about Slack, with the app's definition |
| `src/github.rs`, `src/github/` | everything about GitHub |
| `src/clickup.rs`, `src/clickup/` | everything about ClickUp |
| `src/slite.rs`, `src/slite/` | everything about Slite |
| `src/rest.rs`, `src/polling.rs` | calling a service over HTTP, and asking it again and again what is new |
| `src/service.rs` | what the centre expects of a service |
| `src/` | the other parts: entrances, record, vault, keys, the command |
| `tests/` | behaviour tests, with the stand-ins in `tests/support/` |
| `skills/` | the agent skill the command installs |
| `scripts/` | the version stamp the release runs and `just ci` checks |
| `.github/` | CI workflows |

## Language

- README, docs and commit messages: English
- Code comments, log and error messages: English

## Commits

Scoped Commits:

```
<scope>: <description>

<why this change is needed>
```

- The scope names where the change is, from the table below. Several scopes
  are joined with `, `; a change across the whole tree uses `treewide`.
- The description starts in lower case, has no trailing period, and stays
  within 72 characters.
- The body explains why. The code shows how; the tests show what.
- A release commit is `release: vX.Y.Z`.
- A breaking change says so in the body and carries a `BREAKING CHANGE:`
  trailer.

| Scope | Covers |
| --- | --- |
| `adr` | `docs/adr/` |
| `spec` | `docs/spec/` |
| `docs` | README, concept and writing conventions |
| `gate` | the centre, its entrances, record and vault |
| `slack` | `src/slack.rs`, `src/slack/` |
| `github` | `src/github.rs`, `src/github/` |
| `clickup` | `src/clickup.rs`, `src/clickup/` |
| `slite` | `src/slite.rs`, `src/slite/` |
| `command` | `src/main.rs`, `src/install.rs`, `src/text.rs` |
| `skills` | `skills/` |
| `build` | `Cargo.toml`, `flake.nix`, `justfile`, toolchain, `scripts/` |
| `ci` | `.github/workflows/` |

Tests go with what they test. Add a row when a new area appears.
