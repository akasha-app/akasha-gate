# Keep arrivals until their reader confirms them

Status: Proposed

## Context

A message passes through several hands before somebody works on it: the
service, Gate, the program that starts the assistant. Each can stop at any
time.

## Decision

Gate keeps a message before it tells the service that it arrived, and offers
it to its reader until the reader confirms it. What the person said is never
dropped. What others wrote may be, when nobody fetches it for too long, and
the reader is then told what period is missing.

## Alternatives considered

- Start the assistant as soon as a message comes. A crash in between loses
  it, and Gate would have to know how assistants are started.
- Let readers fetch from the service themselves. Each would need a key.

## Consequences

- A reader can be given the same arrival twice and goes by its id.
- Periods in which Gate did not listen are reported, not guessed at.
