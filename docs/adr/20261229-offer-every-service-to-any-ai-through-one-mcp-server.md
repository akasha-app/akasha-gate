# Offer every service to any AI through one MCP server

Status: Proposed

## Context

Gate was made as a part of Akasha, and only the assistant Akasha starts could
use it. A person has other AIs too, such as Claude Code. Each of them registers
one MCP server for every service, signs in there on its own, and keeps to
whatever its own settings allow.

## Decision

Gate is one MCP server for all the services the person connected and all the AIs
the person lets in. The person says which of the tools each AI is shown. Gate is
useful without Akasha, which is one of those who use it.

## Alternatives considered

- Stay a part of Akasha. The person's other AIs would go on reaching the same
  accounts past every limit and without a record.
- Have each AI register each service. The person signs in once for every pair
  of them, and what an AI may do has to be said again in the settings of each.

## Consequences

- An AI needs to be told of Gate once. A service connected later needs no other
  registration with it.
- What an AI can reach besides Gate stays open to it, a service registered with
  it directly included. Gate limits only what goes through Gate.
- Nothing in Gate may take for granted that Akasha is there.
