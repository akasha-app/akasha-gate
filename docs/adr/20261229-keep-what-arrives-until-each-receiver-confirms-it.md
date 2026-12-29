# Keep what arrives until each receiver confirms it

Status: Proposed. Supersedes
20261220-keep-arrivals-until-akasha-confirms-them.md.

## Context

What arrives passes through several hands before somebody works on it, and each
can stop at any time. Gate offered it to Akasha alone. Other programs of the
person can have a use for the same news, and one of them being done with it says
nothing about the others.

## Decision

Gate keeps what arrived before it tells the service so, and offers it to each
receiver until that one confirms it. Each has a place of its own in the one
queue, which stands in the order things arrived. Only the person, or the program
that runs Gate within itself, registers a receiver.

What the person said is never dropped. What others wrote may be, for a receiver
that does not fetch it for too long, and that receiver is told what period is
missing. So is every receiver where Gate itself did not listen for a time and
cannot fetch what it missed.

## Alternatives considered

- Hand everything to Akasha and let it pass things on. Nobody could receive
  without Akasha.
- Count it as taken once anybody confirms it. The slower one would miss it.
- Let whoever connects receive. An AI that was let in to use tools would hear
  everything others write to the person.

## Consequences

- A receiver can be given the same thing twice and goes by its id.
- A receiver that was registered and never comes holds back what the person
  said until the person removes it.
