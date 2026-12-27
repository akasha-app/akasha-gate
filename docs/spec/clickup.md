# ClickUp

An account of the kind `clickup` acts with a token of the person's own. What
Gate does there appears in their name, and every request says so.

## The token

It is a personal API token. ClickUp gives it everything the person may do. Gate
has no code to delete anything, to move a task or to change a space, a folder or
a list, and an action it has no code for is refused.

## What can be done

An assistant can read where tasks lie, who is there, the tasks themselves and
what was said about them. ClickUp offers no search for words. With consent it can
make a task, change its title, description, status, assignees and dates, and
comment on it. Only the comment can go out with a text of the person's own.

All of this counts as reaching others and as final. Who sees a list is only
known in a space that is open to the whole workspace; elsewhere `reach` is
unknown. `notifies` names those who are assigned to a task or watch it, and says
so when it has a public link. A status the list does not have and people who are
not in the workspace are refused before anything is asked. The title and
description of a task are only replaced while they are still those the person
saw, and nothing is done to a task that was moved meanwhile.

A rule names a list, a folder or a space by its path, such as
`Studio/Orders/Paper`, or a workspace by its name. Where two have the same name,
only the ID that `places.list` shows will do. `ask` and `never` hold for all that
lies within, and for a task that is shown in more than one list, those of each.

## What arrives

Every task the person can see counts, not only their own. What is new in one
[arrives](changes.md): the task itself, comments, and that it stands another way
now. ClickUp does not say who changed a task. `for_person` is true where the
person is assigned to the task, mentioned in a comment or assigned to one. Where
a task is due on a day without a time, ClickUp gives 4 in the morning where
whoever set it was.

Replies are looked for below the latest comments of a task only. One below an
older comment does not arrive.

A rule that says `never` for `task.get` in a place keeps what changes there from
Akasha too.
