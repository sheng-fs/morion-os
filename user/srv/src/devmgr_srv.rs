//! 域 28 — devmgr_srv：设备管理器 1B（只读设备注册表）。
//!
//! 启动时经 `SYS_DEVICE_ENUM`（门禁 `Capability::DeviceAdmin`）把内核在
//! `device::grant()` 时登记的设备描述枚举到本地固定数组，然后提供三条只读 IPC：
//!
//!   - `DLST`：把全部记录写进请求方共享结果页，回复字节数；
//!   - `DINF`：按索引写回一条记录，回复字节数（越界 / 坏请求回复 `u64::MAX`）；
//!   - `DPIN`：存活探测，回复 1。
//!
//! 本轮**不做**驱动 claim / 热插拔 / 持久化 —— 那属于后续 1C/1D。

use crate::common::*;
use morion::syscall::*;

/// 把一条记录写到调用方共享页的 `slot`。
unsafe fn store(rec: &DeviceRec, slot: *mut DeviceRec) {
    core::ptr::write_unaligned(slot, *rec);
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
    let mut count = 0usize;
    while count < DEVICE_MAX {
        let mut raw = [0u8; DEVICE_REC_BYTES];
        if !sys_device_enum(count as u64, &mut raw) {
            break;
        }
        devices[count] = unsafe { core::ptr::read_unaligned(raw.as_ptr() as *const DeviceRec) };
        count += 1;
    }

    print("devmgr: enumerated ");
    print_u64(count as u64);
    println(" device(s)");
    for (i, d) in devices[..count].iter().enumerate().take(8) {
        print_device(i, d);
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
            _ => 0,
        };
        let _ = sys_reply(reply);
    }
}
