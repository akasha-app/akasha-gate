# GitHub

An account of the kind `github` acts with a token of the person's own. What
Gate does there appears in their name, and every call says so.

## Signing in

The person registers an OAuth app of their own at GitHub, once, and signs in
through it. Gate asks for the scope `repo` and keeps neither the id nor the secret
of the app. Where the sign-in does not end in an account, Gate takes the token back.
Gate cannot renew a token, so an app whose tokens end after some hours is refused.

A personal access token (classic) with the scope `repo`, made by hand, works as
well. GitHub shows notifications to no other kind. An account that was connected
with one goes on working.

Either kind of token opens everything the person may do in every repository. **Gate
offers all of that which GitHub's server has a tool for, and only the hooks limit
it.**

## What can be done

The tools are those GitHub's own MCP server lists by itself, for issues, pull
requests, repositories, people and Copilot. An assistant is given them with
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

Labels nobody made yet and people who cannot be assigned are refused before
any hook is asked, because GitHub would invent or drop them without a word. So is a
team of another organization that is asked for a review: GitHub's server would ask the
one of the same name where the repository is.

## What is sent

What the hooks let pass is what is sent, to the letter. Where the tool is gone since,
or takes something else, nothing is sent, and the call ends as `failed`. So it does
where somebody else changed meanwhile what an issue, a pull request or a comment
said and the call would replace. A new call then sees how things stand.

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
