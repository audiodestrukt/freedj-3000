#!/usr/bin/env python3
"""How many times, on which interfaces, and how late each Link beat arrives.

    tools/deckbench/link_copies.py [--from 192.168.68.58] [--secs 25]

A machine on one network through more than one interface (a cable and
Wi-Fi, two cables) hears each broadcast once per interface. Here: an XDJ's
beats on eno1, a USB Ethernet adapter and Wi-Fi; the cable copies within
0.1 ms of each other, the Wi-Fi copy 30 ms late typically and up to 113 ms,
which SYNC took as a new beat until it learned to tell copies by their
beat-in-bar. Listens on UDP 50001 beside the players (shared port), groups
each player's copies of a beat (within 300 ms of the first), and prints,
per interface, how often it carried the first copy and how late the rest
came.
"""
import argparse, collections, socket, struct, time

IP_PKTINFO = 8


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--from", dest="src", help="only this player's address")
    ap.add_argument("--secs", type=float, default=25.0)
    a = ap.parse_args()
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    s.setsockopt(socket.IPPROTO_IP, IP_PKTINFO, 1)
    s.bind(("", 50001))
    s.settimeout(0.5)
    names = {i: n for i, n in socket.if_nameindex()}
    rows, t0 = [], time.time()
    while time.time() - t0 < a.secs:
        try:
            d, anc, _, addr = s.recvmsg(2048, 256)
        except socket.timeout:
            continue
        if d[:10] != b"Qspt1WmJOL" or d[0x0a] != 0x28 or (a.src and addr[0] != a.src):
            continue
        ifi = [struct.unpack("I", x[2][:4])[0] for x in anc if x[0] == socket.IPPROTO_IP and x[1] == IP_PKTINFO]
        rows.append((time.time(), addr[0], names.get(ifi[0], ifi[0]) if ifi else "?"))
    if not rows:
        raise SystemExit("no beat packets: is a player playing?")
    for src in sorted({r[1] for r in rows}):
        groups = []
        for t, s_, i in (r for r in rows if r[1] == src):
            if groups and t - groups[-1][0][0] < 0.3:
                groups[-1].append((t, i))
            else:
                groups.append([(t, i)])
        firsts = collections.Counter(g[0][1] for g in groups)
        lag = collections.defaultdict(list)
        for g in groups:
            for t, i in g[1:]:
                lag[i].append((t - g[0][0]) * 1000)
        copies = collections.Counter(len(g) for g in groups)
        print(f"{src}: {len(groups)} beats, copies per beat {dict(copies)}; first copy on {dict(firsts)}")
        for i, l in sorted(lag.items()):
            l.sort()
            print(f"  later copies on {i}: {len(l)}, median {l[len(l) // 2]:.1f} ms, 90% {l[int(.9 * len(l))]:.1f}, "
                  f"worst {l[-1]:.1f}; over 100 ms: {sum(x > 100 for x in l)}")


if __name__ == "__main__":
    main()
