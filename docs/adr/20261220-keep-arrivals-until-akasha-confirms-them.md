# Keep arrivals until Akasha confirms them

Status: Superseded by
20261229-keep-what-arrives-until-each-receiver-confirms-it.md.

## Context

A message passes through several hands before somebody works on it: the
service, Gate, Akasha. Each can stop at any time.

## Decision

Gate keeps a message before it tells the service that it arrived, and offers
it to Akasha until Akasha confirms it. Everything comes in one queue, in the
order it arrived, and Gate marks what the person said. What the person said
is never dropped. What others wrote may be, when nobody fetches it for too
long, and Akasha is then told what period is missing.

## Alternatives considered

- Start the assistant as soon as a message comes. A crash in between loses
  it, and Gate would have to know how an assistant is started.
- Let Akasha fetch from the service itself. It would need a key.
- A queue for the person's words and one for the rest. What somebody wrote
  and what the person answered to it would come apart.

## Consequences

- Akasha can be given the same arrival twice and goes by its id.
- Periods in which Gate did not listen are reported, not guessed at.
