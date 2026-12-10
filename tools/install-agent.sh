#!/usr/bin/env bash
# tools/install-agent.sh — dmctl on the PATH and the Debug Mate skill for coding agents.
#
#   tools/install-agent.sh              # install (symlinks into this checkout: a git pull updates them)
#   tools/install-agent.sh --uninstall  # remove those symlinks
#
# - $BIN_DIR/dmctl (default ~/.local/bin) → tools/dmctl.py (a uv script: needs uv);
# - its bash tab completion (`dmctl completion bash`, generated from its commands) into
#   ~/.local/share/bash-completion/completions/dmctl (bash-completion loads it on the first Tab);
# - the skill skills/debug-mate → ~/.claude/skills/debug-mate (Claude Code) and
#   ~/.config/opencode/skills/debug-mate (opencode), for those of them that are installed.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_DIR="${BIN_DIR:-$HOME/.local/bin}"
SKILL_DIRS=("$HOME/.claude/skills" "$HOME/.config/opencode/skills")
COMPLETION="${XDG_DATA_HOME:-$HOME/.local/share}/bash-completion/completions/dmctl"

if [ "${1:-}" = "--uninstall" ]; then
  for link in "$BIN_DIR/dmctl" "${SKILL_DIRS[@]/%//debug-mate}"; do
    if [ -L "$link" ] && [[ "$(readlink "$link")" == "$ROOT"/* ]]; then
      rm "$link"
      echo "removed $link"
    fi
  done
  if [ -f "$COMPLETION" ] && grep -q '^# dmctl tab completion' "$COMPLETION"; then
    rm "$COMPLETION"
    echo "removed $COMPLETION"
  fi
  exit 0
fi

command -v uv >/dev/null || echo "note: uv is not installed — dmctl needs it (https://docs.astral.sh/uv/)" >&2
mkdir -p "$BIN_DIR"
ln -sfn "$ROOT/tools/dmctl.py" "$BIN_DIR/dmctl"
echo "dmctl → $BIN_DIR/dmctl"
# a generated file, not a link: rerun this script after a pull that changed the commands
if command -v uv >/dev/null && mkdir -p "$(dirname "$COMPLETION")" &&
  "$ROOT/tools/dmctl.py" completion bash >"$COMPLETION.tmp"; then
  mv "$COMPLETION.tmp" "$COMPLETION"
  echo "bash completion → $COMPLETION (zsh: eval \"\$(dmctl completion zsh)\" in ~/.zshrc)"
else
  rm -f "$COMPLETION.tmp"
fi
for dir in "${SKILL_DIRS[@]}"; do
  [ -d "$(dirname "$dir")" ] || continue # that agent is not installed
  mkdir -p "$dir"
  ln -sfn "$ROOT/skills/debug-mate" "$dir/debug-mate"
  echo "skill → $dir/debug-mate"
done
case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *) echo "note: $BIN_DIR is not on PATH" >&2 ;;
esac
