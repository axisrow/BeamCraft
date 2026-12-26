#!/bin/bash
# SPDX-License-Identifier: MPL-2.0
# Test installation and routing in a fake home. No launchctl or administrator.
set -euo pipefail
source_dir=$(cd "$(dirname "$0")/../mac" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
export HOME="$tmp/home with spaces"
unset ZDOTDIR
mkdir -p "$HOME" "$tmp/system" "$tmp/bin" "$tmp/project/apps/beamcraft-cli" "$tmp/project/tools/test-gate"
export PATH="$tmp/bin:$PATH"
for name in cargo terminal.sh; do
    sed "s|/Library/Application Support/BeamCraft/Dispatcher|$tmp/system|g" "$source_dir/$name" > "$name"
done
printf '%s\n' '#!/bin/bash' 'echo "native $*"' > bin/cargo
printf '%s\n' '#!/bin/bash' 'echo "managed $*"' > system/beamcraft-test-gate
chmod +x system/beamcraft-test-gate bin/cargo
touch project/apps/beamcraft-cli/Cargo.toml project/tools/test-gate/Cargo.toml
git -C project init -q
git -C project add .
git -C project -c user.email=test@example.invalid -c user.name=Gate -c commit.gpgsign=false commit -qm base
git -C project worktree add -q --detach "$tmp/another worktree" HEAD
echo '# Existing terminal settings' > "$HOME/.zshrc"
cp "$HOME/.zshrc" original
[[ $(bash terminal.sh status) == *'System dispatcher off'* ]]
touch system/enabled
bash terminal.sh install
bash terminal.sh install
# Reinstallation must repair a later toolchain hook without erasing it.
echo "export PATH=\"$tmp/bin:\$PATH\"" >> "$HOME/.bashrc"
cp "$HOME/.bashrc" with-hook
bash terminal.sh install
[[ $(grep -c 'BeamCraft dispatcher' "$HOME/.bashrc") == 1 ]]
[[ $(tail -n 1 "$HOME/.bashrc") == *'BeamCraft dispatcher'* ]]
[[ $(grep -c 'BeamCraft dispatcher' "$HOME/.zshrc") == 1 ]]
# shellcheck source=/dev/null
. "$HOME/.zshrc"
# A later rustup hook can still reorder PATH. Sourcing the login hook again
# must restore dispatch even if another occurrence is further down PATH.
export PATH="$tmp/bin:$PATH"
# shellcheck source=/dev/null
. "$HOME/.profile"
[[ $(cargo test) == 'native test' ]]
[[ $(cargo build --manifest-path project/Cargo.toml) == 'managed mac-dispatch cargo build --manifest-path project/Cargo.toml' ]]
[[ $(cargo -C project build --manifest-path=apps/beamcraft-cli/Cargo.toml) == 'managed mac-dispatch cargo -C project build --manifest-path=apps/beamcraft-cli/Cargo.toml' ]]
(
    cd project/apps
    [[ $(cargo +stable test --workspace) == 'managed mac-dispatch cargo +stable test --workspace' ]]
    [[ $(GIT_DIR=missing cargo test) == 'managed mac-dispatch cargo test' ]]
    [[ $(cargo fmt --all) == 'native fmt --all' ]]
    [[ $(cargo --version) == 'native --version' ]]
)
(
    cd "another worktree"
    [[ $(cargo nextest run) == 'managed mac-dispatch cargo nextest run' ]]
    mv "$tmp/system/beamcraft-test-gate" "$tmp/system/stopped"
    if cargo build 2>/dev/null; then echo "Missing dispatcher silently bypassed" >&2; exit 1; fi
)
bash terminal.sh uninstall
bash terminal.sh uninstall
cmp original "$HOME/.zshrc"
tail -n 1 with-hook | cmp - "$HOME/.bashrc"
[[ ! -e $HOME/.local/share/beamcraft-dispatch/bin/cargo ]]
echo "Terminal routing and rollback checks passed"
