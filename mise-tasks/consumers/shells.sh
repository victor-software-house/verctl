#!/bin/sh
#MISE description="Install the shells and tmux the TAB check drives"
# The runner images have bash, and zsh on macOS.
# The system's package manager adds tmux, fish and, on Linux, zsh.
# Alpine also needs bash for the bash check, and binutils for readelf.
# macOS ships bash 3.2, where the first Tab lists no verb, so the bash check
# runs on the bash Homebrew installs.
set -eu

if [ -f /etc/alpine-release ]; then
  apk add --no-cache bash zsh fish tmux binutils
elif [ "$(uname -s)" = Darwin ]; then
  HOMEBREW_NO_AUTO_UPDATE=1 brew install bash tmux fish
else
  sudo apt-get update
  sudo DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends tmux zsh fish
fi
