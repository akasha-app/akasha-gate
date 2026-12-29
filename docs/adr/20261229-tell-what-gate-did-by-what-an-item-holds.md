# Tell what Gate did by what an item holds

Status: Proposed

## Context

Gate uses the person's account, and some services do not say who changed an
item, only when. The time does not tell either: a service can move it again
after it answered Gate, and somebody else can change the item before Gate reads
what became of it. An assistant that takes its own work for news starts over
again, and one that takes the work of others for its own misses it.

## Decision

Gate keeps a fingerprint of the state it left an item in. A change is Gate's own
only while the item holds what it held before together with what Gate sent, and
an item that still holds that is no news. Everything in the item counts, except
for what is known to move by itself. Where Gate cannot show that a change is
only its own, it is handed over as the work of others.

## Alternatives considered

- Take every change shortly after Gate acted for its own. Whatever time is
  allowed is too short for a slow service and long enough to hide a person.
- Compare only the fields Gate can change. What others do to any other field
  would be passed over without a trace.
- Ask the history of the service who made a change. Not every service has one
  that can be reached, and one can show an edition minutes late.

## Consequences

- A field that moves by itself and is not known to makes the assistant hear of
  its own work, until that field is excepted.
- Gate reads an item again after each thing it does there.
- What Gate keeps of an item outlives a restart and holds none of its text.
