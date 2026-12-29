# Let another program run Gate within itself

Status: Proposed. Amends
20261219-keep-the-keys-in-a-process-of-their-own.md.

## Context

Gate ran as a process of its own, so that no other program could read the keys.
Akasha judges what Gate does and hands over what arrives, so each needs the other
for every action, and each would have to prove to the other who it is. The person
had two programs to keep running. The one who must not reach the keys is the
assistant, and it runs confined in another process either way.

## Decision

Gate is a library as well as a program. Another program, such as Akasha, can start
it within its own process, pass itself to it as a hook and as a receiver, and show
its management on its own page. That program is trusted as Gate itself is. Gate
offers it no way to read a key, and does not depend on it.

The assistant stays in another process. One Gate at a time works on a folder,
which holds everything that is Gate's.

## Alternatives considered

- Two processes that exchange new keys at each start. No key would lie in the
  other program's memory. But an unconfined program of the person's could take
  part in the exchange, and there would be a second protocol and a second start
  to look after.
- Have the program start Gate and speak with it over sockets, as before. Only the
  confinement of the assistant would keep it from the other's socket, and there
  would still be two programs to keep running.
- Move Gate into Akasha. Nobody could use it without Akasha any more.

## Consequences

- When that program stops, so does Gate. No AI then reaches a service through it,
  and what arrives meanwhile is fetched later as far as the service still has it.
- One wall less stands between a flaw in that program and the keys. That it cannot
  ask for a key prevents mistakes and not an attack from within the process.
- Such a program carries a Gate of its own version, so a fix in Gate reaches its
  users only with its next release.
