#!/bin/bash
# SPDX-License-Identifier: MPL-2.0
# Run as the terminal owner. Never replace rustup's cargo executable.
set -euo pipefail
umask 077
[[ $EUID -ne 0 ]] || { echo "Run this as the terminal owner" >&2; exit 1; }
home="$HOME/.local/share/beamcraft-dispatch"
system="/Library/Application Support/BeamCraft/Dispatcher"
# Expand HOME only in the terminal that reads this line.
# shellcheck disable=SC2016
hook='[ ! -r "$HOME/.local/share/beamcraft-dispatch/path.sh" ] || . "$HOME/.local/share/beamcraft-dispatch/path.sh" # BeamCraft dispatcher'
zsh=${ZDOTDIR:-$HOME}/.zshrc
login=$HOME/.profile
for profile in "$HOME/.bash_profile" "$HOME/.bash_login"; do
    if [[ -f $profile ]]; then login=$profile; break; fi
done
remove_hook() {
    local file=$1 tmp
    if [[ -f $file ]] && grep -Fxq "$hook" "$file"; then
        mkdir -p "$home"
        tmp=$(mktemp "$home/shell.XXXXXXXX")
        awk -v hook="$hook" '$0 != hook' "$file" > "$tmp"
        cat "$tmp" > "$file"
        rm -f "$tmp"
    fi
}
case "${1:-status}" in
    install)
        "$system/beamcraft-test-gate" mac-dispatch status
        mkdir -p "$home/bin" "$(dirname "$zsh")"
        install -m 700 "$(dirname "$0")/cargo" "$home/bin/cargo"
        cat > "$home/path.sh" <<'ENV'
case "$PATH" in
    "$HOME/.local/share/beamcraft-dispatch/bin:"*) ;;
    *) export PATH="$HOME/.local/share/beamcraft-dispatch/bin:$PATH" ;;
esac
ENV
        for file in "$zsh" "$HOME/.bashrc" "$login"; do
            # A later Rust installation may have put cargo ahead of us.
            if [[ ! -f $file || $(tail -n 1 "$file") != "$hook" ]]; then
                remove_hook "$file"
                if [[ -s $file && -n $(tail -c 1 "$file") ]]; then printf '\n' >> "$file"; fi
                printf '%s\n' "$hook" >> "$file"
            fi
        done
        echo "Open a new terminal or source \"$home/path.sh\"."
        ;;
    status)
        if [[ -x $home/bin/cargo ]]; then
            echo "Terminal hook installed. Current cargo is $(command -v cargo || :)"
        else
            echo "Terminal hook absent"
        fi
        if [[ -f $system/enabled ]]; then
            "$system/beamcraft-test-gate" mac-dispatch status
        else
            echo 'System dispatcher off'
        fi
        ;;
    uninstall)
        for file in "$zsh" "$HOME/.bashrc" "$HOME/.bash_profile" "$HOME/.bash_login" "$HOME/.profile"; do
            remove_hook "$file"
        done
        rm -f "$home/bin/cargo" "$home/path.sh"
        echo 'Open a new terminal to clear the shell command cache.'
        ;;
    *) echo "Usage: bash terminal.sh install|status|uninstall" >&2; exit 2 ;;
esac
