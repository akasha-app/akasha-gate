# Let only Gate say where something came from

Status: Proposed

## Context

Who said something decides what weight it has. Whoever judges a call or an event
often sees only text, and a text can claim to come from anybody.

## Decision

Every call, result and event carries a mark of who or what it came from. Only
Gate sets it, from what it knows of the caller and the service, and it stays with
the thing wherever Gate passes it on. What Gate does not know stays marked as
unknown. When a hook rewrote something, the mark says so.

## Alternatives considered

- Let the AI say what its call rests on. Whoever talks it into the call talks it
  into saying so as well.
- Let each receiver work it out. Each would do so differently, and from less than
  Gate knows.
- Take the likeliest origin for the unknown. A guess would then look like
  something Gate knows.

## Consequences

- The mark says where something came from, not whether it is true or harmless.
- Gate cannot see what moved an AI to a call, only which AI made it.
- Whoever takes something out of Gate has to keep the mark with it themselves.
