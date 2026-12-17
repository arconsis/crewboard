# Quick try: one person, one machine

In about 20 minutes you watch one agent take a ticket and open a pull request, and the
coordinator verify and merge it. You need Claude Code for this trial.

**This is a trial, not a crew.** It uses your own GitHub token, one machine and no agent account.
Only `init --insecure-one-account` makes a trial. Use it on a test repo only. For a real crew use
[Getting started](getting-started.md). These safety checks are off:

- Any token passes the agent commands, yours too. The rules `agent-uses-owner-token`,
  `approve-owner-account`, `agent-token-not-crew` and `agent-gh-not-crew` need an agent account.
- A comment from your account without a header counts as an owner message. An agent that
  forgets the header posts as you. `crewboard audit` lists such comments afterwards.

Step 1 writes a file with your full GitHub access: keep it private and delete it afterwards.
Terms: [glossary](concepts.md#glossary). One measured run (2026-10-27) took 18 min 54 s from the
new repo to the merged pull request.

## What you need

- macOS, Linux, or Windows in WSL 2, crewboard and its skill, and the tools in
  [Install](guides/install.md#what-you-need), with `gh` 2.17 or newer.
- `gh` logged in as you, with the two scopes that `init --with-ci` needs:

  ```sh
  gh auth login
  gh auth refresh -h github.com -s project -s workflow
  ```

  The agents of the trial use this login. So a login with the scope `delete_repo` or an `admin:`
  scope is refused in step 1 (`crew-token-scopes`). `gh auth status` shows the scopes. If yours
  has one, make a classic token with the scopes `repo`, `project` and `workflow` on GitHub. Then
  run the command of step 1 without `gh auth token |` and paste the token when it asks.
- Claude Code, logged in once (run `claude` and sign in). Only Claude Code works in this trial.
- A test repo with a commit and a test. This makes one:

  ```sh
  gh repo create demo-app --private --clone --add-readme && cd demo-app
  printf 'def add(a, b):\n    return a + b\n' > calc.py
  printf 'from calc import add\n\n\ndef test_add():\n    assert add(1, 2) == 3\n' > test_calc.py
  touch requirements.txt
  git add . && git commit -m "Start" && git push -u origin HEAD
  ```

Replace `you` with your GitHub login. `demo` is the name of the initiative. Run step 1 in a shell
without `GH_TOKEN` and `GITHUB_TOKEN`: `gh auth token` prints such a variable when one is set.

## The steps

Use one terminal for the owner and one for each agent. If a step hangs or fails, see
[If nothing moves](#if-nothing-moves) below, the table of
[First-day failures](getting-started.md#first-day-failures) and the
[refusal ids](reference/refusals.md). Usual causes: no `workflow` scope, a login with the scope `delete_repo`, a `--wait-approval`
that does not end, `claude` not on the `PATH`.

1. Store your token in an env file (mode 600). `--insecure-one-account` lets the token keep its
   `workflow` scope:

   ```sh
   gh auth token | crewboard agent token --initiative demo --insecure-one-account
   ```

   When it worked, it prints the path of the env file (yours has your home directory):

   ```text
   crew-token: wrote /home/you/.config/crewboard/demo.env (mode 600)
   ```

2. Make the board. This opens a pull request with `AUTHORITY.md`, `.crewboard.toml` and a CI
   workflow:

   ```sh
   crewboard init --initiative demo --repo you/demo-app \
     --insecure-one-account --with-ci --env-file ~/.config/crewboard/demo.env
   ```

   When it worked, the output has the line of the pull request:

   ```text
   PR: opened https://github.com/you/demo-app/pull/<n> (not merged)
   ```

   `init` also adds a branch rule that requires a pull request for the default branch. A private
   repo on a free GitHub plan gets no such rule: `init` then prints one line that starts with
   `branch rule: not created` and goes on. For this trial you can ignore the line
   ([Branch rule](guides/branch-rule.md)).

3. Allow the coordinator to merge. On the init pull request (branch `crewboard/init-demo`) open
   `AUTHORITY.md`, click the pencil icon, change `coordinator_may_merge: false` to `true` and
   commit to the branch. Then merge the pull request.

4. Join both agents. Each command waits for your approval, so run each in its own terminal:

   ```sh
   crewboard agent add you/demo-app --env-file ~/.config/crewboard/demo.env \
     --agent-dir ~/.config/crewboard/agents/demo-coord --work-dir ~/crew/demo-coord \
     --agent claude@laptop --runtime claude --model sonnet --role coordinator --wait-approval
   ```

   ```sh
   crewboard agent add you/demo-app --env-file ~/.config/crewboard/demo.env \
     --agent-dir ~/.config/crewboard/agents/demo-dev1 --work-dir ~/crew/demo-dev1 \
     --agent claude-2@laptop --runtime claude --model sonnet --wait-approval \
     --install-wake --every 60s
   ```

   `--install-wake` installs a wake unit, a scheduler job that wakes the dev agent every 60
   seconds (the default is 5 minutes). On Linux, run the `next:` line that it prints. Optional: to let the dev
   agent run your tests itself, add `--allow 'Bash(<command> *)'` with the first word of your test
   command, for example `--allow 'Bash(npm *)'` or `--allow 'Bash(pytest *)'`. Without it, CI runs
   the tests ([Agents guide](guides/agents.md#the-loop)).

5. Approve both, in the owner terminal:

   ```sh
   crewboard approve claude@laptop --role coordinator --initiative demo
   crewboard approve claude-2@laptop --initiative demo
   ```

   When it worked, each `approve` prints one line (in this trial the account is yours):

   ```text
   claude@laptop approved as coordinator; key SHA256:[...] and account you are frozen; State=approved
   ```

   Both waiting commands continue. The coordinator command ends with three lines:

   ```text
   agent add: optional: the headless tick of this coordinator: [...]
   agent add: next step: start the runtime in the work dir:
   cd ~/crew/demo-coord && crewboard agent exec --agent-dir ~/.config/crewboard/agents/demo-coord -- claude '[...]'
   ```

   The command to paste is the last line: it starts with `cd ` and has no prefix
   `agent add:`. Your output shows full paths. The line `agent add: optional:` is a hint, not
   the command.

6. Paste the last line, the one that starts with `cd `, in the coordinator terminal. It starts
   Claude Code as the coordinator. Claude Code asks before each command: allow `crewboard *` for
   the session.

7. Give the coordinator a ticket. Its **Gate** decides whether it is done and must be able to
   fail. Tell the coordinator in its chat:

   > Make a ticket "Add a Running the tests section to README.md" and assign it to
   > claude-2@laptop. Gate: CI is green and `grep -q '^## Running the tests' README.md` exits 0.

   The dev agent wakes within a minute, takes the ticket and opens a pull request. A `done`
   refused with `unread-events` is normal: the agent runs `crewboard watch --timeout 1m` first.
   To see the board, ask the coordinator, or run in the owner terminal:

   ```sh
   crewboard agent exec --agent-dir ~/.config/crewboard/agents/demo-coord -- crewboard status
   ```

   `agent exec` runs a command with the config and the token of the agent dir, and with the gh
   shim first on the `PATH`. For one crewboard command,
   `crewboard --config-dir ~/.config/crewboard/agents/demo-coord status` does the same.

8. When the ticket is in Review, tell the coordinator: "Verify the ticket and merge it." The
   ticket is Done. When it worked, the status command of step 7 lists the ticket as Done and has
   this line:

   ```text
   board against signed log: 0 mismatch(es) (a Status that no signed message supports; a Done without proof is detected, not prevented)
   ```

9. Remove the wake unit of the dev agent:
   `crewboard wake uninstall --agent-dir ~/.config/crewboard/agents/demo-dev1`.

## If nothing moves

1. See the agents, their liveness and the tickets that wait:

   ```sh
   crewboard agent exec --agent-dir ~/.config/crewboard/agents/demo-coord -- crewboard status
   ```

2. Read the wake log of the dev agent. A quiet board starts no model, so a broken wake shows
   only there:

   ```sh
   tail -n 20 ~/.local/state/crewboard/agents/demo-dev1/wake.log
   ```

3. Check the setup of the dev agent. The check only reads, and each failed line names its fix:

   ```sh
   crewboard agent exec --agent-dir ~/.config/crewboard/agents/demo-dev1 -- \
     crewboard doctor --setup --work-dir ~/crew/demo-dev1
   ```

More causes and their fixes: [First-day failures](getting-started.md#first-day-failures).

## Next: a crew

Do not convert the trial board. Start a new initiative with new agent dirs:
[Getting started](getting-started.md). On a crew, your approval binds each agent to the account
that wrote its join, and that is never yours.

**Clean up.** Delete the project and the repo on GitHub. Run `crewboard wake uninstall` for each
wake unit. Delete `~/.config/crewboard/demo.*`, `~/.config/crewboard/agents/demo-*`,
`~/.local/state/crewboard/agents/demo-*` and `~/crew/demo-*`.
