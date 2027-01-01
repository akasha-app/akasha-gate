# Reach a service through its own MCP server

Status: Proposed

## Context

Gate had code of its own for everything an AI could do in a service, written
against the service's API. That left most of a service out, and each further
service meant writing all of it again. Services have begun to offer official
MCP servers with the same operations.

## Decision

What an AI does in a service is carried out by the service's official MCP
server. A connector holds only what differs between services: how to sign in,
how news arrives and what the tools mean.

Slack is the exception and keeps code of its own. The connection over which it
tells what happens as it happens lies outside MCP, so Gate would have to speak
its API all the same.

## Alternatives considered

- Go on writing against each API. Gate would offer little of each service and
  have to follow every one of them.
- Use MCP servers made by others. They would be handed the person's key.

## Consequences

- What an AI can do is up to the service, and can change without a release of
  Gate.
- What a service tells as it happens lies outside its tools, and a connector has to
  bring it in.
- When an answer is lost, Gate can find out what became of the call only as far
  as the service lets it look. Otherwise the outcome stays unknown.
- This was decided before it was tried with a real service. One whose server
  cannot be used this way needs code of its own, as Slack does.
