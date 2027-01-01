# Services by their description

Gate can use a service it has no code for by a description of it: where its MCP
server is and, as far as somebody wrote that down, what its tools mean. The
description of Linear comes with Gate, as the kind `linear`. For any other server the
person gives one, and the account is of the kind `mcp`. Nothing arrives from such a
service.

## The description

It is a JSON object. Only `address` is needed, and a field that is not listed here is
refused.

| Field | Value |
| --- | --- |
| `address` | Where the MCP server is: an `https` address, or an `http` one on this computer |
| `client` | As whom Gate asks for the leave of the person: `registered`, which it is without one, as a client Gate registers by itself, or `own`, as one the person registered there |
| `tools` | By the name of a tool, an object whose `target` names the argument that says where the tool does what it does. That name has no `:` |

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

## Signing in

The server itself says who signs the person in, and there they allow Gate in their
browser. Where no program can register there by itself, the sign-in is refused with
`registration_needed`. The person then registers a client at the service, with the
page of the program as the address to come back to, says `own` in the description, and
gives its `client_id` and its `client_secret`.

Where a service hands out keys, such a key connects the account as well. A server that
asks for no sign-in is connected at once.

Gate asks for the permissions the server names and renews the sign-in by itself where
the service lets it. For that the vault keeps the client with the tokens. When the
sign-in has come to its end, the account has the trouble `sign_in_ended` until the
person signs in again. It stays the same account, and nothing of it is lost.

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
the description names the target of the tool, and the call has a text or a number
there, `known` holds that target and nothing else. Its `id` is the name of the argument
and the value, such as `board:glazes`, as the call has it: Gate does not ask the
service whether there is such a place, nor whether it has another name. So it is never
`complete`, and a hook that forbids a place cannot take another `id` for another place.

What the hooks let pass is what is sent, to the letter. Where the tool is gone since,
takes something else, or is said to be something else, nothing is sent, and the call
ends as `failed`.

What a tool gives back is the `answer` of the result. Where the server says that the
tool failed, the result has `is_error` and its words for it. The call is `done` all the
same, since something may have been done before that. Where the server asks something
back instead of doing it, the call ends as `failed` with `input_required`. A call whose
answer was lost stays `unknown`, and nothing is sent twice.
