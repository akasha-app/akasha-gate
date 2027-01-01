# Within a program's site

A program that runs Gate within itself makes Gate's paths a part of its own
site. It names the origin of that site when it starts Gate: an `https` one, or
an `http` one on `localhost`. It also names the page of the site where the person
lets an AI in. A Gate that runs as a program of its own has no such paths.

Gate checks for itself who comes. No page of another site gets in, and none
that reaches this computer by a name of its own. A program may name this
computer in `Host` as `localhost`, `127.0.0.1` or `[::1]`, with any port, or by
the origin's own name. It names the site as its `Origin`, or none. Only the
address where an AI [asks to be let in](#letting-an-ai-in) can be opened from any
page, since that is how an AI sends the person there.

## Calling

`/mcp` speaks the Model Context Protocol over HTTP, in its revisions `2026-07-28`
and `2025-11-25`, without a session. Whoever calls hands over the token of a
[run](calls.md#who-calls), or the one an AI got when the person [let it
in](#letting-an-ai-in). With a token that is unknown, ended or too old, nobody
gets in.

An assistant finds one tool for everything each account can do, called by the
account and the tool: `studio__message_post`. An AI the person let in finds
those it is shown; any other is to it as if it did not exist.

Some services tell themselves which tools they have. Theirs can come and go at any
time, and what is offered and can be called is always what there is now. What
such a service says about a tool is shown beside the name. A tool whose name an
assistant could not call, or that would share its name with another, is left out.

A tool that can change something also takes an object `gate`, which the service
does not get:

| Field | Value |
| --- | --- |
| `key` | Names the call, so that it is [made once](calls.md#the-same-call-again) |
| `reason` | Why it is made, for the hooks |
| `goes_on` | True where the work goes on with what comes of it |
| `until` | A time, until when it is wanted |

Gate's own tools work on the calls of the same work:

| Tool | Arguments | What it does |
| --- | --- | --- |
| `gate__accounts` | | Lists the accounts; to an AI, those it is shown a tool of |
| `gate__call` | `call` | Shows how a call stands and what came of it |
| `gate__calls` | `state`, `key`, `limit` | Lists the calls, the newest first |
| `gate__withdraw` | `call` | Withdraws a call |

### What comes back

The structured content of an answer holds `result`, what the service gave, and
`gate`: the `call`, its [`state`](calls.md#how-a-call-ends) and the other fields a
call has [there](command.md#answers). The text says the same. An answer is an
error unless the call is `done` or `waiting`. What could not become a call has
the `error` with its [`code`](command.md#errors) instead.

An assistant is held for 50 seconds at most, or until a hook says that its
answer will take long. Then the call is `waiting` and goes on without it.

An assistant that hangs up or cancels before it was told anything takes its call
back, as far as it can still be [withdrawn](calls.md#how-a-call-ends) and nobody else
waits for it. When Gate stops, the call stays.

Too many calls at once, or one longer than 1 MiB, are refused.

## Letting an AI in

An AI that the program did not start can be given the address of `/mcp` under
the origin. It asks to be let in as the Model Context Protocol describes it, by
OAuth, without a secret and with a proof (PKCE, `S256`), and registers by
itself. It has to name Gate as the resource, and gets the answer only at an
address it registered: an `https` one, or an `http` one on this computer, where
the port may differ. Client ID metadata documents are not taken.

Asking leads the person's browser to the page the program named, with an `id`.
The program asks Gate what the AI says of itself, asks the person, hands Gate the
answer and sends the browser where Gate says. A wish waits for 15 minutes, until
it is answered or until Gate stops. When very many ask, the oldest wishes are
dropped.

**The person names every tool of every account the AI is shown**, and can change
that later. An account that is connected afterwards, also in place of another,
is not shown until the person says so. What an AI is shown does not mean that it
may be done: its calls go before the [hooks](hooks.md) like any other.

An AI proves itself with what it was given for an hour, and renews that by
itself. One that stays away for 30 days has to ask again. Each time the person
lets an AI in it counts as another one, also where the program is the same.

The person can end an AI at any time. It is out at once. What it called that
still waits for a hook is withdrawn, since nobody goes on with it; what is under
way is carried through. The same happens where something is used a second time
that is good for one use only, as then somebody else may have it. An AI that
is shown less has its calls withdrawn for what it is no longer shown.

An AI that ended stays known to the program by its id and the name it gave
itself, with the time it ended, so that what the person said about it elsewhere
still finds whose it was. It is let in under that id no more.

Of what an AI proves itself with, Gate keeps nothing it could be read from. The
[ledger](calls.md#the-ledger-and-the-texts) holds who was let in and called
itself what, what it was shown, whom the person refused, and when and why an
AI ended.

### What the page has to do

The page belongs to the program, and Gate cannot see how it was answered. It
takes the program's word that the person agreed. So the program

- lets nobody answer but the person, and has them prove anew that they are there,
  such as by a passkey, before it lets an AI in or shows it more. Being signed in
  is not enough: anybody can send the person's browser to this page
- never answers by itself, not even for an AI that was let in before
- lets no other site show the page in a frame, and takes the answer only from the
  page itself
- returns to the same `id` after signing the person in, and only to an `id`
  that it asked Gate about
- shows the address the AI wants the answer at, and says that the name is what
  the AI calls itself. Where the address is on this computer, any program
  running here may be behind it
- shows no tool as chosen because the AI wished for it
- shows all of what comes from the AI as text, never as a link or as a part of the
  page
- sends the browser on by a redirect after the form (`303`), and neither shows nor
  records the address, which holds what lets the AI in. A `form-action` in the
  page's content security policy has to allow the address the AI wants the
  answer at, as some browsers hold a redirect to it, too.

## Connecting

Gate tells which ways there are to connect each service: by signing in there or by
keys the person has, which fields that takes, and whether the person has to say
who they are. Where a service makes the person's app from a definition, Gate has
that. Where it takes a [description](described.md), the program hands that over with
the rest, and can give the account another one later, once the person agreed.

The program asks Gate for a form, once the person agreed, and draws it on a page
of its own. It gets the names of the fields and the path to post them to. **The
keys go from the browser to Gate, and the program never gets one.** Only a page
of the site can post the form. It works once, within 15 minutes and until Gate
stops.

Gate answers by sending the browser on, never with what was typed:

- to the page the program named, with `connected`, the id of the account, or
  with `failed`, an [error code](command.md#errors). Where the service gave a word
  for its refusal, `why` holds it.
- to the service, where the person signs in there. The service sends the browser
  to the page the program named, with a `state` and either a `code` or an
  `error`, and often the service's name as `iss`. The program hands them to Gate, which
  then connects the account. A service that says it gives its name is refused without
  it.
- to the page the program named, as after a form for keys, where the service asks for
  no sign-in.

A form for new keys, or to sign in again, leaves the account the same, and refuses
the keys of another. What [the command](command.md#connecting) says of a setup, of replacing
and of removing holds here as well.

An account that was disconnected or replaced stays known to the program by its
id, name and service, with the time it ended, so that what the person said about it
elsewhere still finds whose it was. This begins with the version that has it:
what was disconnected before is not known any more.
