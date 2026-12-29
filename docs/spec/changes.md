# What changes in other services

Some services Gate connects are not chats: things change in them, such as an
issue, a task or a note. What changes there arrives in the same queue as what
is [said](conversation.md), as an arrival of the kind `change`.

## What it counts for

Nothing in a change is the person's words, not even where their own account
made it. No run is opened for one, and nothing said in one supports a request.

Gate acts in such a service with the person's own key, so that what it does
there is done in their name. What it did for a request is marked as its `own`, by what
the item holds and not only by when it was changed.

Where somebody else changed the item too, before Gate, after it or in the same
moment, and the service shows both as one change, that change is not marked:
better that Akasha looks at something Gate did than that it passes over what
others did. The same holds when Gate cannot tell, such as when it could not look
at the item afterwards, or was restarted before it knew how a request ended.

ClickUp and Slite can say later that an item was updated though nothing in it is
new. While all in it is as Gate left it, that is no news, also after a restart.
Whatever else is different arrives without the mark, even where Gate knows
nothing of what it means. For GitHub every such notice arrives, since it can
tell of what the issue itself does not show.

What the service does not show in the item can still go unnoticed in the moment
in which Gate changes it, and so can what others write into the very field that
Gate is replacing. On GitHub the same goes for what others change within seconds
after Gate opened an issue or commented on it.

## What arrives

What was there when the account was connected is no news. From then on Gate asks
the service again and again, about once a minute, and hands over what it finds
new, each thing once. After a time in which Gate did not run or could not reach
the service, it goes on from where it was. Only where that is more than Gate
takes at once, a `gap` tells for what time something is missing.

Between two looks Gate sees what is new and how the item stands now, not every
step in between. A comment that is edited or removed later is not reported.

A [rule](rules.md) that says `never` to reading a place, or for something the place
lies in, keeps what changes there from Akasha too, what already waits included.

## The fields

It has `id`, `kind`, `account`, `arrived` and `at` as every arrival has, and the
fields below. The `id` of the item is made of what the service numbers things
with, and `id` of that and the name the account has in Gate. Neither ever holds
a title, another text or the name of a person or place there, so both can be
kept when the texts are erased.


| Field | Value |
| --- | --- |
| `service` | The kind of the account, such as `github` |
| `what` | `created`, `commented`, `reviewed`, `approved` or `changes_requested` for what a review came to, or `changed` for everything else |
| `item` | What it happened to, below |
| `place` | `id` and `name` of what the item lies in and a rule can name |
| `user`, `user_name` | Who did it, or null where the service does not say |
| `by` | Whose account did it: `person`, `other`, or null when a program did or nobody can tell. A program can use the person's account too, so this gives nothing any weight |
| `text` | What was written: the comment, or the description of a new item. Empty where nothing was |
| `cut` | True when `text` is only the beginning of it |
| `link` | Where to look at it, or null |
| `for_person` | True when the service says that it is meant for the person, such as a mention, an assignment or a wish for their review |
| `reason` | The service's own word for why it tells the person, or null |
| `person`, `direct` | Always false |
| `own` | There only when Gate did it: the number of the request |
| `about` | The `request` and `subject`, when Gate made the item for a request |

There is no `conversation`, and there are none of the fields that name a place
in a chat.

An `item` has:

| Field | Value |
| --- | --- |
| `id` | Names it within the account, and stays |
| `kind` | Such as `issue`, `pull_request`, `task` or `note` |
| `name` | What people call it by, such as `acme/press#12`, or null |
| `title` | Its title |
| `state` | The service's word for where it stands, or null |
| `closed` | Whether it is done with, or null where that means nothing |
| `assignees` | A list of `id`, `name` and `is_the_person` |
| `due` | When it is due, or null: always an RFC 3339 time in UTC, such as `2027-01-08T03:00:00Z`. A day without a time comes as a moment of that day where whoever set it was, and cannot be told from a time |
| `link` | Where to look at it, or null |

The item is as Gate found it when it looked, which can be later than `at`.
Services can add words for `what` and for the `kind` of an item. Treat one you
do not know as `changed` and as some item.
