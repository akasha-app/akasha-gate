# Connect a service by a description of it

Status: Proposed

## Context

Each connector was code: how to sign in, how news arrives and what the tools mean.
A service without one could not be used at all, although its own MCP server would
have been enough to work in it. Where the person keeps their work is their choice
and changes, and most of what such a connector says is the same for every service
that signs people in as the protocol has it.

## Decision

A service can be connected by a description, which is data and not code. The address
of its MCP server is enough. What else the description says, such as which argument
of a tool names its target, makes more known of it.

Descriptions of common services come with Gate, and the person can give one for any
other server, also for one on their own computer. Only the person gives or changes
one, and never an AI.

What only code can find out stays unknown. A service where that is not good enough
gets a connector of its own.

## Alternatives considered

- Write a connector for each service. Everybody waits for the one they need, and the
  choice stays with Gate.
- Let other programs bring connectors. They would be handed the keys.
- Let the person's AI write the description. It could then say of its own calls that
  they go where the person allowed them to.
- Let a description say that a tool only reads, or whom it reaches. Whoever writes it
  cannot know that, and a rule in a hook does the same where the person wants it.

## Consequences

- Gate cannot tell who signed in, who sees what is done there, or what became of a
  call whose answer was lost.
- A target is what the call says it is, and two names for the same place are two
  targets. Gate says with each that it may be another place too, so that a hook that
  forbids one has to stop the others as well, or ask.
- The person vouches for a server they name: it gets what is sent to it, and the AI
  reads what it says of its tools.
