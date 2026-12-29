# Never repeat an action whose outcome is unknown

Status: Proposed. Amended by
20261230-let-the-hooks-decide-whether-to-do-again-what-may-have-been-done.md.

## Context

A connection can break after a message was sent and before the answer came.
Gate can also be stopped at that moment. Slack offers nothing that would
make a second try harmless.

## Decision

Gate records that it is about to act before it acts. When it does not learn
how that ended, it looks for the result at the service. If it finds none, the
request stays unknown and the person is told. It never acts a second time on
its own: the same request made anew needs the person's yes, whatever the rules
allow.

## Alternatives considered

- Try again until an answer comes. People get the same message twice, which
  nothing takes back.
- Call it a failure. The assistant would ask again, with the same result.

## Consequences

- Now and then something was not sent and the person has to say so again.
- Gate's own notices may appear twice, since they do no harm.
