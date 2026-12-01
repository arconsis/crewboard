# From a repeated fault to a rule

Work that comes back from a verify costs a round: hours of an agent and minutes of the
coordinator. One fault that comes back three times is a fault of the line, not of an agent.
This page says how the owner finds such a fault and makes a rule of it. crewboard counts; it
writes no rule itself.

## 1. Give each review fail a tag

The coordinator starts the note of a failed verify with one tag in brackets:

```sh
crewboard verify 12 --fail --body "[formatter] the formatter was not run on two files"
```

A tag is one word of lower-case letters, digits and `-` (at most 24). It names the kind of the
fault, not the ticket: `formatter`, `scope`, `evidence`, `gate-part`, `stale-branch`. Keep the
list short and stable; write it into the free text of `AUTHORITY.md`, so every coordinator
uses the same words. A check of the tool that fails gets its tag by itself: `check-<name>`.
A check that passes and then fails on the same commit (`check_passes`) gets `flaky-check`: the
check is the fault, not the work.

## 2. Read the section "Repeated faults"

```sh
crewboard retro --since 14d
```

The section lists each tag with three or more review fails that are rework, with the tickets.
It also shows the tags below three and the number of review fails without a tag. A high number
without a tag means that the coordinator does not tag yet.

The last section, "Suggestions", names each tag with three or more such fails on two or more
tickets and no entry in `rules:` as a `rule-candidate`. It also names a rule to look at again
and review fails without a tag. The thresholds are fixed; you decide.

## 3. Choose the cheapest rule that binds

Take the first form that fits. A rule that a tool enforces costs nothing per ticket; a
sentence in a prompt costs attention in every wake and still fails sometimes.

| The fault | The rule | Where |
|---|---|---|
| A command was not run (formatter, linter, a test target) | A check that the tool runs | `checks` in `AUTHORITY.md`, and the Gate names it ([Checks that the tool runs](../design/spec/ci.md#checks-that-the-tool-runs)) |
| A file was changed that only you should change | A protected path | `protected_paths` in `AUTHORITY.md` |
| CI did not cover the change | A CI job | the workflow of the repo (the owner route) |
| The ticket was too large or unclear | A rule for the coordinator | the free text of `AUTHORITY.md` |
| A fact about the repo that agents do not know | One line for the agents | the agent instructions of the repo |

**A rule may add a check, never a permission.** A rule against a fault makes the line
stricter: one more check, one more protected path, one more sentence for the coordinator. It
never lets an agent do more. When a fault seems to need a new permission, that is a decision of
its own, not a rule against the fault.

## 4. Make it a PR that you merge

A rule changes what agents may do, so it goes the way of every such change: a PR on
`AUTHORITY.md` or on a protected file, merged by you. In the same PR, write the rule into the
key `rules:` of `AUTHORITY.md`. `retro --draft-rules` prints a draft entry for each
`rule-candidate`, with the tag, the tickets and the dates filled in:

```sh
crewboard retro --since 30d --draft-rules > rules-draft.yaml
```

Paste the entries into the front matter. Write the day of the merge into `since` and move
`review` with it. Replace `TODO: the owner writes the rule` with the rule in one sentence: the
placeholder parses, so nothing stops a PR that still has it. The draft never copies the text
of a verify note. With no candidate, the command prints nothing. When `rules:` cannot be read,
one line on stderr says so. `rules:` holds at most 50 entries: retire a rule before you add one
over that limit. A complete entry:

```yaml
rules:
  - tag: formatter                  # the tag of the review fails that the rule answers
    since: 2026-11-20               # the UTC day the rule takes effect: the day of the merge
    review: 2026-12-20              # the day to look again
    evidence: "#41, #44, #47"       # the tickets from retro, short (at most 200 bytes)
    retire_when: "no formatter fail in 30 days"   # when you remove the rule
    rule: "checks: fmt in every Gate"             # the rule in one sentence (at most 200 bytes)
```

Each entry has all six keys. `tag` is a review tag, or `check-<name>` for a check of the tool
that failed; `since` and `review` are
days `YYYY-MM-DD`, and `review` is not before `since`. A text with `#` goes in quotes. The list
has at most 50 entries and one entry per tag. A bad entry makes the whole front matter
`authority-bad-front-matter`, as every bad key does.

Update crewboard on every host before you add `rules:`. An older version refuses the whole
front matter with `rules:` in it: every command that reads `AUTHORITY.md` stops on that host,
and it reads no `former_repos` and no `unattended_coordinator`.

The key is information only. crewboard enforces nothing from it, and it grants nothing: the
rule itself is the check, the path or the sentence that the PR adds. `rules:` records why the
rule exists, from when, and when you look again.

An agent may draft the text. An agent does not merge it, and the agent whose work failed does
not write its own rule.

## 5. Look again

`crewboard retro` has the section "Rules" when `rules:` has entries. For each rule it shows:

- the review fails of the tag that are rework, before and after the day of the rule, each with
  the number of tickets with a verify result in that time, so you see a rate and not only a
  count;
- `review due` from the review day on;
- the rule, the end and the evidence, as quoted text.

The time after is from the start of the day `since` to now. The time before has the same
length and ends at the start of `since`. With `--since`, `retro` reads only from that time,
and a window that would start earlier starts there; the line then says
`cut at the start of the read (--since)`. Run `retro` without `--since`, or with an earlier
one, to see the whole time before.

The tag should fall under three. If it does not, the rule does not bind: make it stricter or
remove it. A rule whose tag has no fail before and no fail after still shows: that is the sign
to remove it, because each rule costs attention. When you change or remove a rule, change its
entry in `rules:` in the same PR.

## Read the section "Outcome" too

A fault that no verify found shows up after the merge. The section "Outcome" of `retro` counts
the merged tickets that came back and the merged tickets that a commit of the default branch
reverts. Read the tickets of both lists: each one is a fault that the Gate did not catch, and
a candidate for a check. A ticket that names its origin (`ticket new --repairs <n>` or
`--found-during <n>`, [Origin links](../design/spec/tickets.md#origin-links)) is listed there
too, so repair work shows up even when nothing was reverted. The owner numbers say how often you had to step in and how long a
question waited for you; a long wait is a cost of the line, not of an agent.

## What this does not do

- It does not classify a fail without a tag. A model would have to read the note, and its
  answer would be a guess.
- It does not prove that a rule caused a change. One repo and a few weeks give small numbers.
- It does not write or merge a rule. `retro` suggests a candidate and prints a draft with a
  placeholder; the owner writes the rule and merges the PR.
- It does not enforce `rules:`, and it does not check that the rule of an entry exists in the
  files.
