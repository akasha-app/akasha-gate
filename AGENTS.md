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
  `crates/connector-slack`, what is particular to GitHub in
  `crates/connector-github`, and so for every service. The tests run the
  centre with a made-up service.
- **A crate depends on another only as listed here.** `core` on `connector`
  and `vault`; `vault` on `connector`; `connector-slack` and
  `connector-mcp` on `connector`; `connector-github` and
  `connector-described` on `connector` and `connector-mcp`; `web` on `core` and `connector`; the package `akasha-gate` on
  all of them. `core`, `vault`, `connector`, `connector-mcp` and `web` know no
  service, and `core` reads neither
  the environment nor a default directory. A program that runs Gate within
  itself depends on the package `akasha-gate` alone. What only tests exchange,
  such as the clock, stays in `core` and out of that package. What such a program
  needs for its own tests is in `src/testing.rs`, behind the feature `testing`.
- **Gate judges nothing.** What may happen is decided by hooks. A connector
  tells what it knows of a call, and says what it does not know; it knows
  nothing of hooks.
- **A state is kept before the world changes.** Write down that something is
  about to be sent, then send it. A change of this order needs a test that
  stops Gate in between; `tests/crash.rs` holds them.
- **What was not tried against a service says so.** For Slack it stays in
  `crates/connector-slack/src/mark.rs` and `may_be_a_program` in
  `crates/connector-slack/src/words.rs`. For GitHub the
  head of `crates/connector-github/src/lib.rs` names what was seen there and
  what was only read, and `docs/try-github.md` is how a person tries it. For a described service it is
  the head of `crates/connector-described/src/lib.rs`.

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
| `crates/core/` | the centre: accounts, calls, hooks, events, runs, the AIs let in, erasing, the ledger, and the socket it listens on |
| `crates/vault/` | the vault, where its master key comes from, and Gate's folder on the disk |
| `crates/connector/` | what the centre expects of a service, and what connectors share: errors, calling a service over HTTP, and asking it again and again what is new |
| `crates/connector-slack/` | everything about Slack, with the app's definition |
| `crates/connector-mcp/` | calling the tools of a service through its own MCP server |
| `crates/connector-github/` | everything about GitHub, with what its tools mean |
| `crates/connector-described/` | services said by a description and not by code, with the descriptions that come with Gate |
| `crates/web/` | Gate's paths in the site of the program that runs it: `/mcp`, letting AIs in, and the form for keys |
| `src/` | the package `akasha-gate`: the library for a program that runs Gate within itself, the command, and finding Gate's folder |
| `examples/` | the program a person tries GitHub with |
| `tests/` | behaviour tests, with the stand-ins in `tests/support/` |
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
| `gate` | `src/`: the library and the command; `examples/` |
| `core` | `crates/core/` |
| `vault` | `crates/vault/` |
| `connector` | `crates/connector/` |
| `slack` | `crates/connector-slack/` |
| `mcp` | `crates/connector-mcp/` |
| `github` | `crates/connector-github/` |
| `described` | `crates/connector-described/` |
| `web` | `crates/web/` |
| `build` | every `Cargo.toml`, `flake.nix`, `justfile`, toolchain, `scripts/` |
| `ci` | `.github/workflows/` |

Tests go with what they test. Add a row when a new area appears.
