# Leave every judgement to hooks

Status: Proposed. Supersedes
20261219-do-nothing-while-the-rules-cannot-be-used.md,
20261220-let-a-verdict-pass-only-what-no-rule-decides.md,
20261220-take-consent-only-from-the-desk-or-the-command.md,
20261222-let-a-verdict-refuse-what-is-meant-to-harm.md and
20261228-let-a-rule-that-forbids-hold-for-what-lies-within.md. Amends
20261219-keep-the-keys-in-a-process-of-their-own.md.

## Context

Gate had three judges built into it: the person's rules, a verdict that only
Akasha could give, and the person's answer in Akasha's Desk or the command. How
they work together was fixed in the process that holds the keys. Without Akasha
nobody could give a verdict, and every other way to judge would have had to be
built into Gate as well.

## Decision

Gate judges nothing itself. It asks hooks, programs the person set, before a tool
is carried out, and about its result and every event before anybody gets them. A
hook lets it pass, stops it or rewrites it. They are asked once each, in their
order, each about what the one before it left. One that stops it is enough, and
what the last let pass is exactly what is done. All policy lies in hooks, what
must never happen included.

A hook that fails or does not answer has not said yes. Nothing then goes out, and
what arrived stays kept. Where the person set no hook, everything passes.

Gate reads which hooks there are from its settings when it starts, and does not
start when it cannot read them. A program that runs Gate within itself can add its
own behind them as it starts Gate. Nobody can change them while Gate runs.

Gate brings no hook of its own and has no part in what the rules of one say or how
they are kept. The rules no longer lie in its folder beside the keys and the
record. Akasha is one hook, which holds the person's rules, knows the
context and asks the person.

## Alternatives considered

- Keep what is forbidden for good in Gate, below the hooks. It would hold even
  where a hook errs. But the person would have two places that say what is
  allowed, and a hook forbids just as well while it is set.
- Bring a hook for plain rules along. Every hook has to agree, so what the person
  allowed there Akasha would ask about all the same, and the rules would again be
  kept in two places.
- Let nothing pass while there is no hook. It would keep in what somebody forgot
  to have checked. But whoever wants Gate only for its one registration and its
  record would have to write a program that says yes to everything.
- Let the person change the hooks while Gate runs. Whatever gets hold of the
  person's login could then take the checks away.
- Call a model from within Gate. A program that reads what strangers wrote
  would then run beside the keys.
- Go on without a hook that does not answer. Whoever can make it fail could then
  have anything passed.

## Consequences

- What must never happen is as safe as the hook that forbids it.
- A Gate in which nobody set a hook checks nothing.
- Whoever can write Gate's settings can take the hooks away at the next start. An
  AI that is not confined can do so.
- Somebody who uses Gate without Akasha has to bring and look after their own
  hooks.
- An earlier hook does not see what a later one rewrote. Putting a hook that is to
  stop things behind those that rewrite is up to the person.
- A hook sees everything that passes through it. The person has to trust it with
  that, though it is never given a key.
- While a hook is away, the AIs can do nothing through Gate.
- A hook that asks the person may answer after hours, so what it was asked about
  has to outlast that time and a restart.
- How far a rule reaches, whom to ask, where, and what counts as a yes is up to
  the hook.
- Gate still never repeats by itself an action whose outcome is unknown. Who sees
  to the person's yes when an AI asks for it anew, above all without a hook, is
  not decided here.
