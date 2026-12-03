#!/bin/sh
#MISE description="Press the Tab key after `verctl ` in a shell with mise activated"
#USAGE arg "<shell>" help="bash, zsh or fish"
# The shell runs in tmux, a real pseudo-terminal.
# Its rc files come from a temporary folder, so only `mise activate` loads.
# The first Tab must list the verbs of `verctl completion`.
# mise generates that list from the installed release.
#
# bash lists an ambiguous completion on a second Tab only.
# Its inputrc therefore turns on the readline option for an ambiguous list,
# and each shell is checked on its first Tab.
set -eu

project=${CONSUMER_DIR:-${RUNNER_TEMP:-${TMPDIR:-/tmp}}/consumer}
rc=$(mktemp -d)
# shellcheck disable=SC2154 # mise populates usage_shell from #USAGE
session=tab-$usage_shell
mise=$(command -v mise)
bash=bash
if [ "$(uname -s)" = Darwin ]; then
  bash=$(brew --prefix)/bin/bash
fi

case "$usage_shell" in
  bash)
    # shellcheck disable=SC2016 # written verbatim into rc file for the subshell
    printf 'eval "$(%s activate bash)"\nPS1="$ "\n' "$mise" >"$rc/bashrc"
    printf 'set show-all-if-ambiguous on\n' >"$rc/inputrc"
    shell="env INPUTRC=$rc/inputrc $bash --noprofile --rcfile $rc/bashrc -i"
    ;;
  zsh)
    # shellcheck disable=SC2016 # written verbatim into rc file for the subshell
    printf 'eval "$(%s activate zsh)"\nPS1="$ "\n' "$mise" >"$rc/.zshrc"
    shell="env ZDOTDIR=$rc zsh -d -i"
    ;;
  fish)
    mkdir "$rc/fish"
    printf '%s activate fish | source\n' "$mise" >"$rc/fish/config.fish"
    shell="env XDG_CONFIG_HOME=$rc fish -i"
    ;;
  *)
    echo "✘ unknown shell $usage_shell" >&2
    exit 2
    ;;
esac

cleanup() {
  tmux kill-session -t "$session" 2>/dev/null || true
  rm -rf "$rc"
}
trap cleanup EXIT

screen() {
  tmux capture-pane -p -t "$session"
}

wait_for() {
  seconds=0
  while [ "$seconds" -lt "$2" ]; do
    if screen | grep -q -E "$1"; then
      return 0
    fi
    sleep 1
    seconds=$((seconds + 1))
  done
  return 1
}

export TERM=xterm-256color
tmux -f /dev/null new-session -d -s "$session" -x 160 -y 50 -c "$project" "$shell"

# The marker is split in the typed line, so only the shell's output matches.
tmux send-keys -t "$session" "printf '%s\\n' READ''Y" Enter
if ! wait_for '^READY$' 60; then
  echo "✘ $usage_shell showed no prompt" >&2
  screen >&2
  exit 1
fi

tmux send-keys -t "$session" 'verctl ' Tab
if ! wait_for 'status' 30; then
  echo "✘ the first Tab in $usage_shell listed no verb" >&2
  screen >&2
  exit 1
fi

if ! screen | grep -q -w release; then
  echo "✘ the TAB in $usage_shell lists no release verb" >&2
  screen >&2
  exit 1
fi
screen
echo "✔ the first Tab in $usage_shell lists the verbs"
