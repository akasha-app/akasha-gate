# Trying GitHub for the first time

Gate's way to GitHub was built from documentation and a stand-in, and tried with
the real one only by hand. This leads through such a trial: what to do, what
should be seen, and what it means if it is not. It takes about half an hour, and
for the last check a night. Write down what was seen at each check; the answers
belong in the head of `crates/connector-github/src/lib.rs`.

Everything that writes happens in a repository made for it. **The token still opens
every repository of yours**, so type only what stands here, and answer `yes` only
when what is shown is what you typed.

## Get ready

1. Make a **private** repository for this alone, with a README. In what follows it
   is `rin/gate-trial`: put your own name in its place everywhere. On its page, set
   *Watch* to *All Activity*. On your own page, *Projects*, make a **private** board
   from the template *Board*. The number in its address goes in the place of `4`.
2. On <https://github.com/settings/developers>, *OAuth Apps*, *New OAuth App*:

   | Field | Value |
   | --- | --- |
   | Application name | anything, such as `Gate trial` |
   | Homepage URL | `http://localhost:4175` |
   | Authorization callback URL | `http://localhost:4175/github` |
   | Enable Device Flow | leave it off |
   | Expire user access tokens | leave it on, so that check 9 can be made |

   Then *Generate a new client secret*, and leave the page open: the secret is
   shown once.
3. In a checkout of this repository, run

   ```sh
   nix develop -c cargo run --example try-github
   ```

   It is a Gate of its own that keeps everything in a temporary folder and forgets
   it at the end. It asks you before everything that is not known to only read.

The callback address is where GitHub sends the browser. For
[the command](spec/command.md#connecting) it is the address you give to `set-up`,
such as `http://localhost:4174/github`, where nothing has to listen. For a program
with a page, such as Akasha, it is the page that program names. The app takes one
such address, so change it there when you go from one to the other.

## Connect

**Check 1: does the server take a token of such an app, and does the token read
notifications?** Open <http://localhost:4175/github>, enter the client ID and the
secret, and authorize the app. GitHub should name your app and ask for access to
repositories and projects.

The page should say *Connected*. Otherwise it names why:

| It says | It means |
| --- | --- |
| `incorrect_client_credentials` | The ID or the secret was mistyped |
| `bad_verification_code` | The code was used or is too old. Begin again |
| GitHub's own page speaks of the `redirect_uri` | The callback address of the app is not the one above |
| `incomplete_answer` | GitHub gave the tokens in another way than its documentation says |
| `permissions are missing: repo` | GitHub gave the app less than Gate asked for |
| *Connected*, but `projects_list` in check 3 says `missing_permission` | The same, for boards |
| `the service refused (forbidden)` or `(not_found)` | The token does not read notifications. Signing in with an app cannot work, only a token made by hand |
| `mcp_unauthorized` or `mcp_forbidden` | The MCP server does not take a token of such an app. The same |
| `could not be reached` | The network, or an answer Gate does not understand. Try once more; if it stays, the protocol differs from what was built |

If signing in cannot work, write that down, and connect another time with a token
made by hand and the command to see whether that does.

## Read

Type each line at the terminal. Nothing here changes anything, and nothing should
be asked. If a question comes, answer `no`: Gate then does not know the tool any
more.

**Check 2: are the tools there that Gate knows, as it knows them?**

```text
tools
```

There should be about 50, `projects_get`, `projects_list` and `projects_write` among
them. If these are missing, or most others are, the server reads the list of toolsets
that Gate asks for in another way than its source says. Every tool with `true` or `false` is known. One with `null`
is new or looks otherwise than when Gate was built. Write down each `null`. A few do
no harm: a hook sees that nothing is known of them. If most are `null`, or those
used below are, the table in `crates/connector-github/src/tools.rs` has to follow
GitHub first; stop here.

**Check 3: do they read?**

```text
get_me
get_file_contents {"owner":"rin","repo":"gate-trial","path":"README.md"}
list_issues {"owner":"rin","repo":"gate-trial"}
search_issues {"query":"is:open author:@me"}
projects_list {"method":"list_project_fields","owner":"rin","owner_type":"user","project_number":4}
```

Each should answer with `done` and an `answer`: you, the README, no issue, issues of
yours anywhere, and the fields of the board with *Status* among them. `unknown_target` means that the token does not see the
repository. `is_error` comes with GitHub's own reason. `service_unreachable` for one
whose list came in check 2 means that the server refuses how Gate sends the call.

## Write in the test repository

From here on Gate asks. Compare what it shows with what you typed: `arguments` has to
hold all of it, `known.targets` your repository, and `known.reach` nobody but
those you let in. Then type `yes`.

**Check 4: is a new issue known again?**

```text
issue_write {"method":"create","owner":"rin","repo":"gate-trial","title":"Paper","body":"Order more"}
```

It should end as `done`, and the issue should be on GitHub under your name. Take its
number for `1` in what follows. Now wait for two minutes. GitHub may say nothing of
what you did yourself, and then nothing arrives. If a line `ARRIVED` comes for it, it
has to name a `call`. With `call null` Gate took its own doing for news: the id the
tool gives is not the one REST gives. `unknown` instead of `done` means that Gate
did not understand the answer.

**Check 5: is a comment known again, and a change?** Each time look at GitHub, and wait for
two minutes:

```text
add_issue_comment {"owner":"rin","repo":"gate-trial","issue_number":1,"body":"Take 90 g"}
issue_write {"method":"update","owner":"rin","repo":"gate-trial","issue_number":1,"title":"Thin paper"}
issue_write {"method":"update","owner":"rin","repo":"gate-trial","issue_number":1,"state":"closed","state_reason":"completed"}
```

Whatever arrives has to name a `call`, as in check 4.

**Check 6: what of your own comes as news?** On GitHub itself, open another issue in the
repository and comment on it. Wait for two minutes. It is fine either way: nothing
arrives, or it does with `by "person"` and `call null`. Write down which. Something
arriving with a `call` would be wrong.

If you can, let somebody else comment there, or use a second account of yours you
let in. That should arrive within two minutes with `by "other"`. If it does not,
though GitHub shows the notification, the token does not see them all.

**Check 7: does a board change, and only that one?** With the number of the issue of
check 4:

```text
projects_write {"method":"add_project_item","owner":"rin","owner_type":"user","project_number":4,"item_type":"issue","item_owner":"rin","item_repo":"gate-trial","issue_number":1}
projects_write {"method":"update_project_item","owner":"rin","owner_type":"user","project_number":4,"item_owner":"rin","item_repo":"gate-trial","issue_number":1,"updated_field":{"name":"Status","value":"Done"}}
```

`known.targets` has to hold the board alone, by its name, and the second has to show the
title of the issue under *Now called*. Both should end as `done`, and the issue should
stand under *Done* on the board. `unknown_target` for a board that is there means that
the token does not see it.

Wait for two minutes. A line `ARRIVED` should come for the item with `added`, naming a
`call`. If the board sets a *Status* by itself, another may come without one. Then drag
the item to *Todo* on GitHub: within two minutes a line with `changed` and the state
*Todo* should arrive, with `call null`. If it names a `call`, or none arrives, write that
down.

**Check 8: does a refusal say so?** Ask for something that cannot be:

```text
merge_pull_request {"owner":"rin","repo":"gate-trial","pullNumber":1}
```

It is an issue and no pull request. It should end as `failed` with `not_found`, or with
another code, and nothing changed. `unknown` is safe as well, and says that the text of
the server's errors is not as it was read in its source. `done` would be wrong.

## Leave it running for a night

**Check 9: does Gate renew its token?** The token ends after eight hours. Leave the
program running for longer than that, on a computer that does not sleep, then type

```text
get_me
```

It should end as `done`. `sign_in_ended` means that GitHub did not renew the token, and
`unauthorized` that Gate did not know it had to. Something somebody writes after that
should still arrive, as in check 6.

## Undo it

1. Type `disconnect`, then end the program with Ctrl-D. Its folder is gone with it.
2. On <https://github.com/settings/applications>, *Authorized OAuth Apps*, revoke
   the app. That ends every token it was given.
3. On <https://github.com/settings/developers>, delete the app, unless you go on
   with it.
4. Delete the test repository, at the end of its *Settings*.
5. If you made a token by hand, delete it on <https://github.com/settings/tokens>.

To be sure, open the app's page once more: it should be in neither list.
