#!/bin/sh
# Optional manual GL-MT5000 experiment. Never sourced, installed or run by BNC.
# No arguments = read only. The owner must review fwmark routing before opting in.
set -eu
PATH=/usr/sbin:/usr/bin:/sbin:/bin
export PATH
umask 077
mode=${1:-check}
case "$mode" in check|open-180s|remove-orphans) ;; *) echo 'check | open-180s | remove-orphans' >&2; exit 2 ;; esac
fail() { echo "STOP: $*" >&2; exit 1; }
[ "$(id -u)" = 0 ] && [ -f /etc/openwrt_release ] || fail 'requires OpenWrt root'
grep -q 'GL-MT5000' /tmp/sysinfo/model || fail 'wrong model'
ipt=/usr/sbin/iptables
save=/usr/sbin/iptables-save
"$ipt" --version | grep -q '(legacy)' || fail 'requires iptables-legacy'
lock=/tmp/bnc-m3e-window.lock
rule() {
    "$ipt" -w 2 -t mangle "$1" OUTPUT -o eth1 -p "$2" -m "$2" --dport 443 \
        -m mark --mark 0xb3e0000 -m connbytes --connbytes 0:19 \
        --connbytes-mode packets --connbytes-dir original \
        -m comment --comment "bnc-m3e-$2" -j NFQUEUE --queue-num 200 --queue-bypass
}
remaining() {
    current=$("$save" -c -t mangle) || return 1
    printf '%s\n' "$current" | grep -qxF '*mangle' || return 1
    printf '%s\n' "$current" | grep -qxF 'COMMIT' || return 1
    case "$current" in *bnc-m3e-*) return 1 ;; esac
}
if [ "$mode" = remove-orphans ]; then
    mkdir "$lock" || fail 'check owner of lock first'
    trap 'rmdir "$lock"' EXIT
    for p in udp tcp; do
        if rule -C "$p"; then rule -D "$p" || fail 'manual cleanup required'; fi
    done
    remaining || fail 'inspect mangle table manually'
    exit 0
fi
ip -4 route show default | grep -Eq 'dev eth1( |$)' || fail 'expected eth1'
awk '$1==200 && $2>0 {n++} END {exit n!=1}' /proc/net/netfilter/nfnetlink_queue || fail 'expected listener 200'
snapshot=$("$save" -c -t mangle) || fail 'mangle unavailable'
case "$snapshot" in *bnc-m3e-*) fail 'tagged rules already present' ;; esac
for p in tcp udp; do
    printf '%s\n' "$snapshot" | grep -Eq -- "-A FORWARD -i br-lan -o eth1 -p $p .*--queue-num 200( |$)" || fail "expected $p FORWARD to queue 200"
done
if [ "$mode" = check ]; then
    [ ! -e "$lock" ] || fail 'window active or cleanup pending'
    ip -4 rule show
    printf '%s\n' "$snapshot" | grep -E -- '(-A OUTPUT |mark|NFQUEUE)' || :
    echo 'Read only. Review routing, mark masks and potential conflicts before opening.'
    exit 0
fi
[ "${2:-}" = owner-checked-routing ] || fail 'owner review required'

# One writer owns the entire transaction, even if the SSH-facing shell dies
# while iptables is committing an append. Only it can release this lock.
owner=$$
ready=$lock/ready.$owner
cleanup() {
    rc=$?
    trap - EXIT
    rm -f "$ready" || rc=1
    # -A may have committed even if it returned an error. Inspect both rules
    # by exact spec, then independently verify absence using iptables-save.
    for attempt in 1 2 3; do
        for p in udp tcp; do
            if rule -C "$p"; then rule -D "$p" || :; fi
        done
        if remaining; then
            rmdir "$lock" || rc=1
            exit "$rc"
        fi
        [ "$attempt" = 3 ] || sleep 1
    done
    # Preserve the lock on uncertain cleanup. No other window may start.
    exit 1
}
keeper() {
    trap '' HUP INT TERM
    mkdir "$lock" || exit 1
    trap 'rmdir "$lock"' EXIT
    remaining || exit 1
    trap cleanup EXIT
    kill -0 "$owner" || exit 1
    rule -A tcp || exit 1
    kill -0 "$owner" || exit 1
    rule -A udp || exit 1
    rule -C tcp && rule -C udp || exit 1
    : > "$ready"
    n=0
    while [ "$n" -lt 180 ] && kill -0 "$owner"; do
        sleep 1 || exit 1
        n=$((n+1))
    done
    exit 0
}

# No write operations in the foreground shell. Losing the terminal must not
# break the keeper's cleanup through a failed write to the SSH channel.
trap 'echo "Window closing. Verify with check before restarting." >&2; exit 1' HUP INT TERM
( keeper ) </dev/null >/dev/null 2>&1 &
child=$!
while kill -0 "$child" 2>/dev/null; do
    if [ -f "$ready" ]; then
        echo 'Temporary OUTPUT window active for approximately 180 seconds'
        break
    fi
    sleep 1
done
wait "$child" || fail 'window failed; verify mangle rules and lock before retrying'
echo 'OUTPUT window closed. Tagged rules absent.'
