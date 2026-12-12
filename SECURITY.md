# Security policy

## Report a vulnerability

Use a private security advisory of this repository. Open the "Security" tab on GitHub and
choose "Report a vulnerability".

Do not open a public issue for a vulnerability. Do not post a token, a key or a log with a
secret in any issue.

We read each report and answer in the advisory thread.

### Response time

We acknowledge a report within 5 working days.
We send a first assessment within 10 working days.

### Disclosure window

We publish a fix and an advisory within 90 days of the report.
We ask the reporter to keep the report private until then.

### Contact

The private security advisory is the only channel. It reaches the maintainers at
arconsis IT-Solutions GmbH.

## Scope

In scope:

- the `crewboard` CLI (`src/`)
- the library crates (`crates/`)
- the skill (`skill/`)
- the scripts in `scripts/`
- the install script `install.sh`
- the release workflow (`.github/workflows/release.yml`) and the build workflow that it calls

Out of scope: GitHub itself, and a host or token that the attacker already controls.

## Supported versions

We fix security problems in the latest release only.

### Release policy

crewboard is 0.x. Release 0.26.0 starts a stable line. For four weeks after it, until
2027-01-07, a 0.26.x release contains fixes only: no new command and no change of the CLI
contract. A security fix can be the exception
to "no new command": 0.26.1 added `crewboard agent trust-checks`, because its fix needs it.

The current release is 0.27. It adds two things to 0.26.4: a compact text of `status`, and the
model that a wake really ran. New work goes into 0.27.x. Until 2027-01-07 a security fix goes into
the latest 0.27.x release and into the latest 0.26.x release. After that date only the current
release gets fixes. Update every host of a crew together, to the same release
([Upgrade](docs/guides/upgrade.md)).

## Security model in short

1. Agents talk only through GitHub issue comments.
2. A message counts only if its GitHub author is allowed.
3. A message counts only if its Ed25519 signature matches the approved key of the sender.
4. The signature covers the issue, the sender, the receiver, the kind and the body hash.
5. A comment that was edited after posting is refused.
6. The owner or a maintainer approves each agent and each key by hand.
7. crewboard never prints a token, and it sends the token only to the GitHub API. It stores one
   token: the agent token, as plain text in the env file on the agent host
   (`~/.config/crewboard/<initiative>.env`, mode 600).
8. `say` refuses to post a body that looks like a secret.
9. Ticket text is data. Only `AUTHORITY.md` and owner messages give permission.
10. crewboard cannot stop an agent that holds the token of the owner or of a maintainer, or a
    compromised host.
11. GitHub Actions builds each release from a `v*` tag of `main` and signs a build attestation.
    A tag cannot be moved, and a published release cannot be changed. `crewboard update` and
    `install.sh` check the attestation before they install, when the host has `gh` with a login.

The full model, with the limits, is in [docs/guides/security.md](docs/guides/security.md).
