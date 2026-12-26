#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
# No network or token. Fake only the external commands. Real Git, jq and hashes.
set -euo pipefail
script=$(cd "$(dirname "$0")/.." && pwd)/hosted.sh
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
mkdir -p bin repo/sub
export RUNNER_TEMP=$tmp GITHUB_OUTPUT=$tmp/outputs GITHUB_ENV=$tmp/env GITHUB_STEP_SUMMARY=$tmp/summary
export GITHUB_RUN_ID=99 GITHUB_RUN_ATTEMPT=1 GITHUB_REPOSITORY=test/repo RUNNER_OS=Linux RUNNER_ARCH=X64 PR=42
export ImageVersion=20261224.1
export PATH="$tmp/bin:$PATH"
cat > bin/gh <<'SH'
#!/bin/bash
set -eu
if [[ $1 == api ]]; then cat "$RUNNER_TEMP/runs"; exit; fi
[[ $1 == run && $2 == download && $3 == 15 && $7 == verified-gate-evidence-15-2 ]]
target=${!#}
cp "$RUNNER_TEMP/expected-gate.sha256" "$target/identity.sha256"
touch "$target"/{report.json,prepare.stdout.log,junit.xml,malicious}
if [[ ${BAD_KEY:-} ]]; then echo wrong > "$target/identity.sha256"; fi
SH
cat > bin/cargo <<'SH'
#!/bin/bash
set -eu
if [[ $1 == run ]]; then
    [[ $* == *verify-hosted* && -z ${GH_TOKEN:-} && -z ${INVALID:-} ]]
else
    echo test-cargo
fi
SH
cat > bin/rustc <<'SH'
#!/bin/bash
echo "${FAKE_TOOLCHAIN:-default}"
SH
printf '%s\n' '#!/bin/bash' 'echo test-mesa' > bin/dpkg-query
chmod +x bin/*
cd repo
git init -q
touch Cargo.toml Cargo.lock sub/Cargo.toml
git add .
git -c user.email=test@example.invalid -c user.name=Gate -c commit.gpgsign=false commit -qm base
BASE=$(git rev-parse HEAD)
export BASE
key() {
    : > "$GITHUB_OUTPUT"
    bash "$script" identity
    sed -n 's/^key=//p' "$GITHUB_OUTPUT"
}
first=$(key)
[[ ${#first} == 64 && $(key) == "$first" ]]
[[ $(FAKE_TOOLCHAIN=next key) != "$first" ]]
[[ $(RUSTFLAGS=-Cdebug-assertions=yes key) != "$first" ]]
for path in Cargo.lock sub/Cargo.toml; do
    echo changed > "$path"
    [[ $(key) != "$first" ]]
    : > "$path"
done
[[ $(key) == "$first" ]]
export HOSTED_DIR="$tmp/evidence"
supply() {
    jq -n --arg head "$BASE" --arg state "$1" '
        def run($id; $result): {id:$id, run_attempt:2, head_sha:$head, event:"pull_request", path:".github/workflows/ci.yml",
            status:"completed", conclusion:$result, pull_requests:[{number:42}]};
        {workflow_runs:[run(15;$state),run(14;"success")]}' > "$tmp/runs"
}
miss() {
    : > "$GITHUB_OUTPUT"
    GH_TOKEN=fake bash "$script" reuse
    [[ ! -s $GITHUB_OUTPUT && ! -d $HOSTED_DIR ]]
}
supply failure
miss
supply cancelled
miss
supply success
ImageVersion='' miss
BAD_KEY=1 miss
INVALID=1 miss
GH_TOKEN=fake bash "$script" reuse
grep -qx 'reused=true' "$GITHUB_OUTPUT"
[[ -s $HOSTED_DIR/reused-from.txt && ! -e $HOSTED_DIR/malicious ]]
echo "Hosted gate key and reuse checks passed"
