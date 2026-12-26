#!/bin/bash
# SPDX-License-Identifier: MPL-2.0
# Opt-in migration. No command modifies an existing developer's group membership,
# keys, Git settings or shell. Only a freshly provisioned account is managed.
set -euo pipefail
export PATH=/usr/bin:/bin:/usr/sbin:/sbin
umask 077
agent=beamcraft-agent
home="/Users/$agent"
base="/Library/Application Support/BeamCraft/Dispatcher"
record="$base/agent-uid"
[[ $(uname -s) == Darwin && $EUID -eq 0 && -d $base ]]
owner=${SUDO_USER:?Run via sudo from the Mac owner account}
[[ $owner != root && $owner != "$agent" ]]
owner_home=$(dscl . -read "/Users/$owner" NFSHomeDirectory | sed 's/^NFSHomeDirectory: //')
[[ $owner_home == /Users/* && -d $owner_home && $owner_home != "$home" ]]

as_agent() {
    (cd / && sudo -H -u "$agent" -- /usr/bin/env -i HOME="$home" USER="$agent" LOGNAME="$agent" \
        PATH="$PATH" GIT_TERMINAL_PROMPT=0 "$@")
}
owned() {
    [[ -f $record && $(cat "$record") == "$(id -u "$agent")" && $(id -u "$agent") -ge 501 ]]
    [[ $(dscl . -read "/Users/$agent" NFSHomeDirectory) == "NFSHomeDirectory: $home" ]]
    [[ -d $home && ! -L $home && $(stat -f %u "$home") == "$(id -u "$agent")" ]]
    if id -Gn "$agent" | grep -qw admin; then echo 'Refusing an administrator account' >&2; exit 1; fi
}
audit() {
    owned
    # A failed sudo or a broken login must fail the audit. Perform the negative
    # checks inside the target session and require its positive exit status.
    # shellcheck disable=SC2016
    as_agent /bin/sh -eu -c '
        test "$(id -u)" = "$1"
        test -z "${SSH_AUTH_SOCK:-}${GIT_CONFIG_GLOBAL:-}${GH_TOKEN:-}${GITHUB_TOKEN:-}"
        if test -x "$2" || test -r "$2"; then
            echo "The agent can still traverse or list the owner home" >&2
            exit 1
        fi
        if test -r "$3/github-header"; then
            echo "The service credential is visible to an operator" >&2
            exit 1
        fi
    ' audit "$(id -u "$agent")" "$owner_home" "$base"
    echo 'Dedicated non-admin account, isolated owner home and service credential.'
}

case "${1:-audit}" in
    create)
        [[ -f $base/enabled ]]
        if [[ ! -e $record ]]; then
            if id -u "$agent" >/dev/null 2>&1 || [[ -e $home ]]; then
                echo 'Name or home already in use. No existing account will be adopted.' >&2
                exit 1
            fi
            # sysadminctl prompts locally. No password in the arguments or logs.
            sysadminctl -addUser "$agent" -fullName "BeamCraft agents" -home "$home" -shell /bin/zsh -password -
            id -u "$agent" > "$record"
        fi
        owned
        if as_agent test -x "$owner_home" || as_agent test -r "$owner_home"; then
            chmod +a "user:$agent deny list,search" "$owner_home"
        fi
        chmod 700 "$home"
        audit
        dseditgroup -o edit -a "$agent" -t user beamcraftbuild
        as_agent /bin/bash "$base/client/terminal.sh" install
        if [[ ! -e $home/BeamCraft ]]; then
            as_agent git -c credential.helper= clone --no-tags https://github.com/axisrow/BeamCraft.git "$home/BeamCraft"
        fi
        echo 'Sign into the new account separately. No owner keys or Git identity were copied.'
        ;;
    audit) audit ;;
    retire-after-cloud)
        owned
        if pgrep -u "$(id -u "$agent")" >/dev/null; then
            echo 'Finish outstanding work and log the dedicated account out first' >&2
            exit 1
        fi
        pwpolicy -u "$agent" -disableuser
        dscl . -create "/Users/$agent" UserShell /usr/bin/false
        dseditgroup -o edit -d "$agent" -t user beamcraftbuild
        echo 'Dedicated login disabled. Files retained for recovery.'
        ;;
    *) echo 'Usage: agents.sh create|audit|retire-after-cloud' >&2; exit 2 ;;
esac
