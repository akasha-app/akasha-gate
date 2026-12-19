# Judge an action by what it does

Status: Proposed

## Context

Asking about everything teaches the person to agree without reading. Asking
about too little lets something out that cannot be taken back.

## Decision

Gate works out facts about each action itself: whether it only reads,
whether anybody but the person sees it or is told, whether it can be undone.
The person is asked about what reaches others or cannot be undone. A fact
that cannot be established counts as the stricter one, and an action Gate
has no code for is refused.

## Alternatives considered

- A list of dangerous actions. The one missing from it goes through.
- Let the assistant say how risky its request is. It is the party the
  question is about.
- Let a model judge. What it reads can talk it into an answer too.

## Consequences

- Every action needs code before it can be used.
- What the assistant writes to the person alone needs no consent.
