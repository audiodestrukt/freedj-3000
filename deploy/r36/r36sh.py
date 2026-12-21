#!/usr/bin/env python3
"""Run commands on the handheld over USB Link.

USB Link (UsbLink.sh, on the handheld) makes the OTG port a USB network
adapter and has a root shell dial this computer at 10.55.0.1:4444 every two
seconds.  This waits for that call (listening on the cable's address only),
runs the command, prints its output and hangs up.

    deploy/r36/r36sh.py 'dmesg | tail'
    deploy/r36/r36sh.py --put build/opendeck /storage/roms/ports/opendeck/opendeck
    deploy/r36/r36sh.py --install-remote 192.168.68.64 [--dial-port 4446]

--install-remote sets up a handheld (over the cable) for the network shell:
the boot service, remote.sh, the USB Ethernet modules, and the computer it
dials.  A second handheld gets its own --dial-port (4446, 4448: the next
number up carries --put's file), then R36SH_PORT=4446 talks to that one.

The computer's end of the cable needs 10.55.0.1/24 (deploy/r36/README.md).
"""
import base64, os, socket, sys, time, uuid

# The cable's address, or this computer's LAN address when the handheld is
# on the network (R36SH_HOST=192.168.68.64).
# R36SH_PORT: which handheld, when several dial the same computer (each
# one's opendeck/dial-port; USB Link over the cable is always 4444).
HOST, PORT = os.environ.get("R36SH_HOST", "10.55.0.1"), int(os.environ.get("R36SH_PORT", "4444"))


def call(cmd: str, limit: float = 60.0) -> str:
    srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind((HOST, PORT))
    srv.listen(1)
    srv.settimeout(15)
    conn, _ = srv.accept()
    srv.close()
    tag = uuid.uuid4().hex[:8]
    conn.sendall(f"echo BEGIN{tag}; {{ {cmd}\n}} 2>&1; echo END{tag}; exit\n".encode())
    conn.settimeout(limit)
    buf = b""
    t0 = time.time()
    while time.time() - t0 < limit:
        try:
            d = conn.recv(65536)
        except socket.timeout:
            break
        if not d:
            break
        buf += d
        if f"END{tag}".encode() in buf.split(f"BEGIN{tag}".encode())[-1]:
            break
    conn.close()
    out = buf.decode("latin1")
    return out.split(f"BEGIN{tag}")[-1].split(f"END{tag}")[0].strip("\r\n") if f"BEGIN{tag}" in out else out


def put(local: str, remote: str) -> str:
    """Copy a file over, then check its size and MD5 against the local file.
    The handheld pulls it in one stream from a one-shot server here (port
    4445; bash's /dev/tcp reads fine, it is only reading *commands* from a
    socket that crashes it).  Small files could go as base64 (no base64 tool
    there: openssl decodes); one stream is minutes faster for a 19 MB build."""
    import hashlib, threading
    data = open(local, "rb").read()
    tmp = remote + ".part"

    srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind((HOST, PORT + 1))
    srv.listen(1)
    srv.settimeout(60)

    def serve():
        try:
            c, _ = srv.accept()
            c.sendall(data)
            c.close()
        except OSError:
            pass
        finally:
            srv.close()

    t = threading.Thread(target=serve, daemon=True)
    t.start()
    # R36SH_GET: the handheld's own fetch command, where there is no bash
    # (TrimUI: R36SH_GET=/mnt/SDCARD/Roms/ports/opendeck/dial).
    getter = os.environ.get("R36SH_GET")
    if getter:
        call(f"{getter} get {HOST} {PORT + 1} \"{tmp}\"", limit=300)
    else:
        call(f"$(command -v bash) --norc --noprofile -c 'cat </dev/tcp/{HOST}/{PORT + 1} >\"{tmp}\"'", limit=300)
    t.join(5)
    want = hashlib.md5(data).hexdigest()
    got = call(f"md5sum '{tmp}' | cut -d' ' -f1").strip()
    if got != want:
        call(f"rm -f '{tmp}'")
        raise SystemExit(f"upload of {local} failed: {got!r} != {want} (left {remote} as it was)")
    return call(f"mv '{tmp}' '{remote}' && chmod +x '{remote}' 2>/dev/null; ls -l '{remote}'")


OD = "/storage/roms/ports/opendeck"


def install_remote(lan_host: str, dial_port: int) -> None:
    """The network shell on a fresh handheld, over the USB Link cable."""
    import tempfile
    here = os.path.dirname(os.path.abspath(__file__))
    root = os.path.normpath(os.path.join(here, "..", ".."))
    kmod = os.path.join(root, "target", "r36-kmod", "out")
    print(call(f"mkdir -p /storage/opendeck-kmod /storage/.config/system.d {OD}; uname -r"))
    for m in ("usbnet", "ax88179_178a", "cdc_ether", "cdc_ncm"):
        ko = os.path.join(kmod, m + ".ko")
        if os.path.exists(ko):
            print(put(ko, f"/storage/opendeck-kmod/{m}.ko"))
        else:
            print(f"no {ko} (deploy/r36/PLATFORM.md: building kernel modules); RTL8152/8153 adapters work without")
    print(put(os.path.join(here, "remote.sh"), f"{OD}/remote.sh"))
    print(put(os.path.join(here, "opendeck-remote.service"), "/storage/.config/system.d/opendeck-remote.service"))
    with tempfile.TemporaryDirectory() as d:
        for name, text in (("dial-hosts.txt", lan_host + "\n"), ("dial-port", f"{dial_port}\n")):
            f = os.path.join(d, name)
            open(f, "w").write(text)
            print(put(f, f"{OD}/{name}"))
    print(call("systemctl daemon-reload && systemctl enable opendeck-remote && systemctl restart opendeck-remote; "
               "systemctl is-active opendeck-remote"))
    print(f"done: with the adapter in, reboot it, then R36SH_HOST={lan_host} R36SH_PORT={dial_port} deploy/r36/r36sh.py")


if __name__ == "__main__":
    if len(sys.argv) >= 3 and sys.argv[1] == "--install-remote":
        port = int(sys.argv[sys.argv.index("--dial-port") + 1]) if "--dial-port" in sys.argv else 4444
        install_remote(sys.argv[2], port)
    elif len(sys.argv) >= 4 and sys.argv[1] == "--put":
        print(put(sys.argv[2], sys.argv[3]))
    else:
        print(call(" ".join(sys.argv[1:]) or "id"))
