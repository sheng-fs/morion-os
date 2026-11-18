#!/bin/bash
# syscall 边界 fuzz（低权域）: 等自测跑完 → 造 fuzz 开关 → `run /hello.mex` →
# 等 hello 打印 `FUZZ OK`; 期间任何内核 panic / 缺页 / FAILED 都判失败。
#
#   bash scripts/fuzz-syscall.sh
#
# 前置: 已 `make iso`（build/morion-os.iso 与 build/*.img 就绪）。
#
# hello 的 `run` 没有 argv（shell 把整行余下部分当文件路径），故 fuzz 用**固定模式**:
# 本脚本先在 shell 里 `touch /tmp/fuzz.go`，hello 见到该开关才跑 fuzz；PRNG 在客户机内
# （xorshift64 + 固定种子），不依赖宿主随机源，同一镜像每轮序列相同。
#
# 环境变量:
#   FUZZ_ISO=...            变体镜像 (默认 build/morion-os.iso)
#   FUZZ_LOG=...            串口日志 (默认 build/fuzz-syscall.log)
#   FUZZ_WAIT_PATTERN=...   注入前等待的串 (默认 'SELFTEST DONE'; 置空 = 固定等 50 s)
#   FUZZ_WAIT_TIMEOUT_S=... 等该串的上限 (默认 900)
#   FUZZ_TIMEOUT_S=...      `run` 之后等 `FUZZ OK` 的上限 (默认 180)
#   FUZZ_CMD_GAP=...        两条注入命令之间的间隔秒 (默认 10)
#   FUZZ_RESET_MFS=1        先把 build/mfs.img 清零 (默认保留既有卷)
#
# 退出码: 0 = 见到 `FUZZ OK` 且无故障; 1 = 超时 / 故障 / 未见 marker。
set -u
cd "$(dirname "$0")/.."

OUT_DIR=${OUT_DIR:-build}
log=${FUZZ_LOG:-$OUT_DIR/fuzz-syscall.log}
sock=/tmp/morion-fuzz.sock
mkdir -p "$(dirname "$log")"
rm -f "$log" "$sock"

QEMU=${QEMU:-qemu-system-x86_64}
BIOS=${BIOS:-/usr/share/edk2/x64/OVMF.4m.fd}
ISO=${FUZZ_ISO:-$OUT_DIR/morion-os.iso}

if [ ! -f "$ISO" ]; then
  echo "!! 缺少镜像 $ISO —— 先跑 make iso" >&2
  exit 1
fi

# 空白盘 / 分区表盘每轮重置 (同 probe-shell.sh): 保留上一轮 FS-22 格出来的 spare 主卷
# 或旧分区表, 会让自测几何断言误报 FAILED, 之后就永远等不到 SELFTEST DONE。
dd if=/dev/zero of="$OUT_DIR/spare.img" bs=1M count="${SPARE_MIB:-16}" status=none
dd if=/dev/zero of="$OUT_DIR/pt.img" bs=1M count="${PT_MIB:-64}" status=none
if [ "${FUZZ_RESET_MFS:-0}" = "1" ]; then
  dd if=/dev/zero of="$OUT_DIR/mfs.img" bs=1M count="${MFS_MIB:-256}" status=none
  echo "== 已重置 MFS 卷: $OUT_DIR/mfs.img"
fi

# 从文件加载 hello 需要根卷上有 /hello.mex (make iso 已放; 对旧镜像就地补一脚)。
if [ -f "$OUT_DIR/nvme.img" ] && [ -f "$OUT_DIR/user/hello.elf" ]; then
  mcopy -o -i "$OUT_DIR/nvme.img" "$OUT_DIR/user/hello.elf" ::/hello.mex 2>/dev/null || true
fi

# ISO9660 服务要读一份**只读副本** (同一文件不能既作 -cdrom 又被 QEMU 当块设备打开);
# 缺它时 iso9660_srv 会打 `mount FAILED`, 被本脚本的失败扫描判成故障 (同 fs-regress.sh)。
cp -f "$ISO" "$OUT_DIR/iso.img"

accel=""
if [ -r /dev/kvm ] && [ -w /dev/kvm ]; then
  accel="-enable-kvm"
else
  echo "== 无可用 /dev/kvm: 走 TCG (自测会明显变慢, 必要时调大 FUZZ_WAIT_TIMEOUT_S)"
fi

$QEMU \
  -machine q35 -m "${QEMU_MEM:-2G}" -bios "$BIOS" \
  -cdrom "$ISO" \
  -device nvme,serial=MORION,id=nvme0 \
  -drive file="$OUT_DIR/nvme.img",if=none,id=n1,format=raw -device nvme-ns,drive=n1,bus=nvme0,nsid=1 \
  -drive file="$OUT_DIR/mfs.img",if=none,id=n2,format=raw -device nvme-ns,drive=n2,bus=nvme0,nsid=2 \
  -drive file="$OUT_DIR/ext2.img",if=none,id=n3,format=raw -device nvme-ns,drive=n3,bus=nvme0,nsid=3 \
  -drive file="$OUT_DIR/parts.img",if=none,id=n4,format=raw -device nvme-ns,drive=n4,bus=nvme0,nsid=4 \
  -drive file="$OUT_DIR/exfat.img",if=none,id=n5,format=raw -device nvme-ns,drive=n5,bus=nvme0,nsid=5 \
  -drive file="$OUT_DIR/spare.img",if=none,id=n6,format=raw -device nvme-ns,drive=n6,bus=nvme0,nsid=6 \
  -drive file="$OUT_DIR/pt.img",if=none,id=n7,format=raw -device nvme-ns,drive=n7,bus=nvme0,nsid=7 \
  -drive file="$OUT_DIR/iso.img",if=none,id=n8,format=raw,readonly=on -device nvme-ns,drive=n8,bus=nvme0,nsid=8 \
  -netdev user,id=n0 -device virtio-net-pci,netdev=n0,mac=52:54:00:12:34:56 \
  -netdev user,id=n1 -device e1000e,netdev=n1,mac=52:54:00:aa:bb:cc \
  -netdev user,id=n2 -device e1000,netdev=n2,mac=52:54:00:dd:ee:ff \
  -display none -monitor unix:"$sock",server,nowait -serial file:"$log" -no-reboot \
  ${accel} ${QEMU_EXTRA:-} &
qpid=$!

python3 - "$sock" "$log" "$qpid" "${FUZZ_WAIT_PATTERN-SELFTEST DONE}" \
  "${FUZZ_WAIT_TIMEOUT_S:-900}" "${FUZZ_TIMEOUT_S:-180}" "${FUZZ_CMD_GAP:-10}" <<'PY'
import os, socket, sys, time

sock, logpath, qpid, wait_pat, wait_to, fuzz_to, cmd_gap = (
    sys.argv[1], sys.argv[2], int(sys.argv[3]), sys.argv[4],
    float(sys.argv[5]), float(sys.argv[6]), float(sys.argv[7]))

s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
for _ in range(60):
    try:
        s.connect(sock)
        break
    except OSError:
        time.sleep(1)
else:
    print("monitor connect FAILED", flush=True)
    sys.exit(1)

SPECIAL = {"/": "slash", " ": "spc", ".": "dot", "-": "minus", "_": "shift-minus",
           "+": "shift-equal", "=": "equal", "'": "apostrophe", ":": "shift-semicolon"}


def key_of(ch):
    if ch in SPECIAL:
        return SPECIAL[ch]
    if ch.isupper():
        return "shift-" + ch.lower()
    return ch


def log_text():
    try:
        with open(logpath, "r", errors="ignore") as fh:
            return fh.read()
    except OSError:
        return ""


def alive():
    return os.path.exists("/proc/%d" % qpid)


def keys(line):
    for ch in line:
        s.sendall(("sendkey %s\n" % key_of(ch)).encode())
        time.sleep(0.5)
    s.sendall(b"sendkey ret\n")
    time.sleep(cmd_gap)


if wait_pat:
    t0 = time.time()
    deadline = t0 + wait_to
    seen = False
    while time.time() < deadline:
        # QEMU 中途退出 (panic 之后 -no-reboot 直接退出) 就别白等满超时。
        if not alive():
            print("wait: QEMU exited, stop waiting for %r" % wait_pat, flush=True)
            sys.exit(1)
        text = log_text()
        if wait_pat in text:
            seen = True
            break
        if "KERNEL PANIC" in text or "KERNEL PAGE FAULT" in text:
            print("wait: kernel fault before injection", flush=True)
            sys.exit(1)
        time.sleep(2)
    print("wait: %r %s (%.0f s)" % (wait_pat, "seen" if seen else "TIMEOUT",
                                    time.time() - t0), flush=True)
    if not seen:
        sys.exit(1)
else:
    time.sleep(50)

# 固定模式: 先造开关, 再加载 hello (argv 不可用, 见脚本头注释)。
keys("touch /tmp/fuzz.go")
if "touch: failed" in log_text():
    print("inject: touch /tmp/fuzz.go FAILED", flush=True)
    sys.exit(1)
keys("run /hello.mex")

t0 = time.time()
deadline = t0 + fuzz_to
ok = False
while time.time() < deadline:
    if not alive():
        print("fuzz: QEMU exited before marker", flush=True)
        break
    text = log_text()
    if "FUZZ OK" in text:
        ok = True
        break
    if "run: cannot load" in text:
        print("fuzz: shell could not load /hello.mex", flush=True)
        break
    if "KERNEL PANIC" in text or "KERNEL PAGE FAULT" in text:
        print("fuzz: kernel fault while fuzzing", flush=True)
        break
    time.sleep(1)

print("fuzz: %r %s (%.0f s)" % ("FUZZ OK", "seen" if ok else "TIMEOUT",
                                time.time() - t0), flush=True)
sys.exit(0 if ok else 1)
PY
rc=$?

sleep 2
kill "$qpid" 2>/dev/null
wait "$qpid" 2>/dev/null

# 判定: 必有 marker, 且没有内核/用户故障行 (滤掉 gfx_srv 未就绪时的无害竞态提示)。
marker=$(grep -oE 'FUZZ OK calls=[0-9]+ seed=0x[0-9a-f]+' "$log" 2>/dev/null | tail -1)
harmless='screen console mirror FAILED'
faults=$(grep -nEi 'KERNEL PANIC|KERNEL PAGE FAULT|user protection fault|domain [0-9]+ fault|FAILED' \
  "$log" 2>/dev/null | grep -v "$harmless" || true)

echo "== 日志: $log"
echo "== fuzz 相关输出:"
grep -nE 'fuzz:|FUZZ OK|run: loaded|touch: created' "$log" 2>/dev/null | tail -10 || echo "(无)"
echo "== FUZZ marker: ${marker:-（未见）}"
if [ -n "$faults" ]; then
  echo "== 故障行:"
  echo "$faults"
else
  echo "== 故障行: (无)"
fi

if [ -n "$marker" ] && [ -z "$faults" ] && [ "$rc" -eq 0 ]; then
  echo "== PASS"
  exit 0
fi
echo "== FAIL"
exit 1
