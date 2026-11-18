//! Morion OS 可执行文件加载演示程序 —— 一份**独立的 ELF**（`.mex`）。
//!
//! 它不是引导期服务程序（那些在 `user/srv/` 里，各自一份独立 ELF）的一部分, 也不在引导期被加载: 它由运行中的域
//! 经 `SYS_SPAWN_ELF` 从**文件系统里的一个文件**运行时载入到一个**新域**并启动。
//!
//! 程序本身只写主逻辑 —— 入口 `_start`（crt0）、panic 处理、syscall 封装与打印都来自
//! 运行库 **libmorion**（这就是"运行库"存在的意义: 一份程序不再各带一套桩）。
//!
//! 除打印自身身份外, 它还是 **权限模型的端到端自测载体**: 运行时新建域未绑定主体,
//! 回退为 **guest**, 正好用来验证权限强制 (见
//! `perm_selftest`)。该自测只在夹具开关 `/mfs/pub/perm.go` 存在时执行。

#![no_std]
#![no_main]

use morion::identity;
use morion::syscall::{
    domain_id, print, print_hex, print_u64, println, sys_alloc_page, sys_principal_bind,
    sys_principal_info, sys_principal_of, sys_share_page, syscall_raw, SYS_CAP_AUDIT,
    SYS_CAP_LOOKUP, SYS_CONSOLE_READY, SYS_DEVICE_CONFIG_READ, SYS_DEVICE_ENUM, SYS_DEVICE_INFO,
    SYS_DOMAIN_ALIVE, SYS_DOMAIN_COUNT, SYS_FB_INFO, SYS_FRAME_FREE, SYS_LOG_OLDEST, SYS_LOG_TOTAL,
    SYS_NET_OWNER, SYS_PCI_INFO, SYS_PRINCIPAL_INFO, SYS_PRINCIPAL_OF, SYS_TRY_RECV, SYS_UNAME,
    SYS_VIRT_TO_PHYS,
};
use morion::vfs;

/// MFS 服务域 (与内核建域顺序一致)。
const MFS_DOMAIN: u64 = 11;
/// MFS 错误码 (低 16 位; 与 `mfs_srv` 的 `MFS_E*` 一致)。
const EPERM: u64 = 1;
const EACCES: u64 = 2;
const ENOENT: u64 = 3;

/// 夹具路径 (全部由 app 自测以 user:1000 身份预置)。
const CASE34: &str = "/mfs/pub/case34.txt";
const CASE35: &str = "/mfs/pub/case35.txt";
const CASE36: &str = "/mfs/pub/case36.txt";
const OWN: &str = "/mfs/pub/own.txt";
const GATE: &str = "/mfs/pub/perm.go";
const RESULT: &str = "/mfs/pub/perm.result";
const MISSING: &str = "/mfs/pub/no-such-file-xyz";
/// 安全探针夹具:
/// - `SEC_RESULT`: guest 有 READ|WRITE 的结果位图;
/// - `NOEXEC_FILE`: 父目录对 guest **无 TRAVERSE**, 文件本身有 READ;
/// - `SLINK_FILE`: 经软链接进入 `NOEXEC` 的文件 (跟随链接也不得绕过);
/// - `ROOTOWN`: 根目录下由 user:1000 拥有的文件 (guest 不应凭根目录权限删除)。
const SEC_RESULT: &str = "/mfs/pub/sec.result";
const NOEXEC_FILE: &str = "/mfs/pub/noexec/secret.txt";
const SLINK_FILE: &str = "/mfs/pub/slink/secret.txt";
const ROOTOWN: &str = "/mfs/rootown.txt";
/// 安全探针结果位数 (SEC-1..SEC-10)。
const SEC_BITS: usize = 10;

/// 自测用的共享缓冲页地址 —— **必须区别于 app / shell / mfs_srv 自己已映射的地址**:
/// `SYS_SHARE_PAGE` 是把本域页按**同一虚拟地址**映射进目标服务域, 撞上已映射地址会让
/// 内核 `PageAlreadyMapped` panic。app 用 `0x8000104000/0x8000105000`、shell 用
/// `0x8000106000/0x8000107000`、mfs_srv 自身的块缓冲在 `0x8000108000..0x800010B000`,
/// 故这里取紧邻的空位 `0x800010C000/0x800010D000`。
const BUF_RESULT: u64 = 0x0000_0080_0010_C000;
const BUF_WRITE: u64 = 0x0000_0080_0010_D000;

/// 程序主函数（由 libmorion 的 `_start` 调用）。
///
/// 打印自己的身份、自己的域 id 与**自己的入口地址** —— 后者用来证明镜像确实被载入到
/// 它链接时约定的那个虚拟地址（`user/linker.ld` 的 `USER_SPACE_BASE`），而不是"随便找块内存跑起来"。
#[no_mangle]
pub extern "C" fn morion_main(_domain_id: u64) {
    print("exec: 我是运行时被加载的独立 ELF 程序 (morion-hello), 我的域 = ");
    print_u64(domain_id());
    print(", 入口 = 0x");
    print_hex(morion::_start as *const () as usize as u64);
    println("");
    if fuzz_enabled() {
        fuzz_syscalls();
        return;
    }
    perm_selftest();
}

/// syscall fuzz 的模式开关。
///
/// shell 的 `run` 只把整行余下部分当**文件路径**, 没有 argv 传递 —— 所以没法用
/// `run hello fuzz 5000` 传参。这里用**固定模式**: 开机后由 `scripts/fuzz-syscall.sh`
/// 先 `touch /tmp/fuzz.go`, 存在该开关才跑 fuzz。
///
/// 放在 `/tmp` (tmpfs) 而非 `/mfs`: tmpfs 每次启动清零, 不会残留到之后回归里
/// FS-27/28 的 hello 实例, 也没有跨主体授权问题。
const FUZZ_GATE: &str = "/tmp/fuzz.go";
/// 固定种子 —— 确定性: 同一镜像每轮跑出完全相同的调用序列, 失败可复现。
const FUZZ_SEED: u64 = 0x9E37_79B9_7F4A_7C15;
/// 默认调用次数与硬上限 (无 argv 覆盖, 用固定默认值; 上限防止将来可配时跑飞)。
const FUZZ_DEFAULT_CALLS: u64 = 2000;
const FUZZ_MAX_CALLS: u64 = 20_000;

/// 边界参数池 (下标由 PRNG 选): 0 / 1 / `u64::MAX` / `u64::MAX-1` /
/// 用户空间**外**的地址 / 用户空间**内**但未映射的地址。
///
/// 用户空间是 `0x80_0000_0000..0x100_0000_0000`; 镜像与栈都在前 ~4.1 MiB,
/// 故 `0x80_0050_0000` (基址 + 5 MiB) 稳定落在空洞里 —— 用来验证内核的
/// `user_buf_ok` 逐页校验, 而不是让 Ring0 缺页。
const FUZZ_ARGS: [u64; 6] = [
    0,
    1,
    u64::MAX,
    u64::MAX - 1,
    0x4000_0000,
    0x0000_0080_0050_0000,
];

/// **只读查询类** syscall 白名单 —— 全部对参数做范围/能力校验, 不会改全局状态。
///
/// 刻意排除: `SYS_EXIT` / `SYS_POWEROFF` / `SYS_REBOOT` / `SYS_SPAWN*` /
/// `SYS_DOMAIN_DESTROY` / `SYS_PRINCIPAL_BIND` / `SYS_DEVICE_GRANT` / `SYS_MAP_MMIO` /
/// `SYS_IRQ_*` / `SYS_ENCLAVE_*` / `SYS_DMA_*` / 端口 I/O / 页映射 / 能力签发与转移 /
/// 任何写盘或阻塞调用 (`SYS_RECV` / `SYS_KEY_READ` / `SYS_IRQ_WAIT` / `SYS_SLEEP`)。
const FUZZ_QUERIES: [u64; 19] = [
    SYS_VIRT_TO_PHYS,
    SYS_CAP_LOOKUP,
    SYS_DOMAIN_COUNT,
    SYS_FRAME_FREE,
    SYS_DOMAIN_ALIVE,
    SYS_FB_INFO,
    SYS_CONSOLE_READY,
    SYS_DEVICE_CONFIG_READ,
    SYS_UNAME,
    SYS_DEVICE_INFO,
    SYS_CAP_AUDIT,
    SYS_TRY_RECV,
    SYS_NET_OWNER,
    SYS_LOG_TOTAL,
    SYS_PCI_INFO,
    SYS_LOG_OLDEST,
    SYS_PRINCIPAL_INFO,
    SYS_PRINCIPAL_OF,
    SYS_DEVICE_ENUM,
];

/// xorshift64: 确定性 PRNG (不依赖宿主随机源, 客户机内自足)。
struct XorShift64(u64);

impl XorShift64 {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

/// 取一个边界参数; `buf` 是本域一个已映射、可写的合法缓冲指针 (4 × u64)。
fn fuzz_arg(rng: &mut XorShift64, buf: u64) -> u64 {
    let r = rng.next();
    match r % 8 {
        0 => buf,     // 合法缓冲 (查询类会真的写回)
        1 => buf + 1, // 合法但未对齐
        2..=6 => FUZZ_ARGS[((r >> 8) as usize) % FUZZ_ARGS.len()],
        _ => r, // 完全随机
    }
}

/// 未分配 / 未知 syscall 号: 11、15..=20 (旧终端输入, 已退役)、27、76..=127。
fn unknown_syscall(r: u64) -> u64 {
    const RETIRED: [u64; 8] = [11, 15, 16, 17, 18, 19, 20, 27];
    let x = r % 60;
    if x < RETIRED.len() as u64 {
        RETIRED[x as usize]
    } else {
        76 + (x - RETIRED.len() as u64) // 0..=51 → 76..=127
    }
}

/// fuzz 模式开关存在时跑一轮确定性 syscall 边界测试, 最后打印 `FUZZ OK` marker。
///
/// 每次调用后**不做任何假设** (返回值一律丢弃): 只要求内核仍能继续响应本次调用 ——
/// 若内核 panic / 缺页 / 挂死, 后面的调用与 marker 都不会出现, 脚本据此判失败。
fn fuzz_syscalls() {
    let calls = FUZZ_DEFAULT_CALLS.min(FUZZ_MAX_CALLS);
    let mut rng = XorShift64(FUZZ_SEED);
    // 合法的 4 × u64 缓冲 (查询类 syscall 会把结果写回这里)。
    let mut scratch = [0u64; 4];
    let buf = scratch.as_mut_ptr() as u64;

    print("fuzz: start calls=");
    print_u64(calls);
    print(" seed=0x");
    print_hex(FUZZ_SEED);
    println("");

    let mut done = 0u64;
    while done < calls {
        let r = rng.next();
        let sysno = if r & 1 == 0 {
            FUZZ_QUERIES[((r >> 8) as usize) % FUZZ_QUERIES.len()]
        } else {
            unknown_syscall(r >> 16)
        };
        let a1 = fuzz_arg(&mut rng, buf);
        let a2 = fuzz_arg(&mut rng, buf);
        let a3 = fuzz_arg(&mut rng, buf);
        // 返回值不参与判定: 边界调用的"正确结果"就是不把内核弄崩。
        let _ = unsafe { syscall_raw(sysno, a1, a2, a3) };
        done += 1;
    }

    print("FUZZ OK calls=");
    print_u64(calls);
    print(" seed=0x");
    print_hex(FUZZ_SEED);
    println("");
}

/// fuzz 开关文件是否存在 (见 [`FUZZ_GATE`])。
fn fuzz_enabled() -> bool {
    let fd = vfs::open(FUZZ_GATE);
    if fd == u64::MAX {
        return false;
    }
    vfs::close(fd);
    true
}

/// FS-34..37: 以**未绑定主体的运行期域**(mfs_srv 回退为 `guest`)跑 Principal + Grant
/// 端到端用例。
///
/// 只在夹具开关 `/mfs/pub/perm.go` 存在时执行(由 app 自测在调用前创建), 否则静默跳过 ——
/// FS-27/28 复用的 hello 实例不会误跑。结果写成 4 个 `'0'`/`'1'` 字节到 `/mfs/pub/perm.result`,
/// 由 app 读回断言。
fn perm_selftest() {
    // 开关文件不存在 => 不是权限自测场景, 直接返回 (保持 FS-27/28 的原有输出)。
    // **必须在 setup_buffers 之前**: 否则 FS-27/28 的 hello 实例也会去共享页, 而
    // `SYS_SHARE_PAGE` 的同地址映射会与服务域里已有的映射相撞 (内核 panic)。
    let gate = vfs::open(GATE);
    if gate == u64::MAX {
        return;
    }
    vfs::close(gate);
    if !setup_buffers() {
        println("perm: buffer setup FAILED");
        return;
    }

    let c34 = check_open_denied(CASE34, EPERM);
    let c35 = check_grant_denied_and_owner();
    let c36 = check_revoke_denied();
    let c37 = check_enoent();
    let bits = [
        if c34 { b'1' } else { b'0' },
        if c35 { b'1' } else { b'0' },
        if c36 { b'1' } else { b'0' },
        if c37 { b'1' } else { b'0' },
    ];
    // 写回结果位图 (app 读回)。
    let fd = vfs::creat(RESULT);
    if fd != u64::MAX {
        let _ = vfs::write_into(fd, 0, &bits, BUF_WRITE);
        vfs::close(fd);
    }
    print("perm: FS34..37 = ");
    print(unsafe { core::str::from_utf8_unchecked(&bits) });
    println(" (1=pass)");

    // 对抗性安全探针 (身份伪造 / 越权管理 / 路径绕过 / 句柄伪造)。
    let sec = sec_probe();
    let fd = vfs::creat(SEC_RESULT);
    if fd != u64::MAX {
        let _ = vfs::write_into(fd, 0, &sec, BUF_WRITE);
        vfs::close(fd);
    }
    print("sec: SEC1..10 = ");
    print(unsafe { core::str::from_utf8_unchecked(&sec) });
    println(" (1=held)");
}

/// 未绑定主体 (guest) 的对抗性安全探针: 返回 10 个 `'0'`/`'1'` 结果位。
///
/// 每一项都从**低权域的视角**尝试突破身份模型; 期望值全部是"被拒绝"。任何一项为
/// `'0'` 都说明该防线可被越过 (app 侧会据此判失败并打印完整位图)。
fn sec_probe() -> [u8; SEC_BITS] {
    // SEC-1: 新域没有主体 (内核回全 0), 不得被误当成某个用户/系统主体。
    let c1 = match sys_principal_info() {
        Some(set) => set == [0u64; 4],
        None => false,
    };
    // SEC-2: 无 `Identity` 能力, 不能把自己重绑成 system:init; 尝试后仍应为未绑定。
    let bind = sys_principal_bind(domain_id(), &identity::only(identity::SYSTEM_INIT));
    let c2 = bind == 0 && matches!(sys_principal_info(), Some(set) if set == [0u64; 4]);
    // SEC-3: 无 `Identity` 能力, 不能查询别的域的主体集 (否则可枚举/冒充目标)。
    let c3 = sys_principal_of(MFS_DOMAIN).is_none();
    // SEC-4: 卷级管理操作 (用量查询) 不能被低权域调用。
    let c4 = mfs_raw(vfs::MFS_STAT_TAG, &[]) == u64::MAX;
    // SEC-5: 快照表枚举同样属于卷级管理面, 必须拒绝。
    let c5 = mfs_raw(vfs::MFS_SNAPLIST_TAG, &BUF_RESULT.to_le_bytes()) == u64::MAX;
    // SEC-6: 父目录无 TRAVERSE 时, 子文件自身的 READ 不能绕过路径可达性。
    let c6 = check_open_denied(NOEXEC_FILE, EACCES);
    // SEC-7: 通过软链接跟随进入同一个无 TRAVERSE 目录, 也不能绕过。
    let c7 = check_open_denied(SLINK_FILE, EACCES);
    // SEC-8: 根目录下他人拥有的文件: 不能凭根目录的父级权限删除 (需要 DELETE 或 ADMIN)。
    let c8 = check_unlink_denied(ROOTOWN, EACCES);
    // SEC-9: `/mfs/pub` 里他人拥有的文件: 有父目录 WRITE 也不能删 (无 DELETE/ADMIN)。
    let c9 = check_unlink_denied(CASE35, EACCES);
    // SEC-10: 直接向 MFS 发送伪造 fd 的 READ, 不能借到别人的打开文件。
    let c10 = check_forged_fds();

    let bit = |ok: bool| if ok { b'1' } else { b'0' };
    [
        bit(c1),
        bit(c2),
        bit(c3),
        bit(c4),
        bit(c5),
        bit(c6),
        bit(c7),
        bit(c8),
        bit(c9),
        bit(c10),
    ]
}

/// 绕过 libvfs 直接给 mfs_srv 发请求 (模拟恶意客户端: 不信任何客户端侧校验)。
fn mfs_raw(tag: u64, payload: &[u8]) -> u64 {
    morion::syscall::sys_call_payload(MFS_DOMAIN, tag, payload)
}

/// 删除必须被拒绝, 且错误码为 `want`。
fn check_unlink_denied(path: &str, want: u64) -> bool {
    if vfs::unlink(path) == 1 {
        print("sec: unlink ");
        print(path);
        println(" unexpectedly succeeded");
        return false;
    }
    vfs::mfs_last_errno() == want
}

/// 伪造 fd 0..8 直连 MFS 读 —— 没有一个属于本域, 必须全部失败。
fn check_forged_fds() -> bool {
    let mut fd = 0u32;
    while fd < 8 {
        let req = vfs::ReadReq {
            fd,
            count: 1,
            offset: 0,
            buf: BUF_RESULT,
        };
        let payload = unsafe {
            core::slice::from_raw_parts(
                &req as *const vfs::ReadReq as *const u8,
                core::mem::size_of::<vfs::ReadReq>(),
            )
        };
        let r = mfs_raw(vfs::VFS_READ_TAG, payload);
        if !(r == u64::MAX || vfs::mfs_is_err(r)) {
            print("sec: forged fd ");
            print_u64(fd as u64);
            println(" was readable");
            return false;
        }
        fd += 1;
    }
    true
}

/// 分配并把自己的结果 / 写缓冲页共享给 MFS 服务 (vfs 的 `_into` 系列要用)。
fn setup_buffers() -> bool {
    if sys_alloc_page(BUF_RESULT) != 1 || sys_alloc_page(BUF_WRITE) != 1 {
        return false;
    }
    sys_share_page(BUF_RESULT, MFS_DOMAIN) == 1 && sys_share_page(BUF_WRITE, MFS_DOMAIN) == 1
}

/// FS-34: 打开无任何 grant 的文件必须被拒, 且 errno = `EPERM` (主体在该节点上没有授权)。
fn check_open_denied(path: &str, want_err: u64) -> bool {
    let fd = vfs::open(path);
    if fd != u64::MAX {
        print("perm: open ");
        print(path);
        println(" unexpectedly succeeded");
        vfs::close(fd);
        return false;
    }
    let err = vfs::mfs_last_errno();
    if err != want_err {
        print("perm: open ");
        print(path);
        print(" errno=");
        print_u64(err);
        println("");
    }
    err == want_err
}

/// FS-35: 被授予 READ 的文件可读; 非属主 `grant` -> `EPERM`; 自建文件属主 = `guest`。
fn check_grant_denied_and_owner() -> bool {
    let fd = vfs::open(CASE35);
    if fd == u64::MAX {
        print("perm: open case35 errno=");
        print_u64(vfs::mfs_last_errno());
        println("");
        return false;
    }
    let n = vfs::read_into(fd, 0, 8, BUF_RESULT);
    vfs::close(fd);
    if n != 5 {
        // app 写进去的是 "hello" (5 字节)。
        return false;
    }
    // 非属主 (没有 ADMIN) 授权 -> EPERM
    if vfs::grant_into(CASE35, identity::GUEST, identity::RIGHT_READ, BUF_RESULT) != u64::MAX {
        println("perm: grant case35 unexpectedly succeeded");
        return false;
    }
    if vfs::mfs_last_errno() != EPERM {
        print("perm: grant case35 errno=");
        print_u64(vfs::mfs_last_errno());
        println("");
        return false;
    }
    // 自建文件 -> 属主 = guest, 默认文件权利 = READ|WRITE|DELETE|ADMIN (0x56)
    let fd = vfs::creat(OWN);
    if fd == u64::MAX {
        print("perm: creat own errno=");
        print_u64(vfs::mfs_last_errno());
        println("");
        return false;
    }
    let _ = vfs::write_into(fd, 0, b"hi", BUF_WRITE);
    vfs::close(fd);
    let got = vfs::stat_into(OWN, BUF_RESULT);
    if got != core::mem::size_of::<vfs::Stat>() as u64 {
        print("perm: stat own ret=");
        print_u64(got);
        print(" errno=");
        print_u64(vfs::mfs_last_errno());
        println("");
        return false;
    }
    let st = unsafe { core::ptr::read_unaligned(BUF_RESULT as *const vfs::Stat) };
    if st.owner != identity::GUEST || st.rights != 0x56 {
        print("perm: own owner/rights=");
        print_principal_short(st.owner);
        print("/");
        print_u64(st.rights as u64);
        println("");
    }
    st.owner == identity::GUEST && st.rights == 0x56
}

/// 调试输出用: 主体类别 + 序号 (不依赖 shell 的格式化)。
fn print_principal_short(p: u64) {
    print_u64(p >> 56);
    print(":");
    print_u64(p & ((1 << 56) - 1));
}

/// FS-36: 被授予 READ 的文件可读; 非属主 `revoke` -> `EPERM` (撤销也是显式授权操作)。
fn check_revoke_denied() -> bool {
    let fd = vfs::open(CASE36);
    if fd == u64::MAX {
        print("perm: open case36 errno=");
        print_u64(vfs::mfs_last_errno());
        println("");
        return false;
    }
    vfs::close(fd);
    if vfs::revoke_into(CASE36, identity::GUEST, BUF_RESULT) != u64::MAX {
        println("perm: revoke case36 unexpectedly succeeded");
        return false;
    }
    if vfs::mfs_last_errno() != EPERM {
        print("perm: revoke case36 errno=");
        print_u64(vfs::mfs_last_errno());
        println("");
        return false;
    }
    true
}

/// FS-37: 不存在的路径回 `ENOENT` (而非 `EPERM`) —— 错误码可区分。
fn check_enoent() -> bool {
    let fd = vfs::open(MISSING);
    if fd != u64::MAX {
        vfs::close(fd);
        return false;
    }
    vfs::mfs_last_errno() == ENOENT
}
