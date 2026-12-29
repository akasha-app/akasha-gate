# Let each caller prove who it is at one entrance

Status: Proposed. Supersedes 20261220-let-the-entrance-decide-who-asks.md.

## Context

The person, Akasha and each run of its assistant had a Unix socket each, and
which one was used decided what was allowed. Browsers and other AIs cannot use
such a socket: they speak HTTP, and MCP runs over it.

## Decision

There is one entrance, which speaks HTTP and is open only to the same machine
unless the person changes that. Everybody proves there who they are, and what
they may do follows from that proof alone:

- the person by logging in on the page
- a run of Akasha's assistant by a token for that run, which ends with it.
  Akasha adds it on the way, and the assistant never sees it
- any other AI by the authorization MCP defines, which the person grants

A program that runs Gate within itself answers for it at its own address, and
needs no entrance for itself.

## Alternatives considered

- Keep the sockets and add HTTP beside them, be it for the runs alone. Nobody else
  could take the place of a socket, but two entrances to the same thing would both
  have to be kept closed.
- Trust whatever comes from the same machine. Every program there can connect,
  and so can every web page the person opens.
- Give the assistant its token. It could be talked into repeating it. This is
  why tokens were turned down before, and it does not hold for one it never
  sees.

## Consequences

- Programs and web pages on the machine reach the entrance. Without proof it may
  give them nothing but the way to prove themselves, and it has to turn away what
  a foreign page sends.
- A confined run must reach Akasha's side of the connection and not the entrance
  itself.
- A program that runs unconfined with the person's rights cannot be fully
  stopped. It can take what a browser or another AI keeps to prove itself.
  Confining it is up to whoever starts it.
- While Gate is down another program can take its address and be handed what a
  caller proves itself with. The token of a run is of use to it only until that run
  ends, and what is asked with it is judged like anything else.
- An AI that runs elsewhere, such as in its maker's cloud, cannot connect while
  the entrance is open only to the machine.
