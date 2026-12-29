# Let the entrance decide who asks

Status: Superseded by
20261229-let-each-caller-prove-who-it-is-at-one-entrance.md.

## Context

The person, Akasha and each run of the assistant may do different things.
All of them run as the same user on the same machine.

## Decision

Each has an entrance of its own, and each run one that closes when the run
ends. What a caller may do follows from the entrance alone. Nothing the
caller says about itself counts. Only Akasha's entrance can give the model's
verdict, and no run's can judge, answer, or see the words another run rests
on.

## Alternatives considered

- A token for each caller. It has to be kept from the assistant as well as
  the entrance has to be, and unlike an entrance it can be copied into a
  text.
- Ask the system for the calling process. It tells the user and the process
  number, both of which say nothing about the role.
- An entrance for each part of Akasha. The parts are one program, so whoever
  holds one of the entrances holds all of them.

## Consequences

- A confinement opens exactly one entrance to a run.
- Whoever reaches an entrance has its rights.
