# Let Gate register itself where it signs in

Status: Proposed

## Context

To sign in to an MCP server, a program has to be known to whoever signs the person
in. The protocol has three ways: a client registered there beforehand, a document at
a public address that describes the client, or a registration by the program itself.
The last is deprecated in favour of the document.

Gate runs on the person's computer. The address the browser comes back to is
different for everybody, and often nobody else can reach it.

## Decision

Gate registers itself with each sign-in to a service it has only a description of.
Where the service does not let it, the person registers a client there and gives Gate
its id and its secret.

## Alternatives considered

- A document the project publishes. It has to list the addresses the browser may come
  back to, and those of the persons' own sites are not known.
- A document each Gate serves. Whoever signs the person in has to be able to read it,
  and so Gate would have to be open to the internet.
- Only clients the person registered. That is work at every service, and at many it
  is not possible.

## Consequences

- At a service that lets Gate register, the person needs nothing but to allow it.
- Each sign-in leaves a registration behind that Gate does not take back.
- When services stop offering registration, the person has to register a client, or
  this decision has to be made anew.
