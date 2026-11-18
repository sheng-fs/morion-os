//! 域 28 — devmgr_srv：设备管理器 1D-1（可认领注册表 + 手动重扫 + 事件队列）。
//!
//! 启动时经 `SYS_DEVICE_ENUM`（门禁 `Capability::DeviceAdmin`）把内核在
//! `device::grant()` 时登记的设备描述枚举到本地固定数组，然后提供：
//!
//!   - `DLST`：把全部记录写进请求方共享结果页，回复字节数；
//!   - `DINF`：按索引写回一条记录，回复字节数（越界 / 坏请求回复 `u64::MAX`）；
//!   - `DPIN`：存活探测，回复 1；
//!   - `DCLM` / `DRLS` / `DSTA`：用户态认领表（owner 取 IPC `from`，不可伪造）；
//!   - `DSCN`：手动重扫内核设备表，把**新增**设备追加进事件队列；
//!   - `DEVT`：**消费**（取走并清空）当前事件队列。
//!
//! 认领与事件都只活在 devmgr 的地址空间里：内核的 40 B `DeviceRec` ABI 保持不变，
//! 也不引入新的引导域。设备表在内核侧只追加（`device::register` 无撤销路径），
//! 因此本服务**只发 `Added`、不发 `Removed`** —— 见 [`dev_rescan`]。

use crate::common::*;
use morion::syscall::*;

/// 认领表容量（与内核设备表上限 `DEVICE_MAX` 一一对应）。
const DEV_CLAIM_MAX: usize = DEVICE_MAX;

/// 一条本域认领记录；`claimed = false` 时其余字段无意义。
#[derive(Clone, Copy)]
struct Claim {
    owner_domain: u64,
    name: [u8; DEV_CLAIM_NAME_BYTES],
    claimed: bool,
}

impl Claim {
    const EMPTY: Self = Self {
        owner_domain: 0,
        name: [0; DEV_CLAIM_NAME_BYTES],
        claimed: false,
    };

    /// 内核已把设备授权给 `owner_domain`，注册表据此建立**初始认领**。
    ///
    /// 这不是"再分配一次"：claim 只记录"谁在驱动它"。真正的访问权仍由内核
    /// `DeviceGrant` 的 MMIO/DMA/IRQ 能力决定；注册表只保证一台设备不会被
    /// 第二个域误标成自己的。
    fn auto(owner_domain: u64) -> Self {
        let mut name = [0u8; DEV_CLAIM_NAME_BYTES];
        let src = b"kernel-grant";
        name[..src.len()].copy_from_slice(src);
        Self {
            owner_domain,
            name,
            claimed: true,
        }
    }
}

/// 把一条记录写到调用方共享页的 `slot`。
unsafe fn store(rec: &DeviceRec, slot: *mut DeviceRec) {
    core::ptr::write_unaligned(slot, *rec);
}

/// 枚举内核当前登记的全部设备到 `into`，返回条数。
fn enumerate(into: &mut [DeviceRec; DEVICE_MAX]) -> usize {
    let mut count = 0usize;
    while count < DEVICE_MAX {
        let mut raw = [0u8; DEVICE_REC_BYTES];
        if !sys_device_enum(count as u64, &mut raw) {
            break;
        }
        into[count] = unsafe { core::ptr::read_unaligned(raw.as_ptr() as *const DeviceRec) };
        count += 1;
    }
    count
}

/// 两台设备是否是同一台（重扫比较用）。
///
/// 只比稳定身份字段，不比 BAR / DMA / MSI-X —— 那些是授权时一次性填好的，
/// 同一台设备重扫不会变。
fn same_device(a: &DeviceRec, b: &DeviceRec) -> bool {
    a.owner_domain == b.owner_domain
        && a.bus == b.bus
        && a.dev == b.dev
        && a.func == b.func
        && a.vendor == b.vendor
        && a.device == b.device
}

/// 追加一条事件；队列满时丢**最旧**的一条，保证最新事件可见。
fn push_event(
    queue: &mut [EventRec; DEV_EVENT_QUEUE_MAX],
    len: &mut usize,
    kind: u8,
    index: usize,
    dev: &DeviceRec,
) {
    if *len == DEV_EVENT_QUEUE_MAX {
        let mut i = 1usize;
        while i < DEV_EVENT_QUEUE_MAX {
            queue[i - 1] = queue[i];
            i += 1;
        }
        *len = DEV_EVENT_QUEUE_MAX - 1;
    }
    queue[*len] = EventRec {
        kind,
        _pad: [0; 3],
        index: index as u32,
        dev: *dev,
    };
    *len += 1;
}

/// `DLST`：全部记录 → 请求方缓冲；回复字节数。
fn dev_list(devices: &[DeviceRec], msg: &Message) -> u64 {
    let req: DevListReq =
        unsafe { core::ptr::read_unaligned(msg.payload.as_ptr() as *const DevListReq) };
    if req.buf == 0 {
        return u64::MAX;
    }
    let out = req.buf as *mut DeviceRec;
    for (i, rec) in devices.iter().enumerate() {
        unsafe { store(rec, out.add(i)) };
    }
    (devices.len() * DEVICE_REC_BYTES) as u64
}

/// `DINF`：按索引写回一条记录；回复字节数，越界 / 坏请求 `u64::MAX`。
fn dev_info(devices: &[DeviceRec], msg: &Message) -> u64 {
    let req: DevInfoReq =
        unsafe { core::ptr::read_unaligned(msg.payload.as_ptr() as *const DevInfoReq) };
    let index = req.index as usize;
    if req.buf == 0 || index >= devices.len() {
        return u64::MAX;
    }
    unsafe { store(&devices[index], req.buf as *mut DeviceRec) };
    DEVICE_REC_BYTES as u64
}

/// `DCLM`：认领设备；成功 1，越界 / 被其他域占用 0，同域重复认领幂等 1。
fn dev_claim(
    claims: &mut [Claim; DEV_CLAIM_MAX],
    devices: &[DeviceRec],
    from: u64,
    msg: &Message,
) -> u64 {
    let req: DevClaimReq =
        unsafe { core::ptr::read_unaligned(msg.payload.as_ptr() as *const DevClaimReq) };
    let index = req.index as usize;
    if index >= devices.len() {
        return 0;
    }
    // 只有设备**真正被内核授权给的域**才能认领（可重复/改名）；
    // 其它域（包括 guest/shell）一律拒绝 —— claim 不是重新分配 MMIO 的入口。
    if from != devices[index].owner_domain as u64 {
        return 0;
    }
    let c = &mut claims[index];
    if c.claimed && c.owner_domain != from {
        return 0;
    }
    c.owner_domain = from;
    c.name = req.name;
    c.claimed = true;
    1
}

/// `DRLS`：只有当前 owner 能释放；成功 1，否则 0。
fn dev_release(
    claims: &mut [Claim; DEV_CLAIM_MAX],
    devices: &[DeviceRec],
    from: u64,
    msg: &Message,
) -> u64 {
    let req: DevReleaseReq =
        unsafe { core::ptr::read_unaligned(msg.payload.as_ptr() as *const DevReleaseReq) };
    let index = req.index as usize;
    if index >= devices.len() {
        return 0;
    }
    // 只有内核授权域能释放；自动认领也归 owner，避免 shell 把别人的设备"释放"掉。
    if from != devices[index].owner_domain as u64 {
        return 0;
    }
    let c = &mut claims[index];
    if !c.claimed || c.owner_domain != from {
        return 0;
    }
    *c = Claim::EMPTY;
    1
}

/// `DSTA`：写回 24 B [`ClaimRec`]；成功回复字节数，越界 / 坏请求 0。
fn dev_status(claims: &[Claim; DEV_CLAIM_MAX], devices: &[DeviceRec], msg: &Message) -> u64 {
    let req: DevStatusReq =
        unsafe { core::ptr::read_unaligned(msg.payload.as_ptr() as *const DevStatusReq) };
    let index = req.index as usize;
    if req.buf == 0 || index >= devices.len() {
        return 0;
    }
    let rec = if claims[index].claimed {
        ClaimRec {
            owner_domain: claims[index].owner_domain,
            name: claims[index].name,
        }
    } else {
        ClaimRec::default()
    };
    unsafe { core::ptr::write_unaligned(req.buf as *mut ClaimRec, rec) };
    DEV_CLAIM_REC_BYTES as u64
}

/// `DSCN`：重新枚举，把相对上次快照**新增**的设备追加为 `Added` 事件，回复新增数量。
///
/// 内核设备表只追加（`device::register` 没有撤销入口），所以这里**不产生 `Removed`**：
/// 本地表直接用新快照覆盖，索引与内核枚举顺序保持一致。真要做 Removed，得先给内核
/// 增加设备撤销/复位路径，否则无法区分「设备消失」与「内核表还没登记到」。
fn dev_rescan(
    devices: &mut [DeviceRec; DEVICE_MAX],
    count: &mut usize,
    claims: &mut [Claim; DEV_CLAIM_MAX],
    events: &mut [EventRec; DEV_EVENT_QUEUE_MAX],
    event_len: &mut usize,
) -> u64 {
    let mut fresh = [DeviceRec::default(); DEVICE_MAX];
    let n = enumerate(&mut fresh);
    let mut added = 0usize;
    let mut i = 0usize;
    while i < n {
        let mut known = false;
        let mut j = 0usize;
        while j < *count {
            if same_device(&fresh[i], &devices[j]) {
                known = true;
                break;
            }
            j += 1;
        }
        if !known {
            push_event(events, event_len, DEV_EVENT_ADDED, i, &fresh[i]);
            added += 1;
        }
        i += 1;
    }
    *devices = fresh;
    *count = n;
    // 新出现的设备按内核授权域建立自动认领；已有认领不动（设备表是追加式）。
    for i in 0..n {
        if !claims[i].claimed {
            claims[i] = Claim::auto(devices[i].owner_domain as u64);
        }
    }
    added as u64
}

/// `DEVT`：把当前事件按 FIFO 写进请求方缓冲并**清空队列**，回复字节数；无事件回 0。
fn dev_events(
    events: &mut [EventRec; DEV_EVENT_QUEUE_MAX],
    event_len: &mut usize,
    msg: &Message,
) -> u64 {
    let req: DevListReq =
        unsafe { core::ptr::read_unaligned(msg.payload.as_ptr() as *const DevListReq) };
    if *event_len == 0 {
        return 0;
    }
    if req.buf == 0 {
        return u64::MAX;
    }
    let out = req.buf as *mut EventRec;
    let n = *event_len;
    for (i, ev) in events[..n].iter().enumerate() {
        unsafe { core::ptr::write_unaligned(out.add(i), *ev) };
    }
    *event_len = 0;
    (n * DEV_EVENT_REC_BYTES) as u64
}

/// 一行启动取证日志（前 8 台）：owner / BDF / vendor:device / BAR / DMA / MSI-X。
fn print_device(i: usize, d: &DeviceRec) {
    print("devmgr: dev ");
    print_u64(i as u64);
    print(" owner=domain:");
    print_u64(d.owner_domain as u64);
    print(" pci=");
    print_u64(d.bus as u64);
    print(":");
    print_u64(d.dev as u64);
    print(".");
    print_u64(d.func as u64);
    print(" id=");
    print_hex(d.vendor as u64);
    print(":");
    print_hex(d.device as u64);
    print(" class=");
    print_hex(d.class_code as u64);
    print(" bar=0x");
    print_hex(d.bar0);
    print(" dma=");
    print_u64(d.dma_bytes);
    print(" msix=");
    print_u64(d.msix_vectors as u64);
    println("");
}

/// 域 28 — 设备管理器入口。
pub fn run() {
    let mut devices = [DeviceRec::default(); DEVICE_MAX];
    let mut count = enumerate(&mut devices);

    print("devmgr: enumerated ");
    print_u64(count as u64);
    println(" device(s)");
    for (i, d) in devices[..count].iter().enumerate().take(8) {
        print_device(i, d);
    }

    let mut claims = [Claim::EMPTY; DEV_CLAIM_MAX];
    // 内核授权即初始认领：设备从一开始就属于 `DeviceRec.owner_domain`。
    for i in 0..count {
        claims[i] = Claim::auto(devices[i].owner_domain as u64);
    }
    let mut events = [EventRec::default(); DEV_EVENT_QUEUE_MAX];
    let mut event_len = 0usize;
    // 启动快照同时作为初始 `Added` 事件入队，便于 shell 用 `dev.events` 直接验证队列。
    // 队列只有 16 条：设备多于 16 台时保留最新的 16 条（见 `push_event`）。
    for (i, d) in devices[..count].iter().enumerate() {
        push_event(&mut events, &mut event_len, DEV_EVENT_ADDED, i, d);
    }

    loop {
        let mut msg = Message {
            from: 0,
            to: 0,
            tag: 0,
            payload: [0; PAYLOAD_LEN],
        };
        let tag = sys_recv_msg(&mut msg as *mut Message as *mut u8);
        let reply = match tag {
            DEV_LIST_TAG => dev_list(&devices[..count], &msg),
            DEV_INFO_TAG => dev_info(&devices[..count], &msg),
            DEV_PING_TAG => 1,
            DEV_CLAIM_TAG => dev_claim(&mut claims, &devices[..count], msg.from, &msg),
            DEV_RELEASE_TAG => dev_release(&mut claims, &devices[..count], msg.from, &msg),
            DEV_STATUS_TAG => dev_status(&claims, &devices[..count], &msg),
            DEV_RESCAN_TAG => dev_rescan(
                &mut devices,
                &mut count,
                &mut claims,
                &mut events,
                &mut event_len,
            ),
            DEV_EVENT_TAG => dev_events(&mut events, &mut event_len, &msg),
            _ => 0,
        };
        let _ = sys_reply(reply);
    }
}
