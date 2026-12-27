# Ask services for news instead of having them call

Status: Proposed

## Context

Services announce what changed by calling an address on the internet. Gate runs
on the person's own machine, opens no port and has no such address.

## Decision

Where a service offers no connection that Gate can open and hold, Gate asks it
again and again what is new, and keeps up to where it knows everything.

## Alternatives considered

- Receive the calls at a server in between. The person would have to run it or
  trust somebody else's with everything that arrives.
- Ask only when Akasha wants to know. Nothing would then wake the assistant.

## Consequences

- News is late by up to the time between two looks, and each look costs a part
  of what the service allows the key.
- What happened between two looks is seen by its result.
- A time in which Gate did not run leaves no gap, as long as the service can
  still tell what changed in it.
