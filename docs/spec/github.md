# GitHub

An account of the kind `github` acts with a token of the person's own. What
Gate does there appears in their name, and every request says so.

## The token

It is a personal access token (classic) with the scope `repo`. GitHub shows
notifications to no other kind. Such a token could do far more than Gate
offers: Gate has no code to merge, push, release or delete anything, and an
action it has no code for is refused.

## What can be done

An assistant can read the person's notifications, repositories, issues, pull
requests and what was said below them, and search among them. With consent it
can open and edit issues, close them and open them again, comment on issues
and pull requests, and change their labels and assignees. Only the comment can
go out with a text of the person's own.

All of this counts as reaching others and as final. Who sees a private
repository is looked up where the person may write; elsewhere it is unknown.
For a public one, `reach` says that it is open to everyone and counts nobody.
Labels nobody made yet and people who cannot be assigned are refused before
anything is asked, because GitHub would invent or drop them without a word.
The title and description of an issue are only replaced while they are still
those the person saw.

Where the answer to a new issue or a comment is lost, Gate only takes one for its
own if it saw before sending that the person had not written the same themselves.
After a stop it cannot know that, and the request stays `unknown`.

A rule names a repository, such as `acme/press`, or an owner, such as `acme`.
`ask` and `never` for an owner hold for each of its repositories.

## What arrives

The person's GitHub notifications decide what [arrives](changes.md): what
they do not watch and are not part of does not, and neither does what they
turned off there. For an issue or a pull request Gate hands over what is new
in it, for anything else what the notification says. `for_person` is true for
a mention, also of a team, an assignment, and a wish for a review or an
approval.

A rule that says `never` for `issue.get` in a place keeps what changes there
from Akasha too.
