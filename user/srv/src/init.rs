//! 域 14 — init (监督者服务, E3c / E3c 后续)
//!
//! 引导期服务域由内核加载**一次**，之后没人管：任务退出后域还在 (它是引导域白名单，
//! 不会被"退出即回收")，于是那个服务就永远没了。init 补上这一环 —— 它持
//! `Capability::Spawn`，周期巡检一批"长期驻留"的服务域 (`SYS_DOMAIN_ALIVE`)，发现实例
//! 不在了就把它**原地重启**：域号不变，于是所有按域号寻址的地方 (libvfs 里写死的
//! `FAT32_DOMAIN=6`、shell 直接 `SendTo(5)`…) 都不受影响。
//!
//! # 两个镜像来源 (E3c 后续)
//!
//! 重启优先用**引导模块内存镜像** (`SYS_SPAWN_ELF_MODULE`): 引导器把服务 ELF 读进
//! `LOADER_DATA` 页、经 `BootInfo` 模块表交给内核 (E3b)，与内核同生命周期、**不依赖磁盘**。
//! 这条路径让 init 能重启**文件服务本身** (fat32_srv / mfs_srv) —— 若只能用盘上镜像，
//! "读盘要靠文件服务、文件服务死了没法自救"就是个死结。
//!
//! 内存镜像不可用 (旧引导器没打包该服务) 时才回退到盘上镜像
//! (`/system/services/<name>.elf`, 走 `SYS_SPAWN_ELF_AT`)，并打印来源以便区分。
//!
//! # 为什么是轮询而不是内核回调
//!
//! 内核里加"退出通知"要么引入回调注册表，要么让内核认识"服务"这个纯用户态概念 —— 与
//! E2b 之后"内核只提供机制"的方向相反。轮询的代价是一个 `SYS_SLEEP(40ms)` 加每个被监督
//! 域一次 `SYS_DOMAIN_ALIVE`，可以忽略 (块层统计 `irq_cmds`/`poll_cmds` 不受任何影响)。
//!
//! # 监督范围
//!
//! 监督**长期驻留、且镜像能自举**的服务: pager / echo / kbd / fat32_srv / mount_srv /
//! tmpfs_srv / mfs_srv / ext2_srv / exfat_srv / gfx_srv / net_srv。刻意不在列的两类:
//!
//! - **block_srv (域 5)**: 内核为它映射了 NVMe 配置页与 DMA 帧，`domain::reset` 会把那些
//!   映射连同**物理帧**一起还给帧分配器，甚至把 BAR0 的 MMIO 地址当成 RAM 交出去 ——
//!   重启它等于先破坏内核侧的设备状态。真要监督它，得先让 reset 跳过内核保留映射。
//! - **sender / receiver / app / shell**: 它们按设计会**正常退出** (演示/自测跑完就返回)，
//!   监督它们等于无休止重启。
//!
//! **gfx_srv (域 15)** 原也因 reset 隐患排除在外，现已纳入 —— 它带来两个配套前提: ① 帧缓冲
//! 被登记为**内核保留区间** (内核 `frame_allocator` 的 `pin_range`)，`domain::reset` 不会再把
//! 它当普通帧释放; ② 客户端库 ([`morion::gfx`]) 在服务重启后会**重建共享会话** (重发
//! `SYS_SHARE_PAGE`)，且 `ipc::call` 在目标域无存活任务时**失败返回**而非永久挂起 ——
//! 三者缺一，重启后的屏幕要么涂花、要么陷入崩溃循环、要么把客户端卡死。

use libdevmodel::{Class, DriverManifest, ManifestAdmission, DRIVER_ABI_VERSION};
use morion::exec;
use morion::identity;
use morion::syscall::*;

/// 被监督的服务: `(域号, 盘上镜像名)`。
///
/// 域号是 ABI (见内核对域布局的注释)，与 `kernel/src/main.rs` 建域顺序一致。盘上镜像名只
/// 在内存镜像不可用时用作回退路径。
const SUPERVISED: [(u64, &str); 17] = [
    (2, "pager"),
    (3, "echo"),
    (4, "kbd"),
    (6, "fat32_srv"),
    (9, "mount_srv"),
    (10, "tmpfs_srv"),
    (11, "mfs_srv"),
    (12, "ext2_srv"),
    (13, "exfat_srv"),
    (15, "gfx_srv"),
    (16, "net_srv"),
    (21, "netstack_srv"),
    (22, "e1000e_srv"),
    (23, "httpd_srv"),
    (24, "e1000_srv"),
    (25, "wifi_srv"),
    (28, "devmgr_srv"),
];

/// 巡检周期 (ms)。
const POLL_MS: u64 = 40;

/// init 监督的**驱动域**的 manifest 表（ABI 准入门禁）。
///
/// 这不是动态设备发现：manifest 是**静态声明**，只回答「这个驱动域与宿主 ABI 是否
/// 兼容」。启动镜像由内核加载，init 拦不住首次加载；但 init 是唯一持有
/// `Capability::Spawn` 的重启者，故在**每次重启前**以及启动后先做一遍准入核对，
/// ABI 不匹配就拒绝重启（并打印 `init: driver <id> abi mismatch`）。
///
/// 只登记 [`SUPERVISED`] 里实际存在的驱动域；block(5) / ahci(18) / xhci(19) /
/// r8169(26) / hda(27) 不在监督表里，故这里不写（写了也永远不会被调用）。
const DRIVER_MANIFESTS: [(u64, DriverManifest); 6] = [
    (4, DriverManifest::new("kbd", Class::Input, 20, 0, 0)),
    (16, DriverManifest::new("net_srv", Class::Net, 10, 0, 0)),
    (22, DriverManifest::new("e1000e_srv", Class::Net, 10, 0, 0)),
    (24, DriverManifest::new("e1000_srv", Class::Net, 10, 0, 0)),
    (25, DriverManifest::new("wifi_srv", Class::Wlan, 10, 0, 0)),
    (
        28,
        DriverManifest::new("devmgr_srv", Class::Platform, 10, 0, 0),
    ),
];

/// 每个 manifest 是否已打印过「准入成功」—— 保证每域只一行，重启时不刷屏。
static mut MANIFEST_OK: [bool; DRIVER_MANIFESTS.len()] = [false; DRIVER_MANIFESTS.len()];

/// 盘上服务目录 (FAT32 根卷)。
const SERVICE_DIR: &str = "/system/services/";

/// r8169_srv 的固定域号 (内核 `main.rs` 建域顺序; 它不在 `BOOT_DOMAINS` 里,
/// 但仍是引导期静态域, 由 `cap/ipc/pager::add_domain` 单独补行)。
const R8169_DOMAIN: u64 = 26;

/// 一条最小权限规则。
///
/// 规则只有两种, 且**默认拒绝**写在 `holder_allowed` 的兜底分支里:
/// - [`Rule::Routine`]: 常规流通能力 (`SendTo` / `MapInto`), 任意存活域可持有 ——
///   包括运行时 `SYS_SPAWN_ELF` 建的 29… 域 (它们按设计就要访问文件服务);
/// - [`Rule::Only`]: 特权能力, **只有列出的静态域**可持有。
///
/// **动态域 (≥ 29) 的判定规则**: 它们不会出现在任何 `Only` 白名单里 (白名单只列
/// 静态域号), 故一旦持有 `Spawn` / `MMIO` / `Fb` / `IoPort` / `Irq` / `Net` 中
/// 任意一种, 审计即记 `VIOLATION`。这不是"忘了登记"——新加的运行时域**必须**
/// 走 `Routine` 种类; 要授予特权能力, 得同时在这里显式登记它的域号 (并说明理由)。
enum Rule {
    Routine,
    Only(&'static [u64]),
}

/// 最小权限策略 (② 能力审计): **按种类**登记规则; 未登记的种类一律拒绝。
///
/// 覆盖内核当前全部 12 种能力 (`CAP_KIND_SEND_TO/MAP_INTO/IRQ/MMIO/SPAWN/FB/IO_PORT/NET/IDENTITY/IDENTITY_BIND/DEVICE_ADMIN/DMA`)。
/// 今后新增能力种类而这里没登记时, `holder_allowed` 的兜底分支会把它判成违规 ——
/// 不会再像旧策略那样"白名单外的种类默认放行"。
///
/// 判据来源: 内核 `main.rs` / `device.rs` 引导期 `cap::grant` 的实际签发
/// (域号见 `main.rs` 的域布局注释)。
const POLICY: [(u64, Rule); 12] = [
    // 常规流通能力: 任意域 (含动态 spawn) 可持有。
    (CAP_KIND_SEND_TO, Rule::Routine),
    (CAP_KIND_MAP_INTO, Rule::Routine),
    // 中断: 仅静态驱动 —— kbd(4, IRQ1) / block(5, NVMe MSI-X) / net(16, virtio-net MSI-X)
    // / vblk(17, MSI-X)。
    (CAP_KIND_IRQ, Rule::Only(&[4, 5, 16, 17])),
    // MMIO: 仅设备驱动 block(5) / net(16) / vblk(17) / ahci(18) / xhci(19) / e1000e(22)
    // / e1000(24) / r8169(26) / **hda(27)**。
    (
        CAP_KIND_MMIO,
        Rule::Only(&[5, 16, 17, 18, 19, 22, 24, R8169_DOMAIN, 27]),
    ),
    // 造进程: 仅 app(7) / shell(8) / init(14) —— 其余域一概不该有。
    (CAP_KIND_SPAWN, Rule::Only(&[7, 8, 14])),
    // 帧缓冲: 全局唯一凭证, 仅 gfx_srv(15)。
    (CAP_KIND_FB, Rule::Only(&[15])),
    // I/O 端口: block(5, IDE PIT) / kbd(4, PS/2 键盘+鼠标) / mfs(11) / exfat(13) (CMOS RTC)。
    (CAP_KIND_IO_PORT, Rule::Only(&[4, 5, 11, 13])),
    // 网络端口: 仅 app(7) / shell(8) 的客户端源端口段 + httpd(23) 的 :80。
    (CAP_KIND_NET, Rule::Only(&[7, 8, 23])),
    // 身份**只读**查询: fat32(6) / mount(9) / mfs(11) 按 msg.from 查主体;
    // init(14) 也需要读。
    (CAP_KIND_IDENTITY, Rule::Only(&[6, 9, 11, 14])),
    // 身份**写**（绑定）: init(14) 是信任根; shell(8) 在 auth 落地前代理
    // 登录会话的主体绑定。只读服务拿不到这张凭证。
    (CAP_KIND_IDENTITY_BIND, Rule::Only(&[8, 14])),
    // 设备管理: 只读枚举已授权设备, 仅 devmgr_srv(28)。
    (CAP_KIND_DEVICE_ADMIN, Rule::Only(&[28])),
    // 通用 DMA 池: 现阶段只授予自测域 app(7); 驱动接入池时再按需加域。
    (CAP_KIND_DMA, Rule::Only(&[7])),
];

/// 正向要求: 这些域**必须**持有这些能力 (缺了说明授权遗漏或审计读取失灵)。
///
/// 有它"审计通过"才不是空话 —— 若 `SYS_CAP_AUDIT` 读不到任何能力 (门禁拒了 / 编码坏了),
/// 这些条目会立刻暴露成 `MISSING`。只选**无条件**签发的能力 (不依赖是否探测到某台
/// PCI 设备), 故任意测试配置下都成立; 设备相关的 MMIO 不能放进这里 (无该网卡时合法缺失)。
const REQUIRED: [(u64, u64); 18] = [
    (4, CAP_KIND_IRQ),            // kbd: IRQ1 (无条件)
    (5, CAP_KIND_IO_PORT),        // block: IDE 端口区间 (无条件)
    (6, CAP_KIND_SEND_TO),        // fat32_srv → block_srv
    (6, CAP_KIND_IDENTITY),       // fat32_srv: 写权限按主体判定
    (7, CAP_KIND_SPAWN),          // app
    (7, CAP_KIND_DMA),            // app: 通用 DMA 池自测 (1C)
    (8, CAP_KIND_SPAWN),          // shell
    (8, CAP_KIND_IDENTITY_BIND),  // shell: 登录会话主体绑定 (auth 落地前的代理)
    (9, CAP_KIND_IDENTITY),       // mount_srv: 挂载门禁按主体判定
    (11, CAP_KIND_IO_PORT),       // mfs_srv: CMOS RTC
    (11, CAP_KIND_IDENTITY),      // mfs_srv: 按 msg.from 查询主体集
    (14, CAP_KIND_SPAWN),         // init (本域)
    (14, CAP_KIND_IDENTITY),      // init: 主体查询 (信任根)
    (14, CAP_KIND_IDENTITY_BIND), // init: 主体绑定信任根
    (15, CAP_KIND_FB),            // gfx_srv: 帧缓冲
    (21, CAP_KIND_SEND_TO),       // netstack_srv → net_srv
    (23, CAP_KIND_NET),           // httpd_srv: :80
    (28, CAP_KIND_DEVICE_ADMIN),  // devmgr_srv: 枚举已授权设备 (无条件)
];

/// 每个被监督域「上一轮已发现它没有存活任务」的标记（两连击去抖，见 [`run`]）。
static mut PENDING: [bool; SUPERVISED.len()] = [false; SUPERVISED.len()];
/// 每个被监督域**连续快速失败**的次数（真机无卷可挂时防止重启风暴）。
static mut RAPID_FAILS: [u32; SUPERVISED.len()] = [0; SUPERVISED.len()];
/// 每个域**累计**重启次数（不清零）—— 兜住"每次活过 2 s 但仍在同一处失败"的慢循环。
///
/// 真机实测: `exfat_srv` 每次挂载失败要 3~4 s, 跨过了 [`HEALTHY_POLLS`] (2 s) 的门槛,
/// 于是 [`RAPID_FAILS`] 每次都被清零, "连续快速失败"的闸门永远不触发, 变成无限重启 +
/// 刷爆控制台。累计预算是不清零的最后一道闸。
static mut TOTAL_FAILS: [u32; SUPERVISED.len()] = [0; SUPERVISED.len()];
/// 每个被监督域**连续被采样到存活**的轮数。
///
/// 只有它达到 [`HEALTHY_POLLS`] 才清零 [`RAPID_FAILS`] —— 秒退的服务在重启后总会
/// "活一下子", 单次采样到 alive 就清零会让失败预算永远用不完, 重启风暴无限循环。
static mut ALIVE_POLLS: [u32; SUPERVISED.len()] = [0; SUPERVISED.len()];
/// 已放弃的域（达到失败上限后不再重启）。
static mut GAVE_UP: [bool; SUPERVISED.len()] = [false; SUPERVISED.len()];
/// 连续快速失败上限：到顶后停止重启并打 `init: giving up on ...`。
const MAX_RAPID_FAILS: u32 = 4;
/// 累计重启上限：兜住"活得够久所以快速失败计数被清零、但仍在同一处反复失败"的慢循环。
const MAX_TOTAL_FAILS: u32 = 20;
/// 连续存活多少轮才算"真的稳住了"（约 2 s，按 [`POLL_MS`] 折算）。
const HEALTHY_POLLS: u32 = 50;

/// 引导期域数 / 本域 / 客户端域 (与内核 `domain::BOOT_DOMAINS`、`main.rs` 域布局一致)。
const BOOT_DOMAINS: u64 = 29;
const INIT_DOMAIN: u64 = 14;
const APP_DOMAIN: u64 = 7;
const SHELL_DOMAIN: u64 = 8;

/// 给引导期域绑定主体集 (Principal + Grant)。
///
/// 内核此时已把 `Capability::Identity` 授予本域；绑定后，文件服务可以用
/// `SYS_PRINCIPAL_OF(msg.from)` 取得**不可伪造**的发起者身份。当前是引导期静态分配：
/// 服务 = `service:<域号>`，`app` / `shell` 先按 `user:1000` 运行，登录/身份服务接管后
/// 会按真实账号重绑。绑定失败只报告、不阻断 —— 让系统照常起来，把问题留在日志里。
fn bind_principals() {
    // init 自己：system:init + 公共角色。
    let self_set = identity::with_roles(identity::SYSTEM_INIT, &[identity::ROLE_ALL]);
    if sys_principal_bind(INIT_DOMAIN, &self_set) != 1 {
        println("init: bind self principal FAILED");
    }
    // 其余引导域：服务主体；app/shell 暂用 user:1000。
    let mut domain = 0u64;
    while domain < BOOT_DOMAINS {
        if domain != INIT_DOMAIN {
            let primary = if domain == APP_DOMAIN || domain == SHELL_DOMAIN {
                identity::user(1000)
            } else {
                identity::service(domain)
            };
            let set = identity::with_roles(primary, &[identity::ROLE_ALL]);
            let _ = sys_principal_bind(domain, &set);
        }
        domain += 1;
    }
    println("init: principals bound (system:init + service:<domain>, app/shell=user:1000)");
}

/// 查 `domain` 的驱动 manifest；不在表里返回 `None`（非驱动域不受 ABI 门禁约束）。
fn manifest_for(domain: u64) -> Option<DriverManifest> {
    let mut i = 0usize;
    while i < DRIVER_MANIFESTS.len() {
        if DRIVER_MANIFESTS[i].0 == domain {
            return Some(DRIVER_MANIFESTS[i].1);
        }
        i += 1;
    }
    None
}

/// 驱动域启动/重启前的 ABI 门禁：`Accepted` 才放行。
///
/// 准入成功每域只打印一行（`init: driver manifest <id> abi=<n> ok`）；不匹配打印
/// `init: driver <id> abi mismatch` 并拒绝启动/重启。表外域直接放行。
fn manifest_gate(domain: u64) -> bool {
    let Some(manifest) = manifest_for(domain) else {
        return true;
    };
    match manifest.admit(DRIVER_ABI_VERSION) {
        ManifestAdmission::Accepted => {
            // 找到该域在表里的槽位，用一次性标记避免重启路径刷屏。
            let mut i = 0usize;
            while i < DRIVER_MANIFESTS.len() {
                if DRIVER_MANIFESTS[i].0 == domain {
                    if !unsafe { MANIFEST_OK[i] } {
                        unsafe {
                            MANIFEST_OK[i] = true;
                        }
                        print("init: driver manifest ");
                        print(manifest.id);
                        print(" abi=");
                        print_u64(DRIVER_ABI_VERSION as u64);
                        println(" ok");
                    }
                    break;
                }
                i += 1;
            }
            true
        }
        ManifestAdmission::AbiMismatch { .. } => {
            print("init: driver ");
            print(manifest.id);
            println(" abi mismatch");
            false
        }
    }
}

/// 监督循环: 每轮检查一遍被监督域，缺谁补谁。
///
/// **两连击去抖**: 一次「没有存活任务」只记一笔，下一轮仍是同样结果才重启。
/// 这样做的两个理由:
///  * 单次采样可能正踩在服务刚退出/刚起步的边界上，连看两轮更稳；
///  * 「死亡」这个状态因此**至少持续一个巡检周期** (`POLL_MS`)，轮询式的观察者
///    (如自测 FS-29 断言"它一度没有存活任务") 才可能稳定看到它 —— 否则从内存镜像
///    重启只要一两个 tick，窗口短到轮询方根本采样不到。
pub fn run() {
    println(
        "init: supervising pager/echo/kbd/fat32_srv/mount_srv/tmpfs_srv/mfs_srv/ext2_srv/exfat_srv/gfx_srv/net_srv/devmgr_srv",
    );
    // 身份模型：先把引导域的主体集绑好，再做能力审计（审计会核对 Identity 能力）。
    bind_principals();
    // 引导期能力审计 (②): 授权已在内核 `main.rs` 全部签发完毕, 这里按最小权限策略核对一遍,
    // 把"内核给了谁什么"落成可复核、可回归断言的启动日志 (marker `cap-audit:`)。
    audit();
    // manifest ABI 准入：启动镜像由内核加载，init 无法阻止首次加载；这里先按 manifest
    // 核对一遍并落一行日志，之后每次重启前再走同一道门（见监督循环）。
    for (domain, _) in DRIVER_MANIFESTS.iter() {
        let _ = manifest_gate(*domain);
    }
    let mut restarts = 0u64;
    loop {
        for (i, &(domain, name)) in SUPERVISED.iter().enumerate() {
            if unsafe { GAVE_UP[i] } {
                continue;
            }
            if sys_domain_alive(domain) != 0 {
                unsafe {
                    PENDING[i] = false;
                    // 连续存活足够久才算"稳住", 才允许清零失败预算 (见 ALIVE_POLLS 注释)。
                    ALIVE_POLLS[i] = ALIVE_POLLS[i].saturating_add(1);
                    if ALIVE_POLLS[i] >= HEALTHY_POLLS {
                        RAPID_FAILS[i] = 0;
                    }
                }
                continue;
            }
            unsafe {
                ALIVE_POLLS[i] = 0;
            }
            // 两连击: 第一次发现"没有存活任务"只记一笔, 下一轮仍然如此才重启。
            if !unsafe { PENDING[i] } {
                unsafe {
                    PENDING[i] = true;
                }
                continue;
            }
            unsafe {
                PENDING[i] = false;
            }
            // 服务自报「硬件/卷不存在」: 只打印一次、彻底停用本域，不再重启。
            if sys_domain_absent(domain) != 0 {
                unsafe {
                    GAVE_UP[i] = true;
                }
                print("init: ");
                print(name);
                print(" (domain ");
                print_u64(domain);
                println(") hardware/volume absent - service disabled");
                continue;
            }
            // manifest ABI 不匹配: 拒绝重启（并确认后对该域彻底放弃，避免反复打印）。
            if !manifest_gate(domain) {
                unsafe {
                    GAVE_UP[i] = true;
                }
                continue;
            }
            // 连续失败预算用尽: 真机上"盘上没有可挂的卷"会让文件服务秒退, 无限重启只会
            // 把日志刷爆并饿死 shell —— 到达上限后彻底放弃本域。
            if unsafe { RAPID_FAILS[i] } >= MAX_RAPID_FAILS {
                unsafe {
                    GAVE_UP[i] = true;
                }
                print("init: giving up on ");
                print(name);
                print(" (domain ");
                print_u64(domain);
                println(") - repeated rapid failures, not restarting again");
                continue;
            }
            // 累计预算: 见 [`TOTAL_FAILS`] 注释 —— 慢循环 (每次活过 2 s 仍在同一处失败)
            // 不会被上面的"连续快速"闸门拦住。
            if unsafe { TOTAL_FAILS[i] } >= MAX_TOTAL_FAILS {
                unsafe {
                    GAVE_UP[i] = true;
                }
                print("init: giving up on ");
                print(name);
                print(" (domain ");
                print_u64(domain);
                println(") - restart budget exhausted, not restarting again");
                continue;
            }
            // 域号必须原样回来 (内核只允许"原地重启") —— 不相等说明约定被破坏，宁可报错。
            let (revived, from_disk) = restart(domain, name);
            if revived != domain {
                print("init: restart ");
                print(name);
                println(" FAILED");
                continue;
            }
            unsafe {
                RAPID_FAILS[i] += 1;
                TOTAL_FAILS[i] += 1;
            }
            restarts += 1;
            print("init: restarted ");
            print(name);
            print(" (domain ");
            print_u64(domain);
            print(", total ");
            print_u64(restarts);
            print(if from_disk {
                ", from disk)"
            } else {
                ", from memory)"
            });
            println("");
        }
        sys_sleep(POLL_MS);
    }
}

/// 重启 `domain` 上的 `name` 服务: 先试引导模块内存镜像，不行再回退盘上镜像。
///
/// 返回 `(实际域号, 是否走的磁盘)` —— 均失败时域号为 `u64::MAX`。
fn restart(domain: u64, name: &str) -> (u64, bool) {
    let from_memory = sys_spawn_elf_module(domain);
    if from_memory == domain {
        return (domain, false);
    }
    let mut buf = [0u8; 64];
    let path = service_path(&mut buf, name);
    match exec::spawn_file_at(path, domain) {
        Some(d) if d == domain => (domain, true),
        _ => (u64::MAX, false),
    }
}

/// 拼出 `/system/services/<name>.elf` (用户态没有格式化库，手工拼最省事)。
fn service_path<'a>(buf: &'a mut [u8; 64], name: &str) -> &'a str {
    let prefix = SERVICE_DIR.as_bytes();
    buf[..prefix.len()].copy_from_slice(prefix);
    let mut n = prefix.len();
    buf[n..n + name.len()].copy_from_slice(name.as_bytes());
    n += name.len();
    buf[n..n + 4].copy_from_slice(b".elf");
    n += 4;
    unsafe { core::str::from_utf8_unchecked(&buf[..n]) }
}

// ---------------------------------------------------------------------------
// 能力审计 / 策略引擎 (②)
// ---------------------------------------------------------------------------

/// 引导期能力审计: 遍历全部存活域的能力槽, 按 [`POLICY`] / [`REQUIRED`] 核对最小权限。
///
/// 由持 `Capability::Spawn` 的监督者调用 (内核 `SYS_CAP_AUDIT` 的门禁)。只读、一次性:
/// 内核侧授权在 `main.rs` 已全部签发, 这里把它们摊开成启动日志里可复核、可回归断言的一段
/// (marker `cap-audit:`)。审计不通过只报告、不阻断启动 —— 让系统照常起来, 把问题留在日志。
fn audit() {
    let domains = sys_domain_count();
    let mut caps = 0u64;
    let mut violations = 0u64;
    let mut d = 0;
    while d < domains {
        let mut slot = 0;
        loop {
            let v = sys_cap_audit(d, slot);
            if v == u64::MAX {
                break; // 槽越界: 该域槽表到底
            }
            if v != 0 {
                caps += 1;
                let kind = (v >> 56).wrapping_sub(1);
                if !holder_allowed(d, kind) {
                    violations += 1;
                    print("cap-audit: VIOLATION dom=");
                    print_u64(d);
                    print(" cap=");
                    print(cap_name(kind));
                    println("");
                }
            }
            slot += 1;
        }
        d += 1;
    }
    // 正向核对: 该有的能力缺了, 同样是策略被破坏 (也挡住"审计读不到任何能力"的空通过)。
    for &(dom, kind) in REQUIRED.iter() {
        if !holds(dom, kind) {
            violations += 1;
            print("cap-audit: MISSING dom=");
            print_u64(dom);
            print(" cap=");
            print(cap_name(kind));
            println("");
        }
    }
    print("cap-audit: domains=");
    print_u64(domains);
    print(" caps=");
    print_u64(caps);
    print(" violations=");
    print_u64(violations);
    println("");
    if violations == 0 {
        println("cap-audit: OK (least-privilege policy holds)");
    } else {
        println("cap-audit: FAILED (capability policy violated)");
    }
}

/// `domain` 是否被允许持有 `kind` 类能力。
///
/// **默认拒绝**: 未在 [`POLICY`] 登记的能力种类一律不通过 (新增种类必须先明确规则);
/// 登记为 [`Rule::Only`] 的种类, 只有白名单里的静态域通过 —— 动态 spawn 的 27/28…
/// 天然不在白名单, 持有一律记违规。
fn holder_allowed(domain: u64, kind: u64) -> bool {
    match POLICY.iter().find(|(k, _)| *k == kind) {
        Some((_, Rule::Routine)) => true,
        Some((_, Rule::Only(allow))) => allow.contains(&domain),
        None => false,
    }
}

/// `domain` 是否持有 `kind` 类能力 (任一槽命中即可)。
fn holds(domain: u64, kind: u64) -> bool {
    let mut slot = 0;
    loop {
        let v = sys_cap_audit(domain, slot);
        if v == u64::MAX {
            return false; // 表尾
        }
        if v != 0 && (v >> 56).wrapping_sub(1) == kind {
            return true;
        }
        slot += 1;
    }
}

/// 能力种类名 (仅用于审计日志); 与内核 `cap::CAP_KIND_*` 一致。
fn cap_name(kind: u64) -> &'static str {
    match kind {
        CAP_KIND_SEND_TO => "SendTo",
        CAP_KIND_MAP_INTO => "MapInto",
        CAP_KIND_IRQ => "Irq",
        CAP_KIND_MMIO => "Mmio",
        CAP_KIND_SPAWN => "Spawn",
        CAP_KIND_FB => "Fb",
        CAP_KIND_IO_PORT => "IoPort",
        CAP_KIND_NET => "Net",
        CAP_KIND_IDENTITY => "Identity",
        CAP_KIND_IDENTITY_BIND => "IdentityBind",
        CAP_KIND_DEVICE_ADMIN => "DeviceAdmin",
        CAP_KIND_DMA => "Dma",
        _ => "Unknown",
    }
}
