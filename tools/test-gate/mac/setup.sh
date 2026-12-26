#!/bin/bash
# SPDX-License-Identifier: MPL-2.0
# Explicit administrator entry points. No personal credentials, home directory
# or project checkout are copied into the service account.
set -euo pipefail
umask 077
here=$(cd "$(dirname "$0")" && pwd -P)
repo=$(cd "$here/../../.." && pwd -P)
build="$repo/target/mac-dispatch"
base="/Library/Application Support/BeamCraft/Dispatcher"
account=_beamcraftdispatch
group=beamcraftbuild
label=com.github.axisrow.beamcraft
action=${1:-status}
[[ $(uname -s) == Darwin ]] || { echo "macOS is required" >&2; exit 1; }

if [[ $action == build ]]; then
    [[ $EUID -ne 0 && $(uname -m) == arm64 ]]
    cd "$repo"
    mkdir -p "$build"
    cargo build --locked --jobs 2 -p beamcraft-test-gate --target-dir "$build"
    xcrun swiftc -swift-version 5 -parse-as-library -target arm64-apple-macos13.0 \
        -framework Virtualization "$here/boot.swift" -o "$build/boot-vm"
    codesign --force --sign - --entitlements "$here/boot.entitlements" "$build/boot-vm"
    codesign --verify --strict "$build/boot-vm"
    exit
fi
export PATH=/usr/bin:/bin:/usr/sbin:/sbin
if [[ $action == status ]]; then
    if [[ ! -e $base/enabled ]]; then echo 'System dispatcher off'; exit 0; fi
    "$base/beamcraft-test-gate" mac-dispatch status
    if launchctl print "system/$label.fallback" >/dev/null 2>&1; then echo 'Fallback enabled'; else echo 'Fallback off'; fi
    if [[ -r $base/run/last-result ]]; then cat "$base/run/last-result"; fi
    exit 0
fi
[[ $EUID == 0 ]] || { echo 'This action requires a Mac administrator' >&2; exit 1; }

stop() {
    if launchctl print "system/$label.$1" >/dev/null 2>&1; then
        launchctl bootout "system/$label.$1"
    fi
}

load_service() {
    local target="/Library/LaunchDaemons/$label.$1.plist"
    plutil -lint "$here/$1.plist"
    if ! cmp -s "$here/$1.plist" "$target"; then stop "$1"; fi
    install -o root -g wheel -m 644 "$here/$1.plist" "$target"
    if ! launchctl print "system/$label.$1" >/dev/null 2>&1; then
        launchctl bootstrap system "$target"
    fi
}

wait_for_dispatch() {
    # launchctl can return while the new broker is still replacing the old
    # socket. Require a reply before installing the poller or returning success.
    local attempt
    for ((attempt=0; attempt<10; attempt++)); do
        if "$base/beamcraft-test-gate" mac-dispatch status >/dev/null 2>&1; then return 0; fi
        sleep 1
    done
    echo "The dispatcher did not answer. Check launchctl print system/$label.dispatch" >&2
    return 1
}

provision() {
    if ! dscl . -read "/Groups/$group" >/dev/null 2>&1; then
        dseditgroup -o create "$group"
    fi
    local record="/Users/$account" uid gid
    gid=$(dscl . -read "/Groups/$group" PrimaryGroupID | awk '{print $2}')
    if ! dscl . -read "$record" >/dev/null 2>&1; then
        local used
        used=$(dscl . -list /Users UniqueID | awk '{print $NF}')
        for ((uid=499; uid>=400; uid--)); do
            if ! grep -Fxq "$uid" <<< "$used"; then break; fi
        done
        [[ $uid -ge 400 ]]
        dscl . -create "$record"
        dscl . -create "$record" UniqueID "$uid"
        dscl . -create "$record" PrimaryGroupID "$gid"
        dscl . -create "$record" NFSHomeDirectory /var/empty
        dscl . -create "$record" UserShell /usr/bin/false
        dscl . -create "$record" IsHidden 1
        dscl . -create "$record" Password '*'
    fi
    [[ $(id -u "$account") -gt 0 && $(id -g "$account") == "$gid" ]]
    [[ $(dscl . -read "$record" UserShell) == 'UserShell: /usr/bin/false' ]]
    [[ $(dscl . -read "$record" NFSHomeDirectory) == 'NFSHomeDirectory: /var/empty' ]]
    if id -Gn "$account" | grep -qw admin; then exit 1; fi
}

# Never replace a live slot inode or a running binary.
case "$action" in
    install)
        shift
        [[ $# -gt 0 && -x $build/debug/beamcraft-test-gate ]]
        for operator in "$@"; do id -u "$operator" >/dev/null; done
        provision
        for path in "$(dirname "$base")" "$base"; do
            [[ ! -L $path ]]
            if [[ ! -d $path ]]; then install -d -o root -g wheel -m 755 "$path"; fi
            [[ $(stat -f %u "$path") == 0 ]]
            [[ -z $(find "$path" -prune \( -perm -002 -o -perm -020 \) -print) ]]
        done
        for operator in "$@"; do
            if ! id -Gn "$operator" | grep -qw "$group"; then
                dseditgroup -o edit -a "$operator" -t user "$group"
            fi
        done
        install -d -o "$account" -g "$group" -m 750 "$base/run"
        install -d -o "$account" -g "$group" -m 700 "$base/fallback"
        install -d -o root -g wheel -m 755 "$base/client"
        install -o root -g wheel -m 755 "$here/cargo" "$here/terminal.sh" "$base/client/"
        if [[ ! -e $base/slot ]]; then
            touch "$base/slot"
        fi
        [[ -f $base/slot && ! -L $base/slot && ! -s $base/slot ]]
        chown "root:$group" "$base/slot"
        chmod 640 "$base/slot"
        if ! cmp -s "$build/debug/beamcraft-test-gate" "$base/beamcraft-test-gate"; then
            stop fallback
            stop dispatch
            install -o root -g wheel -m 755 "$build/debug/beamcraft-test-gate" "$base/beamcraft-test-gate"
        fi
        install -m 644 "$repo/.config/ci-ignored.txt" "$base/ci-ignored.txt"
        load_service dispatch
        touch "$base/enabled"
        wait_for_dispatch
        if [[ -f /Library/LaunchDaemons/$label.fallback.plist ]]; then load_service fallback; fi
        ;;
    enable-fallback)
        # The source contains a shut-down, scrubbed macOS guest with the worker
        # installed. Keep the read-only GitHub credential outside the image.
        [[ $# == 3 && -x $base/beamcraft-test-gate && -f $base/enabled && $(uname -m) == arm64 ]]
        wait_for_dispatch
        [[ -f $3 && ! -L $3 && -r $3 && $(stat -f %Lp "$3") == [46]00 ]]
        codesign --verify --strict "$build/boot-vm"
        for file in Disk.img AuxiliaryStorage HardwareModel MachineIdentifier; do
            [[ -s $2/$file && ! -L $2/$file ]]
        done
        awk 'NR > 1 || !/^Authorization: Bearer [A-Za-z0-9._-]+$/ { bad=1 }
             END { exit (NR != 1 || bad) }' "$3"
        # Stage a complete image on the same volume before replacing any
        # files. Re-enabling with a refreshed template also refreshes the disk.
        image=$(mktemp -d "$base/image.XXXXXXXX")
        for file in Disk.img AuxiliaryStorage HardwareModel MachineIdentifier; do
            cp -c "$2/$file" "$image/$file"
            chown "$account:wheel" "$image/$file"
            chmod 400 "$image/$file"
        done
        chmod 755 "$image"
        stop fallback
        if [[ -d $base/image ]]; then
            [[ ! -L $base/image ]]
            mv "$base/image" "$image.old"
        fi
        mv "$image" "$base/image"
        install -o "$account" -g wheel -m 400 "$3" "$base/github-header"
        install -o root -g wheel -m 755 "$build/boot-vm" "$base/boot-vm"
        load_service fallback
        if [[ -d $image.old ]]; then
            rm -f "$image.old"/{Disk.img,AuxiliaryStorage,HardwareModel,MachineIdentifier}
            rmdir "$image.old"
        fi
        ;;
    disable-fallback|uninstall)
        stop fallback
        rm -f "/Library/LaunchDaemons/$label.fallback.plist" "$base/github-header"
        if [[ $action == uninstall ]]; then
            stop dispatch
            rm -f "/Library/LaunchDaemons/$label.dispatch.plist" "$base/run/dispatcher.sock"
            # Retain the immutable lock for outstanding descriptors. The marker
            # controls automatic client registration separately.
            rm -f "$base/enabled"
        fi
        echo 'Results, template, accounts and operator memberships retained.'
        ;;
    *) echo 'Usage: setup.sh build|install USER...|status|enable-fallback IMAGE HEADER|disable-fallback|uninstall' >&2; exit 2 ;;
esac
