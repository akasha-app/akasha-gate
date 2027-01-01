# Watch a described service by a tool that reads

Status: Proposed

## Context

A service that is connected by a description has no code that knows how to ask it for
news. MCP has a server tell its client that a resource changed, but the servers of
common services offer tools and hardly any resources. Most have a tool that lists what
there is or what changed last.

## Decision

A description can name one tool that lists things, what to call it with, how often, and
where in its answer the parts of an item are. Gate calls it again and again, compares
the list with that of the last time, and hands over each difference as a change.

Gate keeps only ids and fingerprints of what it saw, and never the texts.

The person who gives the description allows these calls with it. No hook is asked for
each of them.

## Alternatives considered

- Have the person's AI look from time to time. That costs a model's work each time, even
  where nothing is new, and misses what happens while none runs.
- Hand over the whole list each time. Whoever receives it would have to find out what is
  new, and each in their own way.
- Wait for servers that tell of changes by themselves. None of those in question does.
- Let a description hold a program that reads the answer. It would have to be confined,
  and a service that needs one can have a connector of its own.

## Consequences

- News comes as late as the pace, and steps between two looks are not seen.
- What the list does not show is missed without a word.
- Gate cannot tell its own doings there from those of others.
- The looks use up what the service allows in a day. The pace is for the person to
  weigh.
