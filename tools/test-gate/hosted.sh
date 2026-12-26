#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
# Called only by the read-only hosted-gate action on GitHub's Ubuntu runners.
set -euo pipefail

identity() {
    [[ $BASE =~ ^[0-9a-f]{40}$ && $PR =~ ^[1-9][0-9]*$ ]]
    git merge-base --is-ancestor "$BASE" HEAD
    # A shared-key is part of *both* rust-cache keys, including its restore prefix.
    # No prefix common to different compilers, features or resolved graphs.
    local key
    key=$({
        rustc -vV
        cargo -vV
        cargo nextest --version
        printf '%s\n' 'v1 --workspace --locked default-features gate-full debug=0 assertions=true overflow=true'
        git ls-files -z -- 'Cargo.lock' 'Cargo.toml' '**/Cargo.toml' '.cargo/*' '.config/*' 'rust-toolchain*' |
            xargs -0 sha256sum --
        env | LC_ALL=C sort | grep -E '^(CARGO_PROFILE_|CARGO_BUILD_|CARGO_TARGET_.*FLAGS=|RUSTFLAGS=|CARGO_ENCODED_RUSTFLAGS=|CARGO_INCREMENTAL=|RUSTDOCFLAGS=)' || true
    } | sha256sum | cut -d' ' -f1)
    printf 'key=%s\nartifact=recorded-gate-evidence-%s-%s\n' "$key" "$GITHUB_RUN_ID" "$GITHUB_RUN_ATTEMPT" >> "$GITHUB_OUTPUT"
    {
        printf 'BEAMCRAFT_HOSTED_BASE=%s\n' "$BASE"
        printf 'HOSTED_DIR=%s/beamcraft-evidence\n' "$RUNNER_TEMP"
        printf 'BEAMCRAFT_CONFIG_DIR=%s\n' "$(mktemp -d "$RUNNER_TEMP/beamcraft-config.XXXXXXXX")"
    } >> "$GITHUB_ENV"
    {
        printf '%s\n' "$key" "$BASE" "$GITHUB_REPOSITORY" "$PR" "$RUNNER_OS" "$RUNNER_ARCH" "${ImageVersion:-unknown}"
        git rev-parse HEAD 'HEAD^{tree}'
        dpkg-query -W mesa-vulkan-drivers
    } | sha256sum > "$RUNNER_TEMP/expected-gate.sha256"
}

reuse() {
    # Never look behind a failure, cancellation or partial rerun for an older PASS.
    # An absent image version cannot certify the same host environment.
    [[ -n ${ImageVersion:-} ]] || return 0
    local source id attempt candidate head
    head=$(git rev-parse HEAD)
    source=$(gh api "repos/$GITHUB_REPOSITORY/actions/workflows/ci.yml/runs?event=pull_request&head_sha=$head&per_page=50" |
        jq -er --arg head "$head" --argjson pr "$PR" --argjson current "$GITHUB_RUN_ID" '
            [.workflow_runs[] | select(.id != $current and .head_sha == $head
              and .path == ".github/workflows/ci.yml" and .event == "pull_request"
              and any(.pull_requests[]?; .number == $pr))] | max_by(.id)
            | select(.status == "completed" and .conclusion == "success")
            | [.id, .run_attempt] | @tsv') || return 0
    read -r id attempt <<< "$source"
    [[ $id =~ ^[0-9]+$ && $attempt =~ ^[0-9]+$ ]] || return 0
    candidate=$(mktemp -d "$RUNNER_TEMP/beamcraft-prior.XXXXXXXX")
    gh run download "$id" --repo "$GITHUB_REPOSITORY" --name "verified-gate-evidence-$id-$attempt" --dir "$candidate" || return 0
    unset GH_TOKEN
    cmp -s "$RUNNER_TEMP/expected-gate.sha256" "$candidate/identity.sha256" || return 0
    cargo run --locked -p beamcraft-test-gate -- verify-hosted --report "$candidate/report.json" || return 0
    mkdir "$HOSTED_DIR"
    cp "$candidate"/{identity.sha256,report.json,prepare.stdout.log,junit.xml} "$HOSTED_DIR/"
    echo "$id/$attempt" > "$HOSTED_DIR/reused-from.txt"
    echo "REUSED verified full gate for $head from Actions run $id, attempt $attempt." >> "$GITHUB_STEP_SUMMARY"
    echo 'reused=true' >> "$GITHUB_OUTPUT"
}

case "$1" in
    identity) identity ;;
    reuse) reuse ;;
    run)
        report="$HOSTED_DIR/report.json"
        cargo run --locked -p beamcraft-test-gate -- check --scope full --base "$BEAMCRAFT_HOSTED_BASE" --report "$report"
        cargo run --locked -p beamcraft-test-gate -- verify-hosted --report "$report"
        cp "$RUNNER_TEMP/expected-gate.sha256" "$HOSTED_DIR/identity.sha256"
        ;;
    *) exit 2 ;;
esac
