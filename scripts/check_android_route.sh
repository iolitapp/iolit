#!/system/bin/sh
# Runs on an emulator as root. Builds a chain of routers in network
# namespaces with a filter on the second one and tries every strategy.
# Usage: check_android_route.sh <folder with iolit-mobile-probe, route_site>
#        [routers, 10 by default; with 3 long-lived decoys reach the site]
set -eu
dir=$1 name=www.youtube.com hops=${2:-10}
site=10.77.$hops.2
cleanup() { for i in $(seq 0 $((hops + 1))); do ip netns del "r$i" 2>/dev/null || true; done; }
trap cleanup EXIT
cleanup
# r0: phone, r1..r10: routers, r11: site. Link i joins r(i) and r(i+1).
for i in $(seq 0 $((hops + 1))); do
    ip netns add "r$i"
    ip netns exec "r$i" ip link set lo up
    ip netns exec "r$i" sh -c 'echo 1 > /proc/sys/net/ipv4/ip_forward'
done
for i in $(seq 0 $hops); do
    ip link add "a$i" netns "r$i" type veth peer name "b$i" netns "r$((i + 1))"
    ip netns exec "r$i" ip addr add "10.77.$i.1/24" dev "a$i"
    ip netns exec "r$((i + 1))" ip addr add "10.77.$i.2/24" dev "b$i"
    ip netns exec "r$i" ip link set "a$i" up
    ip netns exec "r$((i + 1))" ip link set "b$i" up
done
for i in $(seq 0 $((hops + 1))); do
    if [ "$i" -le "$hops" ]; then ip netns exec "r$i" ip route add default via "10.77.$i.2"
    else ip netns exec "r$i" ip route add default via "10.77.$hops.1"; fi
    # Back towards the phone.
    for net in $(seq 0 $((i - 2))); do ip netns exec "r$i" ip route add "10.77.$net.0/24" via "10.77.$((i - 1)).1"; done
done
rule() { ip netns exec r2 iptables -t mangle -A PREROUTING -p tcp --dport 443 "$@"; }
flush() { ip netns exec r2 iptables -t mangle -F; }
try() {
    echo "== $1"
    ip netns exec "r$((hops + 1))" "$dir/route_site" 0.0.0.0:443 > "$dir/site.log" &
    pid=$!
    sleep 0.3
    ip netns exec r0 "$dir/iolit-mobile-probe" "$name" "$site:443"
    kill "$pid"; wait "$pid" 2>/dev/null || true
    sort "$dir/site.log" | uniq -c
}
try 'no filter'
rule -m string --algo bm --string youtube.com -j DROP
try 'filter drops every packet with the name'
flush
# A filter that reads the first hello of a connection and then trusts it.
rule -m connmark --mark 7 -j ACCEPT
for other in vk.com ya.ru ok.ru; do
    rule -m string --algo bm --string "$other" -j CONNMARK --set-mark 7
done
rule -m connmark --mark 7 -j ACCEPT
rule -m string --algo bm --string youtube.com -j DROP
try 'filter trusts the first hello'
