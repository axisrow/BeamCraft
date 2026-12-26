#!/bin/bash
# SPDX-License-Identifier: MPL-2.0
# Exercise the offline handoff with a real Git bundle in a disposable home.
# Substitute the mount point, sensor and preinstalled worker only.
set -euo pipefail
worker=$(cd "$(dirname "$0")/../mac" && pwd)/guest.sh
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
export HOME="$tmp/guest"
mkdir -p origin volume/input volume/output
git -C origin init -q -b gated
echo "a" > origin/file
git -C origin add file
git -C origin -c user.email=test@example.invalid -c user.name=Gate -c commit.gpgsign=false commit -qm base
git -C origin rev-parse HEAD > volume/input/base
echo "b" >> origin/file
git -C origin -c user.email=test@example.invalid -c user.name=Gate -c commit.gpgsign=false commit -qam head
git -C origin rev-parse HEAD > volume/input/head
git -C origin bundle create "$tmp/volume/input/source.bundle" refs/heads/gated

sed -e "s|/Volumes/\\*|$tmp/volume|g" \
    -e "s|/usr/local/libexec/beamcraft-test-gate|$tmp/gate|g" \
    -e "s|/usr/sbin/sysctl|$tmp/sensor|g" "$worker" > worker.sh
cat > gate <<'SH'
#!/bin/bash
set -eu
[[ $BEAMCRAFT_GATE_MAX_JOBS == 4 && $CARGO_BUILD_JOBS == 2 ]]
[[ $CARGO_NET_OFFLINE == true && -d $BEAMCRAFT_CONFIG_DIR ]]
[[ -z ${GH_TOKEN:-} && -z ${SSH_AUTH_SOCK:-} ]]
[[ -z ${GITHUB_TOKEN:-} && -z ${BEAMCRAFT_THEME:-} ]]
[[ $* == "check --scope full --base $(git rev-parse HEAD~1) --report $HOME/evidence/report.json" ]]
if [[ $GATE_CODE == 75 ]]; then exec sleep 15; fi
mkdir "$HOME/evidence"
touch "$HOME/evidence"/{report.json,prepare.stdout.log,junit.xml}
exit "$GATE_CODE"
SH
cat > sensor <<'SH'
#!/bin/bash
echo "${PRESSURE-1}"
SH
chmod +x gate sensor

test_run() {
    HOME=$(mktemp -d "$tmp/guest-$1.XXXXXXXX")
    export HOME
    local status=0
    GH_TOKEN=fake GITHUB_TOKEN=fake BEAMCRAFT_THEME=override SSH_AUTH_SOCK=never GATE_CODE=$2 bash worker.sh || status=$?
    [[ $status == "$2" && $(cat volume/output/complete) == "$1" ]]
    if [[ $1 == INCOMPLETE ]]; then
        [[ ! -e volume/output/report.json ]]
    else
        for file in report.json prepare.stdout.log junit.xml; do
            [[ -f volume/output/$file ]]
        done
        rm -f volume/output/{report.json,prepare.stdout.log,junit.xml}
    fi
    rm -f volume/output/complete
}
test_run PASS 0
test_run FAIL 1
PRESSURE=4 test_run INCOMPLETE 75
PRESSURE='' test_run INCOMPLETE 75
cp volume/input/base volume/input/head
test_run INCOMPLETE 1
echo "Guest handoff, receipt, pressure and wrong-head checks passed"
