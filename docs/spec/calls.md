# Calls

Whoever wants something done in an account calls a tool of it through Gate.
Gate works out what the call would do, puts it before the [hooks](hooks.md)
and then carries it out. It judges nothing itself: **without a hook, every
call of a tool there is gets carried out**, also of one Gate knows nothing about.
Whoever calls never learns a key and
never reaches the service.

Reading is a call like any other, and goes before the hooks too.

## Who calls

A program that runs Gate within itself calls as itself, or for a run it
opened. A run is for one task or one conversation, and its calls belong to
that work. Gate gives the program a token for each run, which stands for the
run until it is closed, for at most a day. Gate keeps no copy of the token and
cannot show it again. An AI that the person [let in](site.md#letting-an-ai-in)
calls for itself. Nobody can say of themselves who they are.

Later runs for the same work see its calls and can withdraw them. Runs for
other work do not, and an AI sees its own calls alone. The program itself and
the person see every call. How often the work of a run or an AI can act and read
within an hour is limited.

## How a call ends

| State | Meaning |
| --- | --- |
| `waiting` | A hook has not answered yet, or it is under way |
| `done` | The service confirmed it, or Gate found it there |
| `stopped` | A hook stopped it. It says which, with a code and what the hook wants to say |
| `failed` | The service refused it, nobody answered in time, it was withdrawn, or it certainly was not sent. A code says which |
| `unknown` | It may or may not have been done |

Whoever calls waits for as long as they want to, or until a hook says that its
answer will take long. The call goes on without them, and its end arrives as an
[outcome](events.md#outcomes). Only an assistant that
gives up [on the program's site](site.md#calling) takes back what it asked for.
A call that goes before a hook waits at most
seven days, or less where whoever called said until when it is wanted.
Withdrawing is possible as long as it waits for a hook, and not once it is
being carried out or read.

What came of a call goes before the hooks as well. As long as they have not let
it pass, and for good where one stops it, the call is `done` with its result
`withheld`: it happened, and whoever called does not get to see what came back.

Gate never does the same call twice where it changes something. When a
connection breaks or Gate stops while something is under way, Gate looks for it
at the service. If it does not find it, the call stays `unknown`. A change to
something that was there, such as closing an issue, counts as done when it
stands as was asked for. A reading that was cut off by a stop is done again. A
call that is only not known to read is no reading here.

## The same call again

A call can carry a key. The same call under the same key, for the same work, is
the first one, however often it is made. A different call under that key is
refused. The same call under another key is the one that still waits or is under
way. Where an earlier one ended as `unknown`, a new one names it, so that the hooks
can decide whether it may be done again. Without a hook it passes, as everything
does.

## The ledger and the texts

Every call, answer of a hook about one, outcome, run, change of an account and
change of what an AI is let in to is recorded with its time, and so is every
event that a hook stopped or wrote anew. The ledger can only grow and holds no text: not what was
sent, read or said, nor what a hook said about it. The person and the program that
runs Gate see it. It names what was made, by the service's own reference, also
where a hook kept the result from whoever called.

The texts are kept apart from it, for the time the
[settings](hooks.md#settings) give, and what was read for one day. Erasing
removes a text at once: first name what holds it, which does not repeat the
text, then remove it. This works while Gate runs and while it does not, and
needs no key. What is still under way keeps its text until it ended,
and the rest is erased all the same; the answer names what was left.
