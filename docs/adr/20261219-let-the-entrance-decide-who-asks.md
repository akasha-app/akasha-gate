# Let the entrance decide who asks

Status: Proposed

## Context

The person, the program that starts runs, the one that watches for news and
each run of the assistant may do different things. All of them run as the
same user on the same machine.

## Decision

Each has an entrance of its own, and each run one that closes when the run
ends. What a caller may do follows from the entrance alone. Nothing the
caller says about itself counts.

## Alternatives considered

- A token for each caller. It has to be kept from the assistant as well as
  the entrance has to be, and unlike an entrance it can be copied into a
  text.
- Ask the system for the calling process. It tells the user and the process
  number, both of which say nothing about the role.

## Consequences

- A confinement opens exactly one entrance to a run.
- Whoever reaches an entrance has its rights.
