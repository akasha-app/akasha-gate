# Services by their description

Gate can use a service it has no code for by a description of it: where its MCP
server is and, as far as somebody wrote that down, what its tools mean. Some
[come with Gate](#what-comes-with-gate). For any other server the person gives one, and
the account is of the kind `mcp`. News arrives where the description says how to ask for
them.

## The description

It is a JSON object. Only `address` is needed, and a field that is not listed here is
refused.

| Field | Value |
| --- | --- |
| `address` | Where the MCP server is: an `https` address, or an `http` one on this computer |
| `client` | As whom Gate asks for the leave of the person: `registered`, which it is without one, as a client Gate registers by itself, or `own`, as one the person registered there |
| `scopes` | A list of the permissions Gate asks for, in the place of those the server names |
| `authorize` | What else the service wants to be told where the person allows Gate, by its name. Nothing Gate says there itself can be replaced |
| `tools` | By the name of a tool, an object whose `target` names the argument that says where the tool does what it does. That name has no `:`. Where the argument is an object, its `id` or its `key` is the target, and with both there is none |
| `watch` | How Gate finds out [what is new](#news) |

```json
{
  "address": "https://mcp.pottery.example/mcp",
  "tools": { "add_note": { "target": "board" } }
}
```

**Only the person gives or changes a description**, on a page of the
[program that runs Gate](site.md#connecting). No AI and no command can. A change holds
at once, for calls that are made from then on. The address stays what it is: a server
that is elsewhere is another account.

## What comes with Gate

| Kind | Client | What arrives |
| --- | --- | --- |
| `linear` | `registered` | What is new in the inbox, each with its type, such as `issueMention`, and its link, and without what anybody wrote |
| `gmail` | `own` | Conversations in the inbox with a new message, yours included, each with the beginning of the newest |
| `google_calendar` | `own` | What is new or changed among the appointments of the next seven days in the main calendar |
| `clickup` | `registered` | Nothing yet |
| `slite` | `registered` | Nothing yet |

For the two of Google the person makes a client in a project of their own there, as a
web application that is meant for an agent, with the page of the program as the address
to come back to. While that project is only being tested, Google ends each sign-in
after seven days.

Gate uses those addresses of Google that mostly do without asking the person back. Mail
can be read, sorted and drafted there, and the person sends it. Of an appointment that was made more than a day
before it comes into the seven days nothing arrives, and of more than 250 in these days
only the first are seen.

## News

No server of this kind tells Gate anything by itself. `watch` names a tool that lists
things, and Gate calls it again and again. What differs from the last time arrives as a
[change](changes.md).

| Field of `watch` | Value |
| --- | --- |
| `tool` | The name of the tool |
| `arguments` | What it is called with, always the same. Without it, nothing |
| `minutes` | How many minutes lie between two calls, from 1 to 65535 |
| `items` | Where the list is in what the tool gives back |
| `kind` | What an item of the list is, in a word such as `note` |
| `id` | Where the id of an item is |
| `changed` | Where the time of its last change is |
| `title`, `state`, `text`, `link` | Where the fields of these names in the change are |
| `cut` | `true` where `text` is only the beginning of what was written |
| `by` | Where the name of who did it is |

Where something is, is a JSON Pointer (RFC 6901): that of the list from the top of the
answer, every other from the item. Only `tool`, `minutes`, `items`, `kind` and `id` are
needed.

```json
{
  "address": "https://mcp.pottery.example/mcp",
  "watch": {
    "tool": "list_notes",
    "arguments": { "sort": "newest" },
    "minutes": 5,
    "items": "/notes",
    "kind": "note",
    "id": "/id",
    "changed": "/updated_at",
    "title": "/title"
  }
}
```

An item Gate has not seen in the list before is `created`, and one that is not as it
was is `changed`. With `changed` only another value there counts, and an item that comes
into the list more than a day after its last change is no news. Without it, everything
in the item counts. What leaves the list is not reported. Gate sees only what the tool
lists with these arguments, so a list that is cut short should begin with what changed
last.

The answer is read from what the server gives for programs, or else from its text, which
is JSON or YAML. YAML is read only where it is in no doubt and is no larger than 1 MiB.
Where the same name comes twice, one part refers to another, the list is not there, or
an item lacks a field that `watch` names, the look has failed, and Gate looks again
later. Fields that `watch` does not name are left out of what arrives, in JSON as well.

**A server can write what people wrote into YAML without quoting it.** Some of it can
then be lost, or make the answer one that cannot be read. Where the server does not
indent it, it can even be taken for another item. So `arguments` should ask only for
fields nobody writes freely, as Gate does with Linear.

Without `watch` nothing arrives, and the account says so in `tells_news`.

What is in the list when Gate first looks is no news. The same holds when the watch is
changed.

**What Gate did there itself arrives like anything else**, and names no call. `who`
stays `unknown`, and a name from `by` is only what the service wrote there.

Gate cannot tell whether such a service names an item by its title. So when the text of
an event is erased, the id, the state and the link of its item go with it.

The description is the leave for these calls. They are not put before the hooks, though
what arrives is, like any event. A tool the server says is not only for reading is not
called. Each call counts against what the service allows in a day.

## Signing in

The server itself says who signs the person in, and there they allow Gate in their
browser. Where no program can register there by itself, the sign-in is refused with
`registration_needed`. The person then registers a client at the service, with the
page of the program as the address to come back to, says `own` in the description, and
gives its `client_id` and its `client_secret`.

Where a service hands out keys, such a key connects the account as well. That
way is not offered for the two of Google, whose keys end within about an hour. A server
that asks for no sign-in is connected at once.

Gate asks for the permissions the description names, or else those the server names,
and renews the sign-in by itself where the service lets it. For that the vault keeps the
client with the tokens. When the sign-in has come to its end, the account has the
trouble `sign_in_ended` until the person signs in again. It stays the same account, and
nothing of it is lost.

**No such service says who the person is there.** An account shows only the address,
and Gate cannot tell when somebody signs in again as another member.

A token goes only to the server it was given for, and what renews it only to where it
came from. Gate signs in only where a code cannot be used by whoever intercepts it
(PKCE, `S256`), and refuses an answer that comes from elsewhere than where the person
was sent. A server that is not on this computer cannot lead Gate to one that is.

## What can be done

An assistant is given the tools with the names, the arguments and the descriptions the
server gives them. Gate asks for the list again when it starts and about once an hour.

Gate knows nothing of what they do. A call reaches the [hooks](hooks.md) with what the
server says of the tool as `claimed`, which nobody checked, and without `known`. Where
the description names the target of the tool, and the call names one there, `known`
holds that target and nothing else. Its `id` is the name of the argument
and the value, such as `board:glazes`, as the call has it: Gate does not ask the
service whether there is such a place, nor whether it has another name. So it is never
`complete`, and a hook that forbids a place cannot take another `id` for another place.

**A call without a target can go anywhere**, and `known` is null for it. That is so where
the call leaves the argument out, and with every tool the description names no target
of. One that changes an issue by its id does not say in which team the issue is. A hook
that is to keep a place from being touched has to stop such calls as well, or ask the
person.

What the hooks let pass is what is sent, to the letter. Where the tool is gone since,
takes something else, or is said to be something else, nothing is sent, and the call
ends as `failed`.

What a tool gives back is the `answer` of the result. Where the server says that the
tool failed, the result has `is_error` and its words for it. The call is `done` all the
same, since something may have been done before that. Where the server asks something
back instead of doing it, the call ends as `failed` with `input_required`. A call whose
answer was lost stays `unknown`, and nothing is sent twice.
