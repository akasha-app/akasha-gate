# Classify an action by what it does

Status: Superseded by
20261229-tell-the-hooks-what-a-tool-does-and-what-is-unknown-about-it.md.

## Context

Deciding about everything teaches whoever decides to agree without reading.
Deciding about too little lets something out that cannot be taken back.

## Decision

Gate works out facts about each action itself: whether it only reads,
whether anybody but the person sees it or is told, whether it can be undone.
What reaches others or cannot be undone needs a decision, and the rest does
not. A fact that cannot be established counts as the stricter one, and an
action Gate has no code for is refused.

## Alternatives considered

- A list of dangerous actions. The one missing from it goes through.
- Let the assistant say how risky its request is. It is the party the
  question is about.
- Let a model classify. What it reads can talk it into an answer, and who
  can see a channel is something to look up and not to estimate.

## Consequences

- Every action needs code before it can be used.
- What the assistant writes to the person alone needs no decision.
