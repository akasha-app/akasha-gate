# GitHub

An account of the kind `github` acts with a token of the person's own. What
Gate does there appears in their name, and every call says so.

## Signing in

The person registers an OAuth app of their own at GitHub, once, and signs in
through it. Gate asks for the scopes `repo` and `project`, the second for
the boards of GitHub Projects. Where the sign-in does not end in an account, Gate
takes the token back.

An account whose token has no `project`, such as one connected before Gate asked for
it, goes on working for all else. It then [lacks](command.md#answers) `project`, and
what is asked of a board fails with `missing_permission` before any hook is asked.
The person mends that by [signing in again](command.md#connecting) to the same
account. A token with `read:project` reads boards and changes none.

Where the tokens of the app end after some hours, Gate renews them by itself, before
they end or once GitHub takes one no more. That takes the id and the secret of the
app, so **the vault then keeps both with the tokens**. Where the tokens do not end,
neither is kept.

A sign-in can come to its end: GitHub ends one that was not used for six months, the
person can revoke the app or give it another secret, and one is lost when Gate is
killed just as it renews it, or is stopped while GitHub takes more than ten seconds
to answer that. The account then has the trouble `sign_in_ended`, and what is asked
of it fails. **Nothing of it is lost.** Once the person has
[signed in again](command.md#connecting), it is the same account, and what happened
meanwhile arrives.

A token without an end shows the same trouble while GitHub does not take it.

A personal access token (classic) with the scope `repo`, made by hand, works as
well. GitHub shows notifications to no other kind. An account that was connected
with one goes on working.

Either kind of token opens everything the person may do in every repository. **Gate
offers all of that which GitHub's server has a tool for, and only the hooks limit
it.**

## What can be done

The tools are those GitHub's own MCP server lists by itself, for issues, pull
requests, repositories, people and Copilot, and those it has for the boards of GitHub
Projects. An assistant is given them with
the names, the arguments and the descriptions GitHub gives them. Gate asks for the
list again when it starts and about once an hour, and what GitHub changes in it
holds from then on. While the server cannot be reached, the list of the last
sign-in serves.

What a tool gives back is the `answer` of the result, as GitHub gave it. Where GitHub
says that a reading failed, the result has `is_error` and its words for it.
Something that changes GitHub and was refused ends as `failed` with a bare code
instead.

## What Gate tells a hook of it

Of the tools it was built with, Gate tells what each does as far as the arguments
say it: whether it only reads, whether others learn of it, whether it can be undone,
where it happens and whom it notifies. A merge, a push, a file written or deleted
and a new repository count as something that cannot be undone. Whom a merge
notifies is not known, nor is what Copilot does.

Of any other tool nothing is known, and of a call of a known one neither where the
tool no longer takes what it took, or is given something Gate was not built with.
The call then reaches the hooks without `known`, whatever the server says of the
tool itself.

Who sees a private repository is looked up where the person may write; elsewhere
it is unknown. For a public one, `reach` is `public` and counts nobody. A repository
lies within its owner, so that a hook can decide on everything of an owner at once.
A search has no place: it can find things anywhere.

What is done on a board happens on that board alone, also where an issue is put on it:
the place is the board, by an id that stays and the name it has now, and it lies within
its owner. So a hook can allow changes on exactly one board. Removing an item or a view
cannot be undone. Where a call sets a field that belongs to the issue and that the board
only shows, the place is unknown. A public board has the `reach` `public`. **Who sees a
private one is unknown**: GitHub shows that to nobody. Gate does not tell what the
automation of a board does in turn, such as closing an issue that is set to done: whoever
runs the board set that up.

Labels nobody made yet and people who cannot be assigned are refused before
any hook is asked, because GitHub would invent or drop them without a word. So is a
team of another organization that is asked for a review: GitHub's server would ask the
one of the same name where the repository is. An item, a field or an option that is
not on the board is refused then, too.

## What is sent

What the hooks let pass is what is sent, to the letter. Where the tool is gone since,
or takes something else, nothing is sent, and the call ends as `failed`. So it does
where somebody else changed meanwhile what an issue, a pull request or a comment
said and the call would replace, or what a field on a board held. A new call then sees how things stand.

Where the answer to a new issue or a comment is lost, Gate looks for it. It only takes
one for its own if it saw before sending that the person had not written the same
themselves. After a stop it cannot know that. Everything else whose answer was lost
stays `unknown`, and nothing is sent twice.

## What arrives

The person's GitHub notifications decide what [arrives](changes.md): what
they do not watch and are not part of does not, and neither does what they
turned off there. For an issue or a pull request Gate hands over what is new
in it, for anything else what the notification says. `for_person` is true for
a mention, also of a team, an assignment, and a wish for a review or an
approval.

No notification tells of the boards of GitHub Projects, so Gate looks at them
itself: at those the person owns and has not closed, the 20 changed last, and at up
to 1,000 items on each that are not archived. What is on a board when Gate first sees
it is no news. Very large boards are looked at in turn, and less often than once a
minute.

An item arrives when it is put on the board, when a field of the board or something
in a draft changes, and when it is archived or taken away. What changes in an issue
itself is no change of the boards it is on. The `place` is the board. `state` is what
the field *Status* holds. `due` is the date in the only date field, or in the only one
with “due” in its name; of several, none is taken. GitHub names who put an item on a
board, and nobody for anything else: `by` is null then. For an item that was taken away
while Gate did not run, no title is known.

A field that GitHub sets by itself after Gate put an item on a board, such as a first
*Status*, arrives as a change that names no call.
