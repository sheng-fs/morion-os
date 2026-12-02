//! 系统调用封装 (libuser 雏形)
//!
//! 系统调用编号须与 kernel/src/syscall.rs 保持一致。
//! ABI: 编号在 `rax`, 参数在 `rdi/rsi/rdx`, 返回值在 `rax`。

// 预留的 syscall 封装 (yield/send/recv) 后续阶段才会使用, 先抑制 dead_code 警告。
#![allow(dead_code)]

use core::arch::asm;
use core::cell::UnsafeCell;

/// 本程序所在域的 id, 由 `lib.rs` 的 `_start` 在进入 `morion_main` 前写入。
///
/// 内核把域 id 放进 RDI 交给 `_start` —— 程序自己拿不到这个参数（入口在库里），
/// 故由库代记, 需要时问 [`domain_id`]。
static mut DOMAIN_ID: u64 = u64::MAX;

/// 记录本域 id（只应由 libmorion 的 `_start` 调用）。
pub fn set_domain_id(id: u64) {
    unsafe { DOMAIN_ID = id };
}

/// 本程序所在的域 id（未初始化时为 `u64::MAX`）。
pub fn domain_id() -> u64 {
    unsafe { DOMAIN_ID }
}

pub const SYS_YIELD: u64 = 0;
pub const SYS_SLEEP: u64 = 1;
pub const SYS_SEND: u64 = 2;
pub const SYS_RECV: u64 = 3;
pub const SYS_PUTS: u64 = 4;
pub const SYS_EXIT: u64 = 5;
pub const SYS_ALLOC_PAGE: u64 = 6;
pub const SYS_SHARE_PAGE: u64 = 7;
pub const SYS_UNMAP: u64 = 8;
pub const SYS_MAP_ANON: u64 = 9;
pub const SYS_PAGE_FAULT_REPLY: u64 = 10;
pub const SYS_CALL: u64 = 12;
pub const SYS_REPLY: u64 = 13;
pub const SYS_REGISTER_IRQ: u64 = 14;
// 15..=20 与 27 曾用于「内核终端输入行」(滚动 / 退格 / 逐键编辑 / 读一行);
// G4 把输入搬进用户态屏幕控制台后**退役** —— 输入改走表尾的 SYS_KEY_PUSH / SYS_KEY_READ。
pub const SYS_MAP_MMIO: u64 = 21;
pub const SYS_PORT_IN8: u64 = 22;
pub const SYS_PORT_IN16: u64 = 23;
pub const SYS_PORT_OUT8: u64 = 24;
pub const SYS_PORT_OUT16: u64 = 25;
pub const SYS_VIRT_TO_PHYS: u64 = 26;
pub const SYS_CLEAR: u64 = 28;
pub const SYS_CAP_ISSUE: u64 = 29;
pub const SYS_CAP_LOOKUP: u64 = 30;
pub const SYS_CAP_DROP: u64 = 31;
pub const SYS_HANDLE_SEND: u64 = 32;
pub const SYS_CAP_SEND: u64 = 33;
pub const SYS_IRQ_POLL: u64 = 34;
pub const SYS_MSIX_ENABLE: u64 = 35;
pub const SYS_IRQ_WAIT: u64 = 36;
/// 加载可执行文件 (ELF64 `ET_EXEC`) 并启动, 返回新域 id (失败 `u64::MAX`)。
pub const SYS_SPAWN_ELF: u64 = 37;
/// 销毁一个域并回收它的全部资源 (`rdi = 域 id`), 成功返回 1, 失败 0。
///
/// 门禁: 需 `Capability::Spawn`, 且调用者必须是该域的**分页器** (= 加载它的那个域) ——
/// 也就是"谁加载谁负责"。所以自我销毁不可达。
pub const SYS_DOMAIN_DESTROY: u64 = 38;
/// 存活域数 (自测取证: 销毁之后应回到基线)。
pub const SYS_DOMAIN_COUNT: u64 = 39;
/// 当前空闲物理帧数。
pub const SYS_FRAME_FREE: u64 = 40;
/// 在**指定域**里加载可执行文件并启动 (E3c): `(域 id, 镜像首地址, 长度)` → 域 id / `u64::MAX`。
pub const SYS_SPAWN_ELF_AT: u64 = 41;
/// 该域是否还有存活任务: `(域 id)` → 1 / 0。
pub const SYS_DOMAIN_ALIVE: u64 = 42;
/// 自报「本服务的硬件/卷不存在」：`init` 之后不再重启本域。返回 1。
pub const SYS_MARK_ABSENT: u64 = 77;
/// 查询某域是否自报过「硬件不存在」：`rdi = 域 id` → 1/0。
pub const SYS_DOMAIN_ABSENT: u64 = 78;
/// 读取**启动分区**区间（引导分区只读策略）: `(用户缓冲)` → 1/0。
///
/// 写回 4 个 u64：`[part_lba, part_sectors, valid, 0]`。`valid == 0` 表示引导器没给出
/// 分区信息（光盘/软盘等），块服务据此不做只读标记。见 [`sys_boot_partition`]。
pub const SYS_BOOT_INFO: u64 = 79;
/// 用**引导模块内存镜像**在指定域原地重启 (E3c 后续): `(域 id)` → 域 id / `u64::MAX`。
///
/// 镜像不走用户态: 内核按域号去引导模块表里取自己那一份 (见内核 `bootinfo::ServiceModule`),
/// 故调用方只需给出目标域号。用于重启**文件服务本身** —— 它不依赖磁盘, 解掉"读盘要靠
/// 文件服务"的鸡生蛋问题。需持有 `Capability::Spawn`。
pub const SYS_SPAWN_ELF_MODULE: u64 = 43;
/// 取帧缓冲几何: `(用户缓冲指针)` → 1 / 0 (写入 [`FbInfo`])。需 `Capability::Fb`。
pub const SYS_FB_INFO: u64 = 44;
/// 把**整块帧缓冲**映射进本域: `(页对齐用户虚拟地址)` → 1 / 0。需 `Capability::Fb`。
pub const SYS_FB_MAP: u64 = 45;
/// 宣告本域**接管**显示 (内核终端停止写帧缓冲): `()` → 1 / 0。需 `Capability::Fb`。
pub const SYS_FB_TAKEOVER: u64 = 46;
/// 显示是否已交用户态 (无能力要求)。见 [`sys_console_ready`]。
pub const SYS_CONSOLE_READY: u64 = 47;
/// 把一个**按键字节**推进内核键队列: `(字节)` → 1。键盘域 (`kbd_srv`) 用。
pub const SYS_KEY_PUSH: u64 = 48;
/// **阻塞取**一个按键字节: `()` → 字节值。队列空则睡到有键为止。
pub const SYS_KEY_READ: u64 = 49;
/// 内核终端日志回滚: `(带符号行数)` → 1。正 = 向上回看, 负 = 向下。见 [`sys_console_scroll`]。
pub const SYS_CONSOLE_SCROLL: u64 = 64;
/// 读本域被授权设备的 PCI 配置空间 dword (N2): `rdi = offset` → dword; 无设备返回 `u64::MAX`。
pub const SYS_DEVICE_CONFIG_READ: u64 = 50;
/// `SYS_UNAME` (V1 版本串): `(缓冲指针, 缓冲长度, 选择)` → 写入字节数 (不含结尾 NUL), 失败 0。
///
/// `选择`: 0 = 整行 `MorionOS <release> <machine>`、1 = release、2 = 构建号。
pub const SYS_UNAME: u64 = 51;
/// 能力审计 (②): `(目标域, 槽号)` → 打包的能力 / `0`(空槽) / `u64::MAX`(越界, 表尾)。
///
/// 需 `Capability::Spawn` (只有监督者该调)。编码: 高 8 位 = `种类 + 1`, 低 56 位 = 参数
/// (`IoPort` 为 `(base << 16) | len`)。见 [`sys_cap_audit`]。
pub const SYS_CAP_AUDIT: u64 = 54;

/// 非阻塞接收 (N6): 邮箱空返回 `u64::MAX`, 否则把完整消息写回 `buf` 并返回 tag。
pub const SYS_TRY_RECV: u64 = 55;
/// 绑定网络端口 (N6): 需覆盖该端口的 `Net` 能力; 成功返回 1。
pub const SYS_NET_BIND: u64 = 56;
/// 查询网络端口归属域 (N6): 返回归属域号 (`u64::MAX` = 未绑定)。
pub const SYS_NET_OWNER: u64 = 57;
/// 控制台日志累计字节数 (Phase 0 / P0.1): 无参, 返回日志环形缓冲的绝对总量。
pub const SYS_LOG_TOTAL: u64 = 58;
/// 读控制台日志 (Phase 0 / P0.1): `a1` = 缓冲、`a2` = 长度、`a3` = 起始绝对偏移。
pub const SYS_LOG_READ: u64 = 59;
/// 日志环形缓冲里仍可读到的最老绝对偏移 (无参)。
pub const SYS_LOG_OLDEST: u64 = 65;
/// 控制台行编辑开关: `a1 != 0` 开始, `0` 结束。编辑期间别的域的输出会被内核暂存。
pub const SYS_CONSOLE_LINE_EDIT: u64 = 66;
/// **已退役**的 04b 临时 uid/gid 接口（号段保留，不分配）。
///
/// 身份已改由 [`SYS_PRINCIPAL_INFO`]/[`SYS_PRINCIPAL_BIND`]/[`SYS_PRINCIPAL_OF`]
/// 承担；用户态不再有 uid/gid 接口。
pub const SYS_CRED: u64 = 67;
/// 性能飞地运行期**设备窗口映射**（§6.2 最小切片）:
/// `(设备选择, 期望 IOVA, 窗口字节数)` → 实际 IOVA / `u64::MAX - n`（错误码）。
///
/// 调用域须持有该设备 BAR 的 `Mmio` 能力；成功时内核把 BAR 映射进本域并把已授权 DMA 块
/// 绑到独立 IOMMU 上下文。见 [`sys_enclave_map`]。
pub const SYS_ENCLAVE_MAP: u64 = 68;
/// 读本域**主体集合**（PrincipalSet）：`a1` = 缓冲 (4 × u64)。
pub const SYS_PRINCIPAL_INFO: u64 = 70;
/// 绑定目标域的主体集合：`a1` = 域号、`a2` = 缓冲 (4 × u64)，需 `Capability::Identity`。
pub const SYS_PRINCIPAL_BIND: u64 = 71;
/// 查询指定域的主体集合：`a1` = 域号、`a2` = 缓冲 (4 × u64)，需 `Capability::Identity`。
pub const SYS_PRINCIPAL_OF: u64 = 72;
/// 枚举一台**已授权设备**（设备管理器 1B）: `a1` = 索引、`a2` = 40 字节缓冲。
///
/// 成功返回 1 并把固定记录写入缓冲；无权限 / 越界 / 缓冲非法返回 0。
/// 需 `Capability::DeviceAdmin`（只授予 devmgr_srv）；记录布局见 [`DeviceRec`]。
pub const SYS_DEVICE_ENUM: u64 = 73;
/// 从**通用 DMA 池**申请物理连续、零初始化的缓冲 (1C):
/// `a1` = 字节数、`a2` = 输出缓冲 (24 字节 [`DmaBuf`])。成功返回 1, 失败 0。
/// 需 `CAP_KIND_DMA` 能力; 见 [`sys_dma_alloc`]。
pub const SYS_DMA_ALLOC: u64 = 74;
/// 释放本域经 [`SYS_DMA_ALLOC`] 得到的缓冲: `a1` = vaddr, 成功返回 1, 失败 0。
pub const SYS_DMA_FREE: u64 = 75;
/// 可被 Ctrl+C 中止的同步调用（交互式 shell 专用）: 参数同 [`SYS_CALL`]。
pub const SYS_CALL_CANCELABLE: u64 = 76;
/// 读一台 PCI 设备记录 (Phase 0 / P0.3): `a1` = 索引、`a2` = 缓冲 (3 个 u64)。
pub const SYS_PCI_INFO: u64 = 60;
/// 查询本域可用设备 (D1b): `a1` = 设备选择 (`u64::MAX` = 本域设备), 返回打包的
/// `vendor/device/class`; 无设备返回 0。需驱动资质, 普通程序只会拿到 0。
pub const SYS_DEVICE_INFO: u64 = 52;
/// ACPI S5 软关机 (真机 P0): 无参; 需 `Capability::Spawn`。
pub const SYS_POWEROFF: u64 = 61;
/// 硬重启 (真机 P0): 无参; 需 `Capability::Spawn`。
pub const SYS_REBOOT: u64 = 62;
/// 非阻塞取按键: 有键返回字节, 队列空返回 `u64::MAX`。
pub const SYS_KEY_TRY_READ: u64 = 63;

/// 本程序是否属于**无图形**构建 (V2): 由 `Makefile` 注入的 `MORION_NOGUI` 决定。
///
/// 与内核 `version.rs` 的 `IS_NOGUI` 同一约定 —— `shell` 据此决定要不要开屏幕镜像。
///
/// **SAFE 变体同样按无图形走**: 真机 bring-up 阶段不让 `gfx_srv` 接管帧缓冲
/// (见 `gfx_srv::run`), 由内核终端直接显示 —— 于是启动日志和 shell 输出**全程留在屏幕上**,
/// 一旦出错还能拍照定位; 图形控制台等真机稳定后再开。
pub const NOGUI: bool = option_env!("MORION_NOGUI").is_some() || SAFE_MODE;

/// 本程序是否属于**安装盘**构建: 由 `Makefile` 注入的 `MORION_INSTALL` 决定 (`make INSTALL=1 iso`)。
///
/// 与内核 `version.rs` 的 `IS_INSTALL` 同一约定 —— 安装盘要能把系统装进本机盘, 故这一变体里
/// `mfs_srv` 对**非空白卷**的格式化护栏默认放开 (装机要覆盖的正是盘上原有的文件系统)。
/// 日常镜像为 `false`, 护栏一字不放宽。
pub const INSTALL_MODE: bool = option_env!("MORION_INSTALL").is_some();

/// 本程序是否属于**安全模式**构建 (Phase 0 / P0.2): 由 `Makefile` 注入的 `MORION_SAFE` 决定。
///
/// 安全模式 = **真机启动专用**镜像: 真机上内核会把**本机盘**当卷挂上, 而 `app` 自测会
/// 创建/删除文件、拍快照、做分区写 —— 那等于对着你的真实系统盘动手。安全模式下 `app`
/// 自测整体跳过 (只报一行), 把"首次真机启动"的数据风险降到最低。
/// 与内核 `version.rs` 的 `IS_SAFE` 同一约定。
pub const SAFE_MODE: bool = option_env!("MORION_SAFE").is_some();

#[inline(always)]
unsafe fn syscall(n: u64, a1: u64, a2: u64, a3: u64) -> u64 {
    let ret: u64;
    asm!(
        "syscall",
        inlateout("rax") n => ret,
        // rdi/rsi/rdx 是 syscall 参数寄存器, 内核 syscall_entry 会改写它们
        // (rdi←编号, rsi←a1, rdx←a2), 故须用 inout 声明并丢弃输出, 否则
        // 编译器会假设它们跨 syscall 不变 (复用 rdi 作写地址导致页错误)。
        inout("rdi") a1 => _,
        inout("rsi") a2 => _,
        inout("rdx") a3 => _,
        // rcx/r11 被 syscall 指令本身改写; r8/r9/r10 是 caller-saved,
        // 内核 syscall_entry 并不保存它们 (会经 syscall_dispatch 被破坏)。
        // 必须声明为 clobber, 否则编译器会假设它们跨 syscall 不变。
        lateout("rcx") _,
        lateout("r11") _,
        lateout("r8") _,
        lateout("r9") _,
        lateout("r10") _,
        options(nostack)
    );
    ret
}

/// 直接发起一次系统调用 (任意号 / 任意参数)。
///
/// 供 **syscall fuzz** 与低权探针使用 —— 正常的 [syscall] 封装只暴露已登记调用,
/// 这里让调用方可以验证"未知号 / 边界参数"在内核里是**安全失败**而不是崩溃。
///
/// # Safety
///
/// 调用方必须自行保证 `n` 不会触发破坏性操作 (关机 / 写盘 / 建域 …), 且参数符合
/// 内核对该号的 ABI 约定。本函数不做任何校验 —— 它就是一条裸 `syscall` 指令。
pub unsafe fn syscall_raw(n: u64, a1: u64, a2: u64, a3: u64) -> u64 {
    syscall(n, a1, a2, a3)
}

pub fn sys_yield() {
    unsafe {
        syscall(SYS_YIELD, 0, 0, 0);
    }
}

pub fn sys_sleep(ms: u64) {
    unsafe {
        syscall(SYS_SLEEP, ms, 0, 0);
    }
}

pub fn sys_send(to: u64, tag: u64) -> u64 {
    unsafe { syscall(SYS_SEND, to, tag, 0) }
}

/// 消息 payload 固定大小 (与内核 `ipc::PAYLOAD_LEN` 一致)。
pub const PAYLOAD_LEN: usize = 96;

/// 发送带 payload 的消息 (payload 最多 `PAYLOAD_LEN` 字节, 超出部分截断)。
pub fn sys_send_payload(to: u64, tag: u64, payload: &[u8]) -> u64 {
    let mut buf = [0u8; PAYLOAD_LEN];
    let n = payload.len().min(PAYLOAD_LEN);
    buf[..n].copy_from_slice(&payload[..n]);
    unsafe { syscall(SYS_SEND, to, tag, buf.as_ptr() as u64) }
}

pub fn sys_recv() -> u64 {
    unsafe { syscall(SYS_RECV, 0, 0, 0) }
}

/// 阻塞接收一条消息, 把完整消息 (24 字节头 + `PAYLOAD_LEN` payload) 写入 `buf`,
/// 返回消息 tag。
pub fn sys_recv_msg(buf: *mut u8) -> u64 {
    unsafe { syscall(SYS_RECV, buf as u64, 0, 0) }
}

/// **非阻塞**接收一条消息 (N6): 邮箱为空立即返回 `u64::MAX`, 否则把完整消息
/// (24 字节头 + `PAYLOAD_LEN` payload) 写入 `buf` 并返回消息 tag。
pub fn sys_try_recv(buf: *mut u8) -> u64 {
    unsafe { syscall(SYS_TRY_RECV, buf as u64, 0, 0) }
}

/// 本域是否**交互式**（由 shell 置位）。为 true 时所有同步调用改用
/// `SYS_CALL_CANCELABLE`，用户在等待卡住的服务时按 Ctrl+C 可以中止。
static mut INTERACTIVE: bool = false;

/// 把本域标记为交互式（只应由 `shell` 在启动时调用一次）。
pub fn set_interactive(on: bool) {
    unsafe { INTERACTIVE = on };
}

fn interactive() -> bool {
    unsafe { INTERACTIVE }
}

pub fn sys_call(to: u64, tag: u64) -> u64 {
    let n = if interactive() {
        SYS_CALL_CANCELABLE
    } else {
        SYS_CALL
    };
    unsafe { syscall(n, to, tag, 0) }
}

/// 同步调用带 payload 的消息, 返回回复 tag。
pub fn sys_call_payload(to: u64, tag: u64, payload: &[u8]) -> u64 {
    let mut buf = [0u8; PAYLOAD_LEN];
    let n = payload.len().min(PAYLOAD_LEN);
    buf[..n].copy_from_slice(&payload[..n]);
    let call = if interactive() {
        SYS_CALL_CANCELABLE
    } else {
        SYS_CALL
    };
    unsafe { syscall(call, to, tag, buf.as_ptr() as u64) }
}

pub fn sys_reply(tag: u64) -> u64 {
    unsafe { syscall(SYS_REPLY, tag, 0, 0) }
}

pub fn sys_register_irq(irq: u64) -> u64 {
    unsafe { syscall(SYS_REGISTER_IRQ, irq, 0, 0) }
}

/// 非阻塞取走**掩码**里任意一个 MSI/MSI-X 向量的「待处理」标志: 返回命中的**向量号**, 无则 0。
///
/// 掩码位 `i` ↔ 向量 `NvmeConfig::msix_vector + i` (= 完成队列 `i` 的向量)。中断不投 IPC
/// 消息 (那会和驱动的请求邮箱混在一起), 故驱动用本调用取位: 只有中断处理器置位才能命中。
/// 需持有命中向量的 `Capability::Irq` 且是该向量的注册者。
pub fn sys_irq_poll(mask: u64) -> u64 {
    unsafe { syscall(SYS_IRQ_POLL, mask, 0, 0) }
}

/// 阻塞等待**掩码**里任意一个 MSI/MSI-X 向量的中断, 最多等 `timeout_ms` 毫秒。
///
/// 返回命中的**向量号** (据此可知是哪条队列完成), 超时返回 0 (调用方据此回退轮询)。
/// 等中断期间本域处于阻塞态, CPU 交给别的域 (通常是空闲任务 `hlt`), 不占用时间片空转 ——
/// 这正是与 `sys_irq_poll` 自旋的本质区别。需持有命中向量的 `Capability::Irq` 且是其注册者。
pub fn sys_irq_wait(mask: u64, timeout_ms: u64) -> u64 {
    unsafe { syscall(SYS_IRQ_WAIT, mask, timeout_ms, 0) }
}

/// 打开本域所属设备的 MSI-X (需在写好 MSI-X 表项后调用), 成功返回 1。
///
/// 只有该设备的驱动域能调用, 且只成功一次; 配置空间写留在内核。
pub fn sys_msix_enable() -> u64 {
    unsafe { syscall(SYS_MSIX_ENABLE, 0, 0, 0) }
}

/// MSI/MSI-X 向量段的基址（须与内核 `arch::idt::MSI_VECTOR_BASE` 一致）。
///
/// `SYS_IRQ_POLL` / `SYS_IRQ_WAIT` 的掩码**位 `i` 对应向量 `MSI_VECTOR_BASE + i`**：驱动拿到的
/// 向量段不一定从段首开始（多设备各占一段），故掩码要整体左移 `向量段基址 - MSI_VECTOR_BASE`。
pub const MSI_VECTOR_BASE: u64 = 0x50;

/// 读本域被授权设备的 PCI 配置空间 dword (`offset` 会被对齐到 4)。
///
/// 驱动靠它自行解析能力链表 (PCI 通用能力 / 厂商能力, 如 virtio 各 BAR 区域偏移) ——
/// 内核因此不必懂设备协议。没有绑定设备时返回 `u64::MAX`。
pub fn sys_device_config_read(offset: u64) -> u64 {
    unsafe { syscall(SYS_DEVICE_CONFIG_READ, offset, 0, 0) }
}

/// `SYS_ENCLAVE_MAP` 的设备选择哨兵: 申请**本域**已被绑定的那台设备
/// （= 内核 `device::DEVICE_SELF`）。
pub const ENCLAVE_DEVICE_SELF: u64 = u64::MAX;

/// `SYS_ENCLAVE_MAP` 的错误码（与内核 `device::ENCLAVE_ERR_*` 逐一对齐）。
pub const ENCLAVE_ERR_NO_DEVICE: u64 = u64::MAX;
pub const ENCLAVE_ERR_NO_CAP: u64 = u64::MAX - 1;
pub const ENCLAVE_ERR_BAD_WINDOW: u64 = u64::MAX - 2;
pub const ENCLAVE_ERR_UNSUPPORTED: u64 = u64::MAX - 3;
pub const ENCLAVE_ERR_CONFLICT: u64 = u64::MAX - 4;

/// 飞地设备窗口句柄（最小封装）。
///
/// 建立成功后:
/// - [`iova`](Self::iova) 是设备可见的 DMA 基址 —— 驱动应把它（而不是物理地址）写进
///   描述符;
/// - [`bytes`](Self::bytes) 是窗口覆盖的字节数。
///
/// BAR 寄存器仍从 `libdevice::grant::DeviceGrant::load()` 给出的 `bar_vaddr` 读取。
#[derive(Clone, Copy, Debug)]
pub struct EnclaveWindow {
    iova: u64,
    bytes: u64,
}

impl EnclaveWindow {
    /// 实际生效的 IOVA 基址（设备可见的 DMA 地址）。
    pub fn iova(&self) -> u64 {
        self.iova
    }

    /// 窗口字节数。
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

/// 申请一个**性能飞地设备窗口**（`SYS_ENCLAVE_MAP`）。
///
/// `device` 取 [`ENCLAVE_DEVICE_SELF`]（本域已绑定设备）或显式 `(bus<<16)|(dev<<8)|func`;
/// `iova` 是期望的设备可见地址（页对齐、非 0、非用户虚拟地址），`bytes` 是窗口长度
/// （页对齐、非 0、不超过已授权 DMA 块）。
///
/// 成功返回 [`EnclaveWindow`]；失败返回内核错误码（`ENCLAVE_ERR_*`），此时设备仍走原来的
/// 恒等映射，既有驱动不受影响。
pub fn sys_enclave_map(device: u64, iova: u64, bytes: u64) -> Result<EnclaveWindow, u64> {
    let ret = unsafe { syscall(SYS_ENCLAVE_MAP, device, iova, bytes) };
    // 所有错误码都从 `u64::MAX` 向下编号，而合法 IOVA 受 AGAW ≤ 57 位约束 ——
    // 因此 `>= ENCLAVE_ERR_CONFLICT`（最小的哨兵）即可判定失败。
    if ret >= ENCLAVE_ERR_CONFLICT {
        Err(ret)
    } else {
        Ok(EnclaveWindow { iova: ret, bytes })
    }
}

/// 读取本域主体集合（Principal + Grant）：返回 `[primary, role0, role1, role2]`。
///
/// 无能力门禁 —— 每个域只能查自己；别人查你要走 [`sys_principal_of`]（需 `Identity`）。
pub fn sys_principal_info() -> Option<[u64; 4]> {
    let mut set = [0u64; 4];
    let ret = unsafe { syscall(SYS_PRINCIPAL_INFO, set.as_mut_ptr() as u64, 0, 0) };
    if ret == 1 {
        Some(set)
    } else {
        None
    }
}

/// 绑定目标域的主体集合（登录会话 / 服务主体）：需 `Capability::Identity`。
pub fn sys_principal_bind(domain: u64, set: &[u64; 4]) -> u64 {
    unsafe { syscall(SYS_PRINCIPAL_BIND, domain, set.as_ptr() as u64, 0) }
}

/// 查询指定域的主体集合（文件服务按 IPC `msg.from` 取发起者）：需 `Capability::Identity`。
pub fn sys_principal_of(domain: u64) -> Option<[u64; 4]> {
    let mut set = [0u64; 4];
    let ret = unsafe { syscall(SYS_PRINCIPAL_OF, domain, set.as_mut_ptr() as u64, 0) };
    if ret == 1 {
        Some(set)
    } else {
        None
    }
}

/// 读系统名/版本/构建号 (V1), 写入 `buf`, 返回写入字节数 (不含结尾 NUL); 失败 0。
///
/// `which` 取 [`SYS_UNAME`] 的选择值; 版本常量由内核 `version.rs` **单一维护**。
pub fn sys_uname(buf: &mut [u8], which: u64) -> u64 {
    unsafe { syscall(SYS_UNAME, buf.as_ptr() as u64, buf.len() as u64, which) }
}

/// 读**启动分区**区间（引导器所在分区, 512 B 扇区）。
///
/// 返回 `Some((start_lba, sectors))`；`None` = 引导器没给出分区信息（光盘/软盘等）。
/// 块服务用它在卷表里给这个卷打 BOOT/只读标记。
pub fn sys_boot_partition() -> Option<(u64, u64)> {
    let mut out = [0u64; 4];
    let r = unsafe { syscall(SYS_BOOT_INFO, out.as_mut_ptr() as u64, 0, 0) };
    if r != 1 || out[2] == 0 || out[1] == 0 {
        return None;
    }
    Some((out[0], out[1]))
}

/// 加载可执行文件 (ELF64 `ET_EXEC`) 并启动, 返回**新域 id** (失败 `u64::MAX`)。
///
/// `image` 是完整的 ELF 镜像字节 (须在本域已映射的内存里)。内核会全量校验再映射;
/// 新域零能力, 其分页器登记为本域。需持有 `Capability::Spawn`。
pub fn sys_spawn_elf(image: &[u8]) -> u64 {
    unsafe { syscall(SYS_SPAWN_ELF, image.as_ptr() as u64, image.len() as u64, 0) }
}

/// 销毁域 `domain` 并回收它的地址空间与内核状态, 成功返回 1。
///
/// 调用者必须是它的分页器 (加载它的域), 且持有 `Capability::Spawn`。
pub fn sys_domain_destroy(domain: u64) -> u64 {
    unsafe { syscall(SYS_DOMAIN_DESTROY, domain, 0, 0) }
}

/// 当前存活域数。
pub fn sys_domain_count() -> u64 {
    unsafe { syscall(SYS_DOMAIN_COUNT, 0, 0, 0) }
}

/// 在**指定域**里加载可执行文件并启动, 成功返回该域 id (失败 `u64::MAX`)。
///
/// 目标域必须已存在且**没有存活任务** (旧实例已退出), 内核会先清空它的用户地址空间再
/// 映射新镜像 —— 于是域号不变。监督者用它把退出/崩溃的服务原地拉起来 (E3c)。
/// 需持有 `Capability::Spawn`。
pub fn sys_spawn_elf_at(domain: u64, image: &[u8]) -> u64 {
    unsafe {
        syscall(
            SYS_SPAWN_ELF_AT,
            domain,
            image.as_ptr() as u64,
            image.len() as u64,
        )
    }
}

/// 该域是否**还有存活任务**: 1 / 0 (域不存在也算 0)。
pub fn sys_domain_alive(domain: u64) -> u64 {
    unsafe { syscall(SYS_DOMAIN_ALIVE, domain, 0, 0) }
}

/// 自报「本服务的硬件/卷不存在」：init 之后不再重启本域。
pub fn sys_mark_absent() -> u64 {
    unsafe { syscall(SYS_MARK_ABSENT, 0, 0, 0) }
}

/// 查询某域是否自报过「硬件不存在」。
pub fn sys_domain_absent(domain: u64) -> u64 {
    unsafe { syscall(SYS_DOMAIN_ABSENT, domain, 0, 0) }
}

/// 用**引导模块内存镜像**在指定域原地重启, 成功返回该域 id (失败 `u64::MAX`)。
///
/// 镜像由内核按域号从引导模块表取, 不依赖磁盘 —— 文件服务 (fat32_srv / mfs_srv) 自己
/// 崩了也能被拉起来。目标域须已存在且没有存活任务 (与 `sys_spawn_elf_at` 同一前提)。
pub fn sys_spawn_elf_module(domain: u64) -> u64 {
    unsafe { syscall(SYS_SPAWN_ELF_MODULE, domain, 0, 0) }
}

/// 帧缓冲几何 (`SYS_FB_INFO` 写回的布局, 与内核 `syscall::FbInfo` 严格对应)。
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct FbInfo {
    /// 帧缓冲物理基址。
    pub addr: u64,
    /// 宽 (像素)。
    pub width: u32,
    /// 高 (像素)。
    pub height: u32,
    /// 行跨度 (像素)。
    pub stride: u32,
    /// 每像素位数。
    pub bpp: u32,
}

/// 取帧缓冲几何; 成功返回 1 并写入 `info`, 失败 0 (需 `Capability::Fb`)。
pub fn sys_fb_info(info: &mut FbInfo) -> u64 {
    unsafe { syscall(SYS_FB_INFO, info as *mut FbInfo as u64, 0, 0) }
}

/// 把整块帧缓冲映射到本域的 `vaddr` (页对齐); 成功返回 1, 失败 0 (需 `Capability::Fb`)。
pub fn sys_fb_map(vaddr: u64) -> u64 {
    unsafe { syscall(SYS_FB_MAP, vaddr, 0, 0) }
}

/// 宣告本域接管显示 (内核终端此后不再写帧缓冲); 成功返回 1 (需 `Capability::Fb`)。
pub fn sys_fb_takeover() -> u64 {
    unsafe { syscall(SYS_FB_TAKEOVER, 0, 0, 0) }
}

/// 显示是否已交用户态 (`gfx_srv` 接管过帧缓冲)。
pub fn sys_console_ready() -> bool {
    unsafe { syscall(SYS_CONSOLE_READY, 0, 0, 0) == 1 }
}

/// 当前空闲物理帧数。
pub fn sys_frame_free() -> u64 {
    unsafe { syscall(SYS_FRAME_FREE, 0, 0, 0) }
}

/// 把一个按键字节推进内核键队列 (`kbd_srv` 用; 队列满时该字节被丢弃)。
///
/// 内核不解释这个字节 —— 可打印字符 / 退格 / 回车一视同仁, 行编辑在用户态。
pub fn sys_key_push(c: u8) -> u64 {
    unsafe { syscall(SYS_KEY_PUSH, c as u64, 0, 0) }
}

/// **阻塞**取一个按键字节: 无键可用时睡眠, 由键盘域推键唤醒。
pub fn sys_key_read() -> u64 {
    unsafe { syscall(SYS_KEY_READ, 0, 0, 0) }
}

/// 滚内核终端的日志 (USB HID 键盘的方向键用): 正数向上回看, 负数向下。
pub fn sys_console_scroll(delta: i64) -> u64 {
    unsafe { syscall(SYS_CONSOLE_SCROLL, delta as u64, 0, 0) }
}

pub fn sys_alloc_page(vaddr: u64) -> u64 {
    unsafe { syscall(SYS_ALLOC_PAGE, vaddr, 0, 0) }
}

pub fn sys_share_page(vaddr: u64, to: u64) -> u64 {
    unsafe { syscall(SYS_SHARE_PAGE, vaddr, to, 0) }
}

pub fn sys_unmap(vaddr: u64) -> u64 {
    unsafe { syscall(SYS_UNMAP, vaddr, 0, 0) }
}

pub fn sys_map_anon(domain: u64, vaddr: u64) -> u64 {
    unsafe { syscall(SYS_MAP_ANON, domain, vaddr, 0) }
}

pub fn sys_page_fault_reply() -> u64 {
    unsafe { syscall(SYS_PAGE_FAULT_REPLY, 0, 0, 0) }
}

/// 把物理 MMIO 页 (`bar_paddr`, 页对齐) 映射到本域 `vaddr`, 需 Mmio 能力。
pub fn sys_map_mmio(bar_paddr: u64, vaddr: u64) -> u64 {
    unsafe { syscall(SYS_MAP_MMIO, bar_paddr, vaddr, 0) }
}

/// 从 I/O 端口 `port` 读一个字节。
pub fn sys_port_in8(port: u16) -> u8 {
    unsafe { syscall(SYS_PORT_IN8, port as u64, 0, 0) as u8 }
}

/// 从 I/O 端口 `port` 读一个字节的**原始返回值**（D0）。
///
/// 与 [`sys_port_in8`] 的区别: 不截断成 `u8` —— 无覆盖该端口的 `IoPort` 能力时内核回
/// `u64::MAX`（端口读只可能是 `0..=0xFF`），自测据此断言"端口门禁生效"。
pub fn sys_port_in8_raw(port: u16) -> u64 {
    unsafe { syscall(SYS_PORT_IN8, port as u64, 0, 0) }
}

/// 从 I/O 端口 `port` 读一个 16 位字。
pub fn sys_port_in16(port: u16) -> u16 {
    unsafe { syscall(SYS_PORT_IN16, port as u64, 0, 0) as u16 }
}

/// 向 I/O 端口 `port` 写一个字节。
pub fn sys_port_out8(port: u16, value: u8) {
    unsafe {
        syscall(SYS_PORT_OUT8, port as u64, value as u64, 0);
    }
}

/// 向 I/O 端口 `port` 写一个 16 位字。
pub fn sys_port_out16(port: u16, value: u16) {
    unsafe {
        syscall(SYS_PORT_OUT16, port as u64, value as u64, 0);
    }
}

/// 查询本域用户虚拟地址 `vaddr` 对应的物理地址 (供 NVMe PRP 使用), 失败返回 0。
pub fn sys_virt_to_phys(vaddr: u64) -> u64 {
    unsafe { syscall(SYS_VIRT_TO_PHYS, vaddr, 0, 0) }
}

/// 清屏并复位内核终端状态 (历史 / 当前行)。返回 1。
pub fn sys_clear() -> u64 {
    unsafe { syscall(SYS_CLEAR, 0, 0, 0) }
}

/// 「能力即句柄」: 为不透明对象 `obj` 签发一个句柄, 返回句柄索引 (0 起);
/// 句柄槽耗尽返回 `u64::MAX`。
pub fn sys_cap_issue(obj: u64) -> u64 {
    unsafe { syscall(SYS_CAP_ISSUE, obj, 0, 0) }
}

/// 校验句柄是否有效, 有效则返回其对象标识; 已被撤销 / 非法返回 `u64::MAX`。
pub fn sys_cap_lookup(handle: u64) -> u64 {
    unsafe { syscall(SYS_CAP_LOOKUP, handle, 0, 0) }
}

/// 撤销句柄 (关闭打开对象时调用), 成功返回 1。
pub fn sys_cap_drop(handle: u64) -> u64 {
    unsafe { syscall(SYS_CAP_DROP, handle, 0, 0) }
}

/// 「能力随 IPC 传递」: 把自己句柄 `handle` 指向的对象**移入**目标域 `to`,
/// 返回 `to` 域里的新句柄索引; 失败 / 目标域句柄槽满返回 `u64::MAX`。
///
/// 移动语义: 成功后本域的 `handle` 立即失效 (交出 fd 后自己不再持有)。
/// 前置能力 `SendTo(to)`。
pub fn sys_handle_send(to: u64, handle: u64) -> u64 {
    unsafe { syscall(SYS_HANDLE_SEND, to, handle, 0) }
}

/// 能力类型编码 (与内核 `cap::CAP_KIND_*` 一致)。
pub const CAP_KIND_SEND_TO: u64 = 0;
pub const CAP_KIND_MAP_INTO: u64 = 1;
pub const CAP_KIND_IRQ: u64 = 2;
pub const CAP_KIND_MMIO: u64 = 3;
/// `Spawn` / `Fb` 无参数, `arg` 被忽略 (与内核 `CAP_KIND_*` 一致)。
pub const CAP_KIND_SPAWN: u64 = 4;
pub const CAP_KIND_FB: u64 = 5;
/// `IoPort` (D0): `arg = (base << 16) | len`。
pub const CAP_KIND_IO_PORT: u64 = 6;
/// `Net` (N6): `arg = (port_lo << 16) | port_hi`（闭区间）。
pub const CAP_KIND_NET: u64 = 7;
/// `Identity`: **只读**查询域主体集，无参数（文件/挂载服务使用）。
pub const CAP_KIND_IDENTITY: u64 = 8;
/// `IdentityBind`: 绑定域主体集，无参数（只授予 `init` / 身份服务；`shell` 过渡持有）。
pub const CAP_KIND_IDENTITY_BIND: u64 = 9;
/// `DeviceAdmin`: 枚举已授权设备（`SYS_DEVICE_ENUM`），无参数。
pub const CAP_KIND_DEVICE_ADMIN: u64 = 10;
/// `Dma`: 通用 DMA 池（`SYS_DMA_ALLOC` / `SYS_DMA_FREE`），无参数。
pub const CAP_KIND_DMA: u64 = 11;

/// 「能力随 IPC 传递」: 把自己**持有**的能力委派给目标域 `to`, 成功返回 1。
///
/// 前置能力 `SendTo(to)`; 且必须**确实持有**要委派的能力 (无放大: 没有的能力给不出去)。
/// `kind` 取 `CAP_KIND_*`, `arg` 是该能力的参数 (目标域 id / IRQ 号 / 页对齐 MMIO 基址)。
pub fn sys_cap_send(to: u64, kind: u64, arg: u64) -> u64 {
    unsafe { syscall(SYS_CAP_SEND, to, kind, arg) }
}

/// 绑定网络端口 (N6): 调用者须持覆盖 `port` 的 [`CAP_KIND_NET`] 能力; 成功返回 1。
///
/// 绑定登记在内核侧, 供 `netstack_srv` 用 [`sys_net_owner`] 核对 `bind` 请求的发起域。
pub fn sys_net_bind(port: u16) -> u64 {
    unsafe { syscall(SYS_NET_BIND, port as u64, 0, 0) }
}

/// 查询端口 `port` 的归属域 (N6): 返回域号, 未绑定返回 `u64::MAX`。
pub fn sys_net_owner(port: u16) -> u64 {
    unsafe { syscall(SYS_NET_OWNER, port as u64, 0, 0) }
}

/// 能力审计 (②): 读域 `domain` 第 `slot` 个能力槽。返回编码见 [`SYS_CAP_AUDIT`]:
/// 非 0 = 打包的能力, `0` = 空槽, `u64::MAX` = 越界 (表尾)。需 `Capability::Spawn`。
pub fn sys_cap_audit(domain: u64, slot: u64) -> u64 {
    unsafe { syscall(SYS_CAP_AUDIT, domain, slot, 0) }
}

/// 控制台日志累计字节数 (Phase 0 / P0.1): 环形缓冲的绝对总量。
pub fn sys_log_total() -> u64 {
    unsafe { syscall(SYS_LOG_TOTAL, 0, 0, 0) }
}

/// 环形缓冲里仍可读到的最老绝对偏移 —— 读日志的起点必须取它。
pub fn sys_log_oldest() -> u64 {
    unsafe { syscall(SYS_LOG_OLDEST, 0, 0, 0) }
}

/// 行编辑开始 / 结束：编辑期间内核会暂存**其它域**的控制台输出，退出时再补显示。
///
/// 真机 SAFE 变体下 shell 的回显和各驱动日志共用内核终端的一行，不隔离就会把用户
/// 半打完的命令冲掉。
pub fn sys_console_line_edit(active: bool) -> u64 {
    unsafe { syscall(SYS_CONSOLE_LINE_EDIT, active as u64, 0, 0) }
}

/// 从绝对偏移 `start` 起把控制台日志读进 `dst`, 返回实际读取字节数 (0 = 读到头)。
pub fn sys_log_read(start: u64, dst: &mut [u8]) -> usize {
    unsafe {
        syscall(
            SYS_LOG_READ,
            dst.as_mut_ptr() as u64,
            dst.len() as u64,
            start,
        ) as usize
    }
}

/// 设备管理器记录长度（字节，与内核 `device::DEVICE_REC_BYTES` 一致）。
pub const DEVICE_REC_BYTES: usize = 40;
/// 设备管理器一次可枚举的设备上限（与内核 `device::DEVICE_TABLE_MAX` 一致）。
pub const DEVICE_MAX: usize = 32;

/// 一条**已授权设备**的固定描述（`SYS_DEVICE_ENUM` 回写 / 设备管理器 IPC 载荷）。
///
/// 布局（小端，共 40 字节）:
/// ```text
/// 0..4   owner_domain u32
/// 4      bus u8
/// 5      dev u8
/// 6      func u8
/// 7      class_code u8
/// 8..10  vendor u16
/// 10..12 device u16
/// 12     msix_vectors u8
/// 13..16 reserved [u8;3]
/// 16..24 bar0 u64        (被授权的 BAR 物理基址)
/// 24..32 bar0_len u64    (BAR 窗口字节数)
/// 32..40 dma_bytes u64   (DMA 块字节数)
/// ```
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct DeviceRec {
    pub owner_domain: u32,
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
    pub class_code: u8,
    pub vendor: u16,
    pub device: u16,
    pub msix_vectors: u8,
    pub _pad: [u8; 3],
    pub bar0: u64,
    pub bar0_len: u64,
    pub dma_bytes: u64,
}

/// 枚举第 `index` 台已授权设备到 `buf`；成功返回 `true`。
///
/// 需 `Capability::DeviceAdmin`（内核只授予 `devmgr_srv`）。越界 / 无权限返回 `false`。
pub fn sys_device_enum(index: u64, buf: &mut [u8; DEVICE_REC_BYTES]) -> bool {
    unsafe { syscall(SYS_DEVICE_ENUM, index, buf.as_mut_ptr() as u64, 0) == 1 }
}

/// DMA 池分配描述（`SYS_DMA_ALLOC` 写回，24 字节）。
///
/// 与内核 `memory::dma::DmaBuf` 严格对应: `vaddr` 在本域、`paddr` 是设备可见的
/// 物理基址（物理连续），`len` 为实际字节数（4 KiB 的整数倍）。
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct DmaBuf {
    pub vaddr: u64,
    pub paddr: u64,
    pub len: u64,
}

/// 从通用 DMA 池申请 `bytes` 字节（4 KiB 对齐、物理连续、已清零）。
///
/// 需 `Capability::Dma`; 失败（无权限 / 超配额 / 无内存）返回 `None`。
pub fn sys_dma_alloc(bytes: u64) -> Option<DmaBuf> {
    let mut buf = DmaBuf::default();
    let ret = unsafe { syscall(SYS_DMA_ALLOC, bytes, &mut buf as *mut DmaBuf as u64, 0) };
    if ret == 1 {
        Some(buf)
    } else {
        None
    }
}

/// 释放 `vaddr` 处本域登记的 DMA 分配; 成功返回 `true`。
pub fn sys_dma_free(vaddr: u64) -> bool {
    unsafe { syscall(SYS_DMA_FREE, vaddr, 0, 0) == 1 }
}

/// 读第 `i` 台 PCI 设备记录 `[ids, 位置+class, bar0]`; 越界返回 `None` (Phase 0 / P0.3)。
pub fn sys_pci_info(i: u64) -> Option<[u64; 3]> {
    let mut rec = [0u64; 3];
    let ok = unsafe { syscall(SYS_PCI_INFO, i, rec.as_mut_ptr() as u64, 0) };
    if ok == 0 {
        None
    } else {
        Some(rec)
    }
}

/// 非阻塞取一个按键字节; 队列空返回 `None`。
pub fn sys_key_try_read() -> Option<u8> {
    let v = unsafe { syscall(SYS_KEY_TRY_READ, 0, 0, 0) };
    if v == u64::MAX {
        None
    } else {
        Some(v as u8)
    }
}

/// ACPI S5 软关机; 仅在持有 `Capability::Spawn` 的域里有效。固件不接受时返回 (由调用方报错)。
pub fn sys_poweroff() {
    unsafe {
        syscall(SYS_POWEROFF, 0, 0, 0);
    }
}

/// 硬重启; 仅在持有 `Capability::Spawn` 的域里有效。
pub fn sys_reboot() {
    unsafe {
        syscall(SYS_REBOOT, 0, 0, 0);
    }
}

pub fn sys_puts(s: &str) {
    unsafe {
        syscall(SYS_PUTS, s.as_ptr() as u64, s.len() as u64, 0);
    }
}

/// 终止当前用户任务 (永不返回)。
pub fn sys_exit() -> ! {
    unsafe {
        syscall(SYS_EXIT, 0, 0, 0);
    }
    loop {
        core::hint::spin_loop();
    }
}

// ---------------------------------------------------------------------------
// 极简打印辅助 (core-only, 无分配器)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// 行缓冲打印
// ---------------------------------------------------------------------------
// 各域地址空间独立, 每个域有各自的缓冲; 单核下同一时刻仅一个域运行, 无需锁。
// 把「一行 = 多次 SYS_PUTS」合并为「一行 = 一次 SYS_PUTS」, 消除多域并发打印
// 在多次 syscall 之间被调度打断而造成的字符交错。

/// 可在 `static` 中存放可变数据的包装: 手动标记 `Sync`。
/// 安全前提: 单核 + 各域地址空间独立, 实际不存在对同一 static 的并发访问。
struct StaticCell<T>(UnsafeCell<T>);
unsafe impl<T> Sync for StaticCell<T> {}

impl<T> StaticCell<T> {
    const fn new(value: T) -> Self {
        StaticCell(UnsafeCell::new(value))
    }
    // 有意为之的内部可变性: 单核 + 各域地址空间独立, 不存在对同一 static 的
    // 并发访问, 故从 &self 返回 &mut T 是安全的, 无需改为 unsafe fn。
    #[allow(clippy::mut_from_ref)]
    fn borrow_mut(&self) -> &mut T {
        unsafe { &mut *self.0.get() }
    }
}

static PRINT_BUF: StaticCell<[u8; 256]> = StaticCell::new([0; 256]);
static PRINT_LEN: StaticCell<usize> = StaticCell::new(0);

/// 打印的唯一出口: 内核终端 (经 `SYS_PUTS`, 内核顺带写 COM1)。
fn sink(s: &str) {
    sys_puts(s);
}

/// 把字符串追加到行缓冲 (缓冲满时先提交**完整 UTF-8 前缀**, 再继续写入)。
///
/// 不能按 256 字节硬切: 切在汉字中间时这一块是非法 UTF-8, 内核 `SYS_PUTS` 会
/// 整段拒绝 —— 真机上表现为 `dmesg -t` 只剩 `tail N lines` 汇总、日志正文整块
/// 消失。回退到 `valid_up_to()` 的边界再提交, 余下字节留在缓冲里。
fn print_push(s: &str) {
    for &b in s.as_bytes() {
        let buf = PRINT_BUF.borrow_mut();
        let len = PRINT_LEN.borrow_mut();
        if *len >= buf.len() {
            let mut cut = *len;
            if let Err(e) = core::str::from_utf8(&buf[..*len]) {
                cut = e.valid_up_to();
            }
            if cut > 0 {
                let line = unsafe { core::str::from_utf8_unchecked(&buf[..cut]) };
                sink(line);
                buf.copy_within(cut..*len, 0);
                *len -= cut;
            } else {
                // 不可能: UTF-8 单字符最多 4 字节, 远小于缓冲容量。
                *len = 0;
            }
        }
        buf[*len] = b;
        *len += 1;
    }
}

/// 提交当前行缓冲 (整行一次 syscall), 然后清空。
fn print_flush() {
    let len = PRINT_LEN.borrow_mut();
    if *len > 0 {
        let buf = PRINT_BUF.borrow_mut();
        let s = unsafe { core::str::from_utf8_unchecked(&buf[..*len]) };
        sink(s);
        *len = 0;
    }
}

pub fn print(s: &str) {
    print_push(s);
}

pub fn println(s: &str) {
    print_push(s);
    print_push("\n");
    print_flush();
}

/// 立即提交当前行缓冲 (把尚未以换行结束的内容送出)。用于「行内提示符」——
/// 提示符须在用户输入前显示出来, 不能等换行。
pub fn flush() {
    print_flush();
}

/// 以十进制打印无符号整数。
pub fn print_u64(mut v: u64) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    let s = unsafe { core::str::from_utf8_unchecked(&buf[i..]) };
    print_push(s);
}

/// 以十六进制打印无符号整数。
pub fn print_hex(mut v: u64) {
    let mut buf = [0u8; 16];
    let mut i = buf.len();
    loop {
        i -= 1;
        let d = (v & 0xF) as u8;
        buf[i] = if d < 10 { b'0' + d } else { b'a' + d - 10 };
        v >>= 4;
        if v == 0 {
            break;
        }
    }
    let s = unsafe { core::str::from_utf8_unchecked(&buf[i..]) };
    print_push(s);
}
