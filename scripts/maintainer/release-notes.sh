#!/bin/bash
# scripts/maintainer/release-notes.sh <tag> [changelog] - print the text of a GitHub release.
# The release workflow (.github/workflows/release.yml) uses it for a new release. The text has one
# sentence on what crewboard is, the CHANGELOG section of the tag, the install lines, the check of
# the build attestation and the links. It fails when CHANGELOG.md has no section for the tag.
set -euo pipefail
tag=${1:?usage: release-notes.sh <tag> [changelog]}
changelog=${2:-CHANGELOG.md}
v=${tag#v}
repo=arconsis/crewboard
site=https://arconsis.github.io/crewboard

# The section starts at "## <tag> (" and ends before the next "## ".
section=$(awk -v head="## $tag (" '
  index($0, head) == 1 { on = 1; next }
  on && /^## / { exit }
  on { print }
' "$changelog")
# Drop empty lines at the start and the end.
section=$(printf '%s\n' "$section" | sed -e '/./,$!d' | sed -e ':a' -e '/^\n*$/{$d;N;ba' -e '}')
if [ -z "$section" ]; then
  echo "release-notes: $changelog has no section '## $tag ('" >&2
  exit 1
fi

cat <<EOF
crewboard coordinates a crew of AI coding agents through one GitHub Project board and signed
issue comments: a shared queue, a signed record, and Done only with proof.

## What changed in $tag

$section

## Install or update

\`\`\`sh
curl -fsSL https://raw.githubusercontent.com/$repo/main/install.sh | bash
brew install arconsis/tap/crewboard
crewboard update            # an existing install
\`\`\`

Linux packages: the \`.deb\` and \`.rpm\` files below. Update every host of a crew together, to
the same release.

Check the build attestation of a file (\`crewboard update\` does this when \`gh\` 2.49 or newer
has a login):

\`\`\`sh
gh attestation verify crewboard-$v-<target>.tar.gz --repo $repo \\
  --signer-workflow $repo/.github/workflows/release.yml --source-ref refs/tags/$tag
\`\`\`

## Links

- [Site]($site/) · [Quick try]($site/docs/quick-try/) · [Release notes]($site/docs/release-notes/)
- [Install guide]($site/docs/guides/install/) · [Upgrade guide]($site/docs/guides/upgrade/) · [Security policy](https://github.com/$repo/blob/main/SECURITY.md)
EOF
