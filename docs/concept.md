# Concept

Akasha Gate is the only way from an assistant to the outside, within limits
the person sets.

This page says what Gate is meant to be. Not all of it is built;
[what works today](#what-works-today) says how far it is.

## What it is

An AI that works for somebody has to read what others write and now and then
write to others. Each service it does this in needs a key to an account, and
whoever holds the key can do all of it. The AI is also the one part that can be
talked into things, by any text it reads.

Gate stands in between. It is a personal MCP portal: the person connects their
services to Gate once, and an AI registers one MCP server, Gate, instead of one
for each service. Gate holds the keys, has every call checked by what the
person set for that, and carries it out once.

It listens as well, which an MCP server alone does not. What happens in the
services is kept before anything else is done with it, and offered to those the
person chose until they have taken it. What the person says is never mistaken for
what others write.

## Who it is for

One person with AIs that work for them, on their own machine or server. They
choose what is connected, which AIs may use it and what checks them, and they can
see the whole record.

Gate is useful by itself, such as with Claude Code. It is also a component of
Akasha, whose assistant reaches the outside only through it. Akasha runs Gate within
itself, takes from it what arrived, and judges what the assistant asks for from the
context and by asking the person.

## Its parts

- **Vault** keeps the keys. A key goes to the connector of its account and
  nowhere else.
- **Connectors** hold what differs between services: how to sign in, how news
  arrives, and what each tool means, such as whether it only reads and what its
  target is. The work itself is done by the service's official MCP server. Slack
  is the exception, since what it tells as it happens lies outside MCP.
- **Tool** is where AIs call. It has a call checked before it is carried out and
  the result before it is handed back.
- **Event** takes in news, has it checked, and keeps it for each receiver until
  that one confirms it. The first receiver is Akasha.
- **Hook** asks the programs the person set, in order. Each lets a thing pass,
  stops it or rewrites it. A program with rules, a small model that judges or
  Akasha can each be one. Gate brings none along. It reads which there are from
  its settings when it starts, and does not start when it cannot read them. A
  program that runs Gate within itself can add its own.
- **Ledger** records what was asked, what was decided and what came of it.

Everything that passes through carries its **provenance**: a mark, set by Gate
alone, of who or what it came from.

The person connects services, lets AIs in and reads the record on a web page. Gate
brings one along; somebody who uses Akasha finds all of it on Akasha's. The page
shows the hooks but cannot change them.

## Principles

- **An AI never holds a key.** It cannot see one, ask for one or be tricked
  into giving one away.
- **Gate enforces, and hooks judge.** Gate has no opinion of its own on what
  should pass. What must never happen is said in a hook as well.
- **No answer is not a yes.** While a hook fails or is silent, nothing goes out,
  and what arrived stays kept. Where the person set no hook, there is nobody to
  ask, and everything passes.
- **What was checked is what is done.** Each hook sees what the one before it
  left, and exactly what the last one let pass is carried out.
- **Once or not at all.** Nothing is sent twice. When it cannot be found out
  whether something was sent, that is what the record says.
- **The unknown is called unknown.** What a tool does and where something came
  from are never guessed.
- **Only the person widens the limits.** Through Gate an AI cannot connect a
  service, let another AI in or add a receiver, and nobody can change the hooks
  while Gate runs.
- **Nothing the person said is lost.** Not when Gate stops, not when nobody
  has time for it.
- **The person can see everything.** What was asked, decided and done stays in
  the record, which only grows. The texts are kept apart from it and can be
  erased.

## What it does not do

It does not judge whether something is a good idea or important, does not
understand what it passes on, and talks to no model. That is for hooks and
receivers.

It knows nothing of tasks or projects, and starts no assistant.

It does not confine an AI. Gate closes its own door; that there is no other
way out is up to whoever starts the AI. A program that runs unconfined with the
person's rights cannot be fully stopped: it can use what other programs of the
person hold, and act as them.

It does not hide from an AI what the AI is allowed to read, and does not stop
a person in a channel from passing on what was posted there.

## What works today

Today Gate is still only a component of Akasha. The [specification](spec/)
describes it as it is, and where this page says otherwise, the specification is
right about today:

- Gate runs as a process of its own, which Akasha and its assistant reach over Unix
  sockets. Gate is not an MCP server yet, and no other AI can register it.
- Gate judges for itself, by the person's rules, a verdict Akasha gets from a
  model, and the person's answer. There are no hooks.
- Each service is reached with code of Gate's own and not through its MCP server.
- Only Akasha receives what arrives.
- The person manages Gate with a command and from Akasha's page.

That the assistant never holds a key, that an action whose outcome is unknown is
not repeated, that what the person said is kept, and that everything is recorded
holds already.
