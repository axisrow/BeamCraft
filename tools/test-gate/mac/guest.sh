#!/bin/bash
# SPDX-License-Identifier: MPL-2.0
# Inside the disposable macOS template only, under a standard local account.
set -euo pipefail
umask 077
export PATH="$HOME/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin"
export RUSTUP_TOOLCHAIN=1.99.1 CARGO_NET_OFFLINE=true CARGO_INCREMENTAL=0
export CARGO_BUILD_JOBS=2 BEAMCRAFT_GATE_MAX_JOBS=4
export GIT_TERMINAL_PROMPT=0 GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
unset SSH_AUTH_SOCK GITHUB_TOKEN GH_TOKEN BEAMCRAFT_THEME
[[ $(id -u) != 0 ]]

# Locate the automount independently of the guest's language.
for ((second=0; second<120; second++)); do
    for volume in /Volumes/*; do
        if [[ -f $volume/input/source.bundle && -d $volume/output ]]; then
            input=$volume/input
            output=$volume/output
            break 2
        fi
    done
    sleep 1
done
[[ -n ${output:-} ]] || exit 75
exec > "$output/guest.log" 2>&1
verdict=INCOMPLETE
# The EXIT trap covers a failed checkout or missing offline dependencies.
# shellcheck disable=SC2317
finish() {
    printf '%s\n' "$verdict" > "$output/.finished"
    mv "$output/.finished" "$output/complete"
}
trap finish EXIT
head=$(cat "$input/head")
base=$(cat "$input/base")
[[ $head =~ ^[a-f0-9]{40}$ && $base =~ ^[a-f0-9]{40}$ ]]
# The template has the pinned toolchain and offline registry. Never persist
# artifacts from one PR in another job's disk.
export BEAMCRAFT_CONFIG_DIR
BEAMCRAFT_CONFIG_DIR=$(mktemp -d)
export CARGO_TARGET_DIR="$HOME/gate-target"
git clone --branch gated --single-branch "$input/source.bundle" "$HOME/source"
cd "$HOME/source"
[[ $(git rev-parse HEAD) == "$head" ]]
git merge-base --is-ancestor "$base" HEAD
report="$HOME/evidence/report.json"
# The gate binary comes from the trusted, provisioned image.
gate=/usr/local/libexec/beamcraft-test-gate
"$gate" check --scope full --base "$base" --report "$report" &
pid=$!
while kill -0 "$pid" 2>/dev/null; do
    if [[ $(/usr/sbin/sysctl -n kern.memorystatus_vm_pressure_level || :) != 1 ]] && kill -0 "$pid" 2>/dev/null; then
        # A wedged gate must not delay the VM shutdown request. The host
        # discards the entire guest after observing the INCOMPLETE marker.
        kill -TERM "$pid" 2>/dev/null || :
        exit 75
    fi
    sleep 1
done
status=0
wait "$pid" || status=$?
for name in report.json prepare.stdout.log junit.xml; do
    if [[ -f $HOME/evidence/$name && ! -L $HOME/evidence/$name ]]; then
        cp "$HOME/evidence/$name" "$output/$name"
    fi
done
if [[ $status == 0 ]]; then
    verdict=PASS
elif [[ $status == 1 && -f $output/report.json ]]; then
    verdict=FAIL
fi
exit "$status"
