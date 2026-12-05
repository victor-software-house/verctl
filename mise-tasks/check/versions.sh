#!/usr/bin/env bash
#MISE description="Manifest versions match the default branch outside a Version PR (using HEAD ver)"
set -euo pipefail

# verctl validates its own Version PRs with HEAD `ver` so changes to
# changelog, skill, or release-note rendering do not deadlock against the
# older published `verctl` pinned in the shared template.
exec cargo run --locked --quiet --bin ver -- check versions
