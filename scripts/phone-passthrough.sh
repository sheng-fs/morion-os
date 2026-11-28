#!/bin/bash
# 真机 USB 直通：把宿主上的手机（RNDIS）原样透传给 QEMU 里的 Morion OS。
#
# 目的：**不用虚拟 usb-net**，直接用你插在这台机器上的真机，在线复现 Morion 对
# 「USB 网络共享」的枚举/配置行为，观察它是怎么断配的。
#
# 用法（必须 root，因为 /dev/bus/usb/* 设备节点是 root 属主）：
#   sudo bash scripts/phone-passthrough.sh
#
# 可选环境变量：VID / PID（默认华为 12d1:108a）、ISO、LOG、QMP_PORT
#
# 日志：$LOG（默认 /tmp/phone-passthrough.log）
# QMP ：tcp 127.0.0.1:4455（可用来注入按键，例如跑 net）
set -u
cd "$(dirname "$0")/.."

if [ "$(id -u)" != "0" ]; then
  echo "请用 root 运行： sudo bash scripts/phone-passthrough.sh"
  exit 1
fi

VID=${VID:-12d1}
PID=${PID:-108a}
ISO=${ISO:-build/morion-os.iso}
LOG=${LOG:-/tmp/phone-passthrough.log}
QMP_PORT=${QMP_PORT:-4455}

[ -f "$ISO" ] || { echo "缺少 $ISO（先 make iso）"; exit 1; }

if ! lsusb -d "$VID:$PID" >/dev/null 2>&1; then
  echo "== 未发现 $VID:$PID。请确认手机已插好且开启了 USB 网络共享。当前 USB 设备："
  lsusb
  exit 1
fi

echo "== 直通设备："; lsusb -d "$VID:$PID"
echo "== 拓扑（应能看到 rndis_host / CDC Data）："; lsusb -t 2>/dev/null | sed -n '1,6p'
echo
echo "== 注意：QEMU 会从宿主内核夺走这台设备（宿主会短暂失去它的网络），QEMU 退出后自动归还。"
echo "== 启动 Morion OS（真机直通）……"

# 清掉可能残留的实例
pkill -f "qmp tcp:127.0.0.1:$QMP_PORT" 2>/dev/null || true
sleep 1
rm -f "$LOG"

setsid qemu-system-x86_64 \
  -machine q35 -m 2G \
  -bios /usr/share/edk2/x64/OVMF.4m.fd \
  -cdrom "$ISO" \
  -device nvme,serial=MORION,id=nvme0 \
  -drive file=build/nvme.img,if=none,id=n1,format=raw -device nvme-ns,drive=n1,bus=nvme0,nsid=1 \
  -drive file=build/mfs.img,if=none,id=n2,format=raw -device nvme-ns,drive=n2,bus=nvme0,nsid=2 \
  -device qemu-xhci,id=xhci \
  -device usb-host,bus=xhci.0,vendorid=0x$VID,productid=0x$PID \
  -display none -monitor none -serial "file:$LOG" -no-reboot \
  -qmp tcp:127.0.0.1:$QMP_PORT,server=on,wait=off \
  -enable-kvm > /tmp/phone-passthrough-qemu.err 2>&1 &
disown

sleep 3
if ! pgrep -f "qmp tcp:127.0.0.1:$QMP_PORT" >/dev/null; then
  echo "== QEMU 启动失败："; cat /tmp/phone-passthrough-qemu.err
  exit 1
fi

echo
echo "== 已启动。实时观察串口：  tail -f $LOG"
echo "== 重点看这些行："
echo "   xhci: hotplug ... result=net / result=other / result=net-fail"
echo "   xhci: net rndis mac=... / xhci: rndis init no response"
echo "   netstack: nicN link up (usb-tether OK)"
echo
echo "== 请在手机上：打开「USB 网络共享」→ 切走再切回设置页，观察日志。"
echo "== 停止： sudo pkill -f 'qmp tcp:127.0.0.1:$QMP_PORT'"
