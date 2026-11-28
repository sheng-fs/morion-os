//! 输入事件服务客户端（`input_srv`，域 29）—— IN-1「事件 + 焦点路由」的用户侧。
//!
//! 与 `wifi` 客户端同一套「共享页 + 同步 IPC」模式：请求经 `sys_call_payload` 送到
//! input_srv，结构化结果（状态快照 / 事件数组）写回**本域的共享页**（按域派生，互不覆盖）。
//!
//! GUI 用法的两条入口：
//!   - [`set_focus`] 声明「键盘事件给我」（调用方须持 SendTo(input_srv) 能力）；
//!   - [`poll`] 取走事件环里的全部事件并清空（返回条数）。
//!
//! 骨架阶段事件由 `INJECT`（驱动/自测）灌入；内核键队列仍是驱动的临时来源。

use crate::syscall::*;

/// input_srv 域号（与内核建域顺序一致）。
pub const INPUT_DOMAIN: u64 = 29;

/// 事件类型。
pub const INPUT_EV_PRESS: u8 = 1;
pub const INPUT_EV_RELEASE: u8 = 2;
pub const INPUT_EV_REPEAT: u8 = 3;
/// 修饰键位（`InputEvent.mods` / `InputStatus.mods` 的位）。
pub const INPUT_MOD_SHIFT: u8 = 1;
pub const INPUT_MOD_CTRL: u8 = 2;
pub const INPUT_MOD_ALT: u8 = 4;

/// 请求/回复 tag 与 op（与 `common.rs` 逐字段一致）。
const INPUT_REQ_TAG: u64 = 0x494E_5055;
const INPUT_OP_STATUS: u64 = 0;
const INPUT_OP_SET_FOCUS: u64 = 1;
const INPUT_OP_POLL: u64 = 2;
const INPUT_OP_INJECT: u64 = 3;

/// 本域负载共享页 VA（按域派生；选在远离其它固定映射的空档 `USER_BASE + 0xA1_0000`，
/// wifi 用 0xA0_0000 基址，这里错开一页）。
const SHARE_BASE: u64 = 0x0000_0080_00A1_0000;
fn share_vaddr() -> u64 {
    SHARE_BASE + crate::syscall::domain_id() * 0x1000
}

/// 一条输入事件（4 字节，与 `common::InputEvent` 逐字段一致）。
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct InputEvent {
    pub kind: u8,
    pub code: u8,
    pub mods: u8,
    pub _pad: u8,
}

/// 输入服务状态快照（与 `common::InputStatus` 逐字段一致）。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct InputStatus {
    pub version: u64,
    pub focus: u64,
    pub mods: u64,
}

/// 输入服务请求（与 `common::InputReq` 逐字段一致）。
#[repr(C)]
#[derive(Clone, Copy)]
struct InputReq {
    op: u64,
    arg: u64,
    buf: u64,
}

static mut INITED: bool = false;

fn ensure() -> bool {
    unsafe {
        if INITED {
            return true;
        }
        let va = share_vaddr();
        if sys_alloc_page(va) != 1 || sys_share_page(va, INPUT_DOMAIN) != 1 {
            return false;
        }
        INITED = true;
        true
    }
}

fn call(op: u64, arg: u64) -> u64 {
    let req = InputReq {
        op,
        arg,
        buf: share_vaddr(),
    };
    let bytes = unsafe {
        core::slice::from_raw_parts(
            &req as *const InputReq as *const u8,
            core::mem::size_of::<InputReq>(),
        )
    };
    sys_call_payload(INPUT_DOMAIN, INPUT_REQ_TAG, bytes)
}

/// 读输入服务状态；服务不可达时返回 `None`。
pub fn status() -> Option<InputStatus> {
    if !ensure() {
        return None;
    }
    if call(INPUT_OP_STATUS, 0) == 0 {
        return None;
    }
    Some(unsafe { core::ptr::read_unaligned(share_vaddr() as *const InputStatus) })
}

/// 把焦点设为本域（此后事件应路由到本域）。成功返回 true。
pub fn set_focus(domain: u64) -> bool {
    if !ensure() {
        return false;
    }
    call(INPUT_OP_SET_FOCUS, domain) == 1
}

/// 取走事件环里的全部事件（拷进 `out`，返回条数）并清空环。
pub fn poll(out: &mut [InputEvent]) -> usize {
    if !ensure() {
        return 0;
    }
    let n = call(INPUT_OP_POLL, 0) as usize;
    let m = n.min(out.len());
    unsafe {
        core::ptr::copy_nonoverlapping(share_vaddr() as *const InputEvent, out.as_mut_ptr(), m);
    }
    m
}

/// 把事件数组灌进服务事件环（驱动/自测用）。返回成功注入条数。
pub fn inject(events: &[InputEvent]) -> usize {
    if !ensure() {
        return 0;
    }
    let va = share_vaddr();
    unsafe {
        core::ptr::copy_nonoverlapping(
            events.as_ptr() as *const u8,
            va as *mut u8,
            core::mem::size_of_val(events),
        );
    }
    call(INPUT_OP_INJECT, events.len() as u64) as usize
}
