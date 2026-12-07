#!/usr/bin/env bash
# tools/install-agent.sh — dmctl on the PATH and the Debug Mate skill for coding agents.
#
#   tools/install-agent.sh              # install (symlinks into this checkout: a git pull updates them)
#   tools/install-agent.sh --uninstall  # remove those symlinks
#
# - $BIN_DIR/dmctl (default ~/.local/bin) → tools/dmctl.py (a uv script: needs uv);
# - the skill skills/debug-mate → ~/.claude/skills/debug-mate (Claude Code) and
#   ~/.config/opencode/skills/debug-mate (opencode), for those of them that are installed.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_DIR="${BIN_DIR:-$HOME/.local/bin}"
SKILL_DIRS=("$HOME/.claude/skills" "$HOME/.config/opencode/skills")

if [ "${1:-}" = "--uninstall" ]; then
  for link in "$BIN_DIR/dmctl" "${SKILL_DIRS[@]/%//debug-mate}"; do
    if [ -L "$link" ] && [[ "$(readlink "$link")" == "$ROOT"/* ]]; then
      rm "$link"
      echo "removed $link"
    fi
  done
  exit 0
fi

command -v uv >/dev/null || echo "note: uv is not installed — dmctl needs it (https://docs.astral.sh/uv/)" >&2
mkdir -p "$BIN_DIR"
ln -sfn "$ROOT/tools/dmctl.py" "$BIN_DIR/dmctl"
echo "dmctl → $BIN_DIR/dmctl"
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
