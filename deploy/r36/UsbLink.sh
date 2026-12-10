#!/bin/bash
# USB Link: the OTG port as a USB *device*.  With a data cable from the OTG
# port to a computer, the handheld shows up there as
#   - a serial console (/dev/ttyACM0 on Linux): a root shell, no login;
#   - a USB network adapter: the handheld at 10.55.0.2, the computer
#     10.55.0.1/24 (SSH, copying builds and music).
# It returns to the menu at once and stays up until the handheld powers off.
# Anything on the OTG port (a keyboard, the Ethernet adapter) stops working
# while it is up.  Everything it tries goes to opendeck/usblink.txt.
#
# Only for development: anyone with a cable gets a root shell.

here="$(cd "$(dirname "$0")" && pwd)"
for d in "$here/opendeck" "$here/../ports/opendeck" /storage/roms/ports/opendeck /roms/ports/opendeck; do
  [ -d "$d" ] && { OD="$(cd "$d" && pwd)"; break; }
done
log="${OD:-/tmp}/usblink.txt"

(
  echo "== $(date) =="
  echo "-- controllers that can be a device (UDC)"
  ls /sys/class/udc 2>&1
  echo "-- port roles"
  for r in /sys/class/usb_role/*/role; do echo "$r: $(cat $r)"; done 2>/dev/null
  grep -l . /sys/devices/platform/*usb*/dr_mode /sys/firmware/devicetree/base/*usb*/dr_mode 2>/dev/null | while read f; do echo "$f: $(tr -d '\0' < $f)"; done

  # Make the port a device: whichever control this kernel has.
  for r in /sys/class/usb_role/*/role; do echo device > "$r" 2>/dev/null && echo "role -> device: $r"; done
  for m in /sys/devices/platform/*usb*/otg_mode /sys/devices/platform/*/*usb*/otg_mode /sys/kernel/debug/usb/*/mode; do
    [ -e "$m" ] && { echo peripheral > "$m" 2>/dev/null || echo device > "$m" 2>/dev/null; echo "$m: $(cat $m 2>/dev/null)"; }
  done
  sleep 1
  udc=$(ls /sys/class/udc 2>/dev/null | head -1)
  [ -n "$udc" ] || { echo "no UDC: this kernel/board can't be a USB device on this port"; exit 1; }

  modprobe libcomposite 2>/dev/null
  mountpoint -q /sys/kernel/config || mount -t configfs none /sys/kernel/config
  G=/sys/kernel/config/usb_gadget/opendeck
  [ -d $G ] && { echo "" > $G/UDC 2>/dev/null; }
  mkdir -p $G && cd $G || { echo "no configfs gadget support"; exit 1; }
  echo 0x1d6b > idVendor; echo 0x0104 > idProduct     # Linux Foundation, multifunction composite
  mkdir -p strings/0x409 configs/c.1/strings/0x409
  echo "OpenDeck" > strings/0x409/manufacturer
  echo "OpenDeck handheld" > strings/0x409/product
  echo "R36" > strings/0x409/serialnumber
  echo "serial + network" > configs/c.1/strings/0x409/configuration
  echo 250 > configs/c.1/MaxPower
  echo "-- gadget functions this kernel has"
  ls /lib/modules/$(uname -r)/kernel/drivers/usb/gadget/function/ 2>/dev/null
  zcat /proc/config.gz 2>/dev/null | grep -E 'USB_CONFIGFS_|USB_F_' | grep -v '^#'
  mkdir -p functions/acm.usb0 && ln -sf $G/functions/acm.usb0 configs/c.1/ 2>/dev/null
  # The network: the first kind this kernel has (Linux, macOS and Windows 11
  # take NCM; ECM for older Macs; RNDIS for older Windows).
  net=""
  for f in ncm ecm eem rndis; do
    modprobe usb_f_$f 2>/dev/null
    if [ -d functions/$f.usb0 ] || mkdir functions/$f.usb0 2>/dev/null; then
      echo "02:0d:ec:00:00:02" > functions/$f.usb0/dev_addr 2>/dev/null
      echo "02:0d:ec:00:00:01" > functions/$f.usb0/host_addr 2>/dev/null
      ln -sf $G/functions/$f.usb0 configs/c.1/ && { net=$f; echo "network function: $f"; break; }
    else echo "no $f"; fi
  done
  echo "$udc" > UDC && echo "gadget up on $udc"

  sleep 1
  if [ -n "$net" ]; then
    ifc=$(cat functions/$net.usb0/ifname 2>/dev/null); ifc=${ifc:-usb0}
    ip addr add 10.55.0.2/24 dev "$ifc" 2>/dev/null; ip link set "$ifc" up && echo "network: $ifc 10.55.0.2/24"
  fi

  # A root shell on the serial console, again whenever one ends.  Through
  # systemd when there is one: a port's leftover processes are killed when it
  # returns to the menu, and the first shell went with them.
  # A root shell on the serial console.  systemd attaches it to the line
  # (TTYPath: the line becomes its controlling terminal; a plain
  # `bash -i <tty` couldn't read it, and EmuELEC has no setsid) and restarts
  # it when it ends; and a port's leftover processes are killed when it
  # returns to the menu, which a unit is not.
  if [ -e /dev/ttyGS0 ]; then
    systemctl stop opendeck-serial 2>/dev/null; systemctl reset-failed opendeck-serial 2>/dev/null
    if systemd-run --unit=opendeck-serial -p TTYPath=/dev/ttyGS0 -p StandardInput=tty -p StandardOutput=tty \
         -p StandardError=tty -p TTYReset=yes -p Restart=always -p RestartSec=1 \
         --setenv=TERM=vt100 --setenv=HOME=/storage $(command -v bash) -i; then
      echo "shell on /dev/ttyGS0 (systemd unit opendeck-serial)"
    else
      nohup bash -c 'while true; do TERM=vt100 HOME=/storage bash -i </dev/ttyGS0 >/dev/ttyGS0 2>&1; sleep 1; done' >/dev/null 2>&1 &
      echo "shell on /dev/ttyGS0 (background, no controlling terminal)"
    fi
  fi
  # A shell that dials the computer instead (no terminal needed): over the
  # USB network to 10.55.0.1:4444, again every 2 s, through systemd so the
  # menu doesn't kill it.  On the computer: anything that listens on 4444
  # (`nc -l 4444`, or deploy/r36/r36sh.py).
  B=$(command -v bash)
  # Not interactive (-i): EmuELEC's profile ends a shell with no terminal at
  # once.  Its stderr goes to dial.txt next to usblink.txt.
  dlog="${OD:-/tmp}/dial.txt"
  # bash only opens the connection (its /dev/tcp); busybox sh runs the
  # commands: this EmuELEC's bash crashes (SIGSEGV) reading commands from
  # anything but a -c string.
  S=$(command -v sh)
  # Over the cable (10.55.0.1), then any computer named in dial-hosts.txt
  # (the network shell's, /storage/opendeck-remote; an older install's, in ports/opendeck)
  # (one address a line: a LAN address, for when the port is a host and the
  # handheld is on the network through a USB Ethernet adapter or dongle).
  hosts="10.55.0.1 $(cat /storage/opendeck-remote/dial-hosts.txt "${OD:-/tmp}/dial-hosts.txt" 2>/dev/null | grep -v '^#' | sort -u | tr '\n' ' ')"
  dial="while true; do for h in $hosts; do $B --norc --noprofile -c \"exec 3<>/dev/tcp/\$h/4444 && exec $S <&3 >&3 2>&3\" 2>>'$dlog'; done; sleep 2; done"
  systemctl stop opendeck-dial 2>/dev/null; systemctl reset-failed opendeck-dial 2>/dev/null
  if systemd-run --unit=opendeck-dial --setenv=HOME=/storage --setenv=TERM=dumb $B -c "$dial"; then
    echo "dial-out shell to 10.55.0.1:4444 (systemd unit opendeck-dial)"
  else
    nohup $B -c "$dial" >/dev/null 2>&1 &
    echo "dial-out shell to 10.55.0.1:4444 (background)"
  fi
  systemctl status opendeck-serial opendeck-dial --no-pager 2>&1 | head -20
  # SSH over the link, when the system has a server and it isn't running.
  pgrep -x sshd >/dev/null || pgrep -x dropbear >/dev/null || { command -v dropbear >/dev/null && dropbear -R -p 22 && echo "dropbear on :22"; }
) > "$log" 2>&1

sync
