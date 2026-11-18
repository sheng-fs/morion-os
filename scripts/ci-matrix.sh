#!/bin/bash
# 可靠性 / CI 矩阵: 把现有的构建与 QEMU 回归按镜像变体组合起来跑, 输出汇总表,
# 任一环节失败则以 1 退出。
#
#   bash scripts/ci-matrix.sh                 # 默认 = --build-only (只编译检查, 不跑 QEMU)
#   bash scripts/ci-matrix.sh --build-only    # 同上, 快 (PR 门禁)
#   bash scripts/ci-matrix.sh --full          # 各变体建 ISO; default/nogui 另跑 fs-regress
#   bash scripts/ci-matrix.sh --only nogui    # 只跑一个变体 (default|nogui|safe|install)
#
# 变体与 Makefile 一致 (编译期环境变量 + 独立 OUT_DIR):
#   default  -> build/            (无额外变量)
#   nogui    -> build/nogui/      NOGUI=1
#   safe     -> build/safe/       SAFE=1   (真机安全模式; app 自测整体跳过, 故不跑回归)
#   install  -> build/install/    INSTALL=1
#
# --full 的回归范围: default / nogui 各跑一次 fs-regress.sh; safe / install 只构建,
# 汇总表里明确标成 PASS(build)。SAFE 变体本来就会跳过 app 自测, 跑回归也等不到
# `SELFTEST DONE`, 硬跑只会得到一个假的失败。
#
# 判据完全沿用 scripts/fs-regress.sh (不另造一套):
#   - `SELFTEST DONE` ≥ 1
#   - `FAILED` / `PANIC` = 0 (滤掉无害的 `screen console mirror FAILED` 竞态提示)
#   - `cap-audit: OK` 出现
# 回归是否通过以 fs-regress.sh 的退出码为准 (它还含 sgdisk / 驱动 marker 等判据)。
#
# 产物 (全部在 build/ci-matrix/ 下, 按变体命名, 不会互相覆盖):
#   <variant>.log         构建日志 (开始/结束时间 + 命令 + 退出码)
#   <variant>.regress.log fs-regress.sh 的 QEMU 串口日志 (即"回归日志", marker 从中判)
#   <variant>.regress.out fs-regress.sh 的 stdout 汇总
#
# 环境变量:
#   CI_MATRIX_ALLOW_TCG=1  无 /dev/kvm 时仍跑回归 (TCG, 很慢; 默认跳过并标 SKIP)
#   REGRESS_TIMEOUT_S     透传给 fs-regress.sh (默认 600 s)
#   QEMU / BIOS / OVMF_CODE / OVMF_VARS  同 fs-regress.sh
set -uo pipefail
cd "$(dirname "$0")/.."

MATRIX_DIR=build/ci-matrix
VARIANTS=(default nogui safe install)

usage() {
  cat <<'EOF'
用法: bash scripts/ci-matrix.sh [--build-only | --full] [--only <variant>]

  (无参数)           等同于 --build-only
  --build-only       各变体只跑 make check, 不启动 QEMU (PR 门禁, 快)
  --full             各变体构建 ISO; default / nogui 另跑 scripts/fs-regress.sh
                     (safe / install 只构建, 在汇总里标 PASS(build))
  --only <variant>   只跑一个变体: default | nogui | safe | install
  -h, --help         显示本帮助

变体 (与 Makefile 一致):
  default  build/          -
  nogui    build/nogui/    NOGUI=1
  safe     build/safe/     SAFE=1    (app 自测整体跳过, 不跑回归)
  install  build/install/  INSTALL=1

日志: build/ci-matrix/<variant>.log (构建) / <variant>.regress.log (QEMU 串口) /
      <variant>.regress.out (回归 stdout 汇总)。已有同名日志先改名为 *.prev。

环境变量: REGRESS_TIMEOUT_S 透传给 fs-regress.sh;
          CI_MATRIX_ALLOW_TCG=1 无 /dev/kvm 时仍跑回归 (TCG, 很慢)。
退出码: 0 = 全部通过 (SKIP 不算失败); 1 = 有构建 / 回归 / marker 失败; 2 = 参数错误。
EOF
}

variant_vars() {
  case "$1" in
    default) echo "" ;;
    nogui) echo "NOGUI=1" ;;
    safe) echo "SAFE=1" ;;
    install) echo "INSTALL=1" ;;
  esac
}

variant_dir() {
  case "$1" in
    default) echo "build" ;;
    *) echo "build/$1" ;;
  esac
}

# --full 下真正跑 QEMU 回归的变体。SAFE 会跳过 app 自测 (见 Makefile), 故排除。
regression_planned() {
  case "$1" in
    default | nogui) return 0 ;;
    *) return 1 ;;
  esac
}

valid_variant() {
  local v
  for v in "${VARIANTS[@]}"; do [ "$v" = "$1" ] && return 0; done
  return 1
}

mode="build"
mode_set=""
only=""
while [ $# -gt 0 ]; do
  case "$1" in
    --build-only)
      if [ "$mode_set" = "full" ]; then
        echo "!! --build-only 与 --full 不能同时给出" >&2
        exit 2
      fi
      mode="build"; mode_set="build" ;;
    --full)
      if [ "$mode_set" = "build" ]; then
        echo "!! --build-only 与 --full 不能同时给出" >&2
        exit 2
      fi
      mode="full"; mode_set="full" ;;
    --only)
      if [ $# -lt 2 ]; then
        echo "!! --only 需要一个变体名: default|nogui|safe|install" >&2
        exit 2
      fi
      only="$2"; shift ;;
    --only=*) only="${1#*=}" ;;
    -h | --help) usage; exit 0 ;;
    *)
      echo "!! 未知参数: $1" >&2
      usage >&2
      exit 2 ;;
  esac
  shift
done
if [ -n "$only" ] && ! valid_variant "$only"; then
  echo "!! 未知变体: $only (可选: ${VARIANTS[*]})" >&2
  exit 2
fi

mkdir -p "$MATRIX_DIR" || { echo "!! 无法创建 $MATRIX_DIR" >&2; exit 2; }

# 清空/覆盖前先确认路径真的在 build/ci-matrix/ 下 (幂等, 也不碰用户别处的日志)。
safe_log_path() {
  case "$1" in
    "$MATRIX_DIR"/*) return 0 ;;
    *) echo "!! 拒绝写入 $MATRIX_DIR 之外的日志: $1" >&2; return 1 ;;
  esac
}
preserve_prev() {
  local f=$1
  safe_log_path "$f" || return 1
  [ -f "$f" ] && mv -f "$f" "$f.prev"
  return 0
}

# ---------- QEMU / OVMF / KVM 预检 ----------
qemu_bin=${QEMU:-qemu-system-x86_64}
qemu_reason=""
if ! command -v "$qemu_bin" >/dev/null 2>&1; then
  qemu_reason="未找到 QEMU ($qemu_bin)"
elif [ -n "${OVMF_CODE:-}" ] || [ -n "${OVMF_VARS:-}" ]; then
  if [ -z "${OVMF_CODE:-}" ] || [ -z "${OVMF_VARS:-}" ]; then
    qemu_reason="OVMF_CODE 与 OVMF_VARS 必须同时设置"
  elif [ ! -f "$OVMF_CODE" ] || [ ! -f "$OVMF_VARS" ]; then
    qemu_reason="OVMF CODE/VARS 文件不存在"
  fi
else
  bios=${BIOS:-/usr/share/edk2/x64/OVMF.4m.fd}
  [ -f "$bios" ] || qemu_reason="OVMF 缺失: $bios"
fi
if [ -z "$qemu_reason" ] && ! { [ -r /dev/kvm ] && [ -w /dev/kvm ]; }; then
  if [ "${CI_MATRIX_ALLOW_TCG:-0}" = "1" ]; then
    echo "== 无 /dev/kvm: 按 CI_MATRIX_ALLOW_TCG=1 走 TCG 回归 (会明显变慢)"
  else
    qemu_reason="无可用 /dev/kvm (TCG 太慢; 设 CI_MATRIX_ALLOW_TCG=1 可强制跑)"
  fi
fi

echo "== CI 矩阵: mode=$mode${only:+ only=$only} 日志目录=$MATRIX_DIR"
echo "== 开始时间: $(date '+%F %T')"
if [ "$mode" = "full" ]; then
  if [ -n "$qemu_reason" ]; then
    echo "!! 回归将标记为 SKIP: $qemu_reason"
  else
    echo "== QEMU 预检通过 (KVM/OVMF 可用)"
  fi
fi

run_variants=("${VARIANTS[@]}")
[ -n "$only" ] && run_variants=("$only")

# --full 且要跑回归时, 先把共享的磁盘镜像备好 (变体 ISO 共用 build/*.img, 见
# docs/dev-workflow.md §2「变体镜像入口」)。
need_regress=0
for v in "${run_variants[@]}"; do
  [ "$mode" = "full" ] && regression_planned "$v" && need_regress=1
done
if [ "$need_regress" = "1" ] && [ -z "$qemu_reason" ]; then
  img_log="$MATRIX_DIR/images.log"
  preserve_prev "$img_log" || exit 1
  img_cmd=(make OUT_DIR=build build/nvme.img build/ext2.img build/parts.img build/exfat.img)
  echo "== [images] 开始: $(date '+%F %T')"
  echo "== [images] 命令: ${img_cmd[*]}" | tee -a "$img_log"
  t0=$(date +%s)
  "${img_cmd[@]}" 2>&1 | tee -a "$img_log"
  rc=${PIPESTATUS[0]}
  echo "== [images] 退出码: $rc, 耗时: $(($(date +%s) - t0)) s" | tee -a "$img_log"
  if [ "$rc" -ne 0 ]; then
    qemu_reason="共享磁盘镜像构建失败 (见 $img_log)"
    echo "!! $qemu_reason"
  fi
fi

declare -A B_STAT R_STAT M_STAT RESULT NOTE
failed=0

for variant in "${run_variants[@]}"; do
  dir=$(variant_dir "$variant")
  vars=$(variant_vars "$variant")
  build_log="$MATRIX_DIR/$variant.log"
  reg_log="$MATRIX_DIR/$variant.regress.log"
  reg_out="$MATRIX_DIR/$variant.regress.out"

  preserve_prev "$build_log" || exit 1
  preserve_prev "$reg_log" || exit 1
  preserve_prev "$reg_out" || exit 1

  if [ "$mode" = "full" ]; then
    build_target=iso
  else
    build_target=check
  fi

  build_cmd=(make OUT_DIR="$dir")
  [ -n "$vars" ] && build_cmd+=("$vars")
  build_cmd+=("$build_target")

  {
    echo "== [$variant] 变体参数: ${vars:-<无>}  OUT_DIR=$dir"
    echo "== [$variant] 开始: $(date '+%F %T')"
    echo "== [$variant] 命令: ${build_cmd[*]}"
  } | tee -a "$build_log"

  t0=$(date +%s)
  "${build_cmd[@]}" 2>&1 | tee -a "$build_log"
  rc=${PIPESTATUS[0]}
  dur=$(($(date +%s) - t0))
  echo "== [$variant] 构建退出码: $rc, 耗时: ${dur} s, 结束: $(date '+%F %T')" | tee -a "$build_log"

  if [ "$rc" -eq 0 ]; then
    B_STAT[$variant]="ok"
  else
    B_STAT[$variant]="FAIL"
    R_STAT[$variant]="-"
    M_STAT[$variant]="-"
    RESULT[$variant]="FAIL"
    NOTE[$variant]="构建失败 (见 $build_log)"
    failed=1
    continue
  fi

  if [ "$mode" != "full" ] || ! regression_planned "$variant"; then
    R_STAT[$variant]="skipped"
    M_STAT[$variant]="-"
    RESULT[$variant]="PASS(build)"
    if [ "$mode" != "full" ]; then
      NOTE[$variant]="--build-only: 不跑 QEMU"
    else
      NOTE[$variant]="full: 仅构建 (SAFE 跳过 app 自测 / INSTALL 节省时间)"
    fi
    continue
  fi

  if [ -n "$qemu_reason" ]; then
    R_STAT[$variant]="SKIP"
    M_STAT[$variant]="-"
    RESULT[$variant]="PASS(build)"
    NOTE[$variant]="回归 SKIP: $qemu_reason"
    continue
  fi

  iso="$dir/morion-os.iso"
  if [ ! -f "$iso" ]; then
    R_STAT[$variant]="SKIP"
    M_STAT[$variant]="-"
    RESULT[$variant]="FAIL"
    NOTE[$variant]="ISO 不存在: $iso"
    failed=1
    continue
  fi

  echo "== [$variant] 回归开始: $(date '+%F %T')"
  echo "== [$variant] 命令: OUT_DIR=build REGRESS_ISO=$iso bash scripts/fs-regress.sh $reg_log"
  echo "== [$variant] 命令: OUT_DIR=build REGRESS_ISO=$iso bash scripts/fs-regress.sh $reg_log" >>"$reg_out"
  t0=$(date +%s)
  OUT_DIR=build REGRESS_ISO="$iso" bash scripts/fs-regress.sh "$reg_log" 2>&1 | tee -a "$reg_out"
  rc=${PIPESTATUS[0]}
  dur=$(($(date +%s) - t0))
  echo "== [$variant] 回归退出码: $rc, 耗时: ${dur} s, 结束: $(date '+%F %T')" | tee -a "$reg_out"

  if [ "$rc" -eq 0 ]; then
    R_STAT[$variant]="ok"
  else
    R_STAT[$variant]="FAIL"
  fi

  # marker 判据与 fs-regress.sh 保持一致, 不另造一套。
  harmless='screen console mirror FAILED'
  done_n=$(grep -c 'SELFTEST DONE' "$reg_log" 2>/dev/null || true)
  fail_n=$(grep -E 'FAILED|PANIC' "$reg_log" 2>/dev/null | grep -cv "$harmless" || true)
  done_n=${done_n:-0}
  fail_n=${fail_n:-0}
  cap_ok=0
  grep -q 'cap-audit: OK' "$reg_log" 2>/dev/null && cap_ok=1

  if [ "$done_n" -ge 1 ] && [ "$fail_n" -eq 0 ] && [ "$cap_ok" -eq 1 ]; then
    M_STAT[$variant]="ok"
  else
    M_STAT[$variant]="FAIL"
  fi

  if [ "$rc" -eq 0 ] && [ "${M_STAT[$variant]}" = "ok" ]; then
    RESULT[$variant]="PASS"
  else
    RESULT[$variant]="FAIL"
    failed=1
    NOTE[$variant]="回归/marker 失败 (SELFTEST DONE=$done_n, FAILED/PANIC=$fail_n, cap-audit=$cap_ok)"
  fi
done

echo ""
echo "== 汇总 ($(date '+%F %T')) =="
printf '%-9s %-7s %-12s %-8s %s\n' variant build regression markers result
for variant in "${run_variants[@]}"; do
  printf '%-9s %-7s %-12s %-8s %s\n' \
    "$variant" "${B_STAT[$variant]:--}" "${R_STAT[$variant]:--}" \
    "${M_STAT[$variant]:--}" "${RESULT[$variant]:--}"
done
echo ""
for variant in "${run_variants[@]}"; do
  [ -n "${NOTE[$variant]:-}" ] && echo "  $variant: ${NOTE[$variant]}"
  echo "  日志: $MATRIX_DIR/$variant.log"
  [ -f "$MATRIX_DIR/$variant.regress.log" ] && echo "         $MATRIX_DIR/$variant.regress.log"
  [ -f "$MATRIX_DIR/$variant.regress.out" ] && echo "         $MATRIX_DIR/$variant.regress.out"
done

if [ "$failed" -ne 0 ]; then
  echo ""
  echo "== 结果: FAIL"
  exit 1
fi
echo ""
echo "== 结果: PASS"
exit 0
