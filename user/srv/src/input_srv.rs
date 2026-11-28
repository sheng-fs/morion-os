//! 域 29 — input_srv：输入事件服务骨架（IN-1）。
//!
//! 回答「内核 64 字节键队列 → GUI」的路由问题：内核键队列只是**驱动侧临时来源**，
//! 面向图形的结构是这里的**事件 + 焦点路由**模型 ——
//!
//! 1. **事件化**：输入不再以「扫描码字节流」呈现，而是 [`InputEvent`]
//!    `{kind: 按下/抬起/重复, code: 键码, mods: 修饰键快照}`，经服务自己的**事件环**
//!    （有界 64 条，满了挤最老）缓存。
//! 2. **修饰键状态**：Shift/Ctrl/Alt 位图由服务维护，客户端不用自己算。
//! 3. **焦点路由**：焦点域号存在服务里（默认 8 = shell）。`SET_FOCUS` 换焦点，
//!    `POLL` 把事件拷进调用方共享页并清空环 —— 图形界面就是「一个客户端」：
//!    poll 自己的事件、按需设置焦点；多个窗口各 poll 各的，互不打架。
//! 4. **注入接口**：`INJECT` 让驱动（本轮先由自测扮演）把扫描码翻译成事件后灌进
//!    事件环。将来 kbd_srv / 真实驱动只需在翻译后调这一条 op，其余全部复用。
//!
//! 骨架阶段不做：不监督重启（init 的 DRIVER_MANIFESTS 不含本服务）、不连内核键队列。
//! 驱动继续走现有通路（内核键队列 + 前台 `SYS_READLINE`），两条路并行、可随时回退。

use crate::common::*;
use morion::syscall::*;

/// 事件环容量（有界；满时挤掉最老一条 —— 与内核键队列语义一致）。
const RING_MAX: usize = 64;

/// 输入服务状态。
struct InputState {
    /// 事件环：`head` 是最老事件的槽位，有效条目数 `count`。
    ring: [InputEvent; RING_MAX],
    head: usize,
    count: usize,
    /// 修饰键位图（INPUT_MOD_*；取自注入方给的最新快照）。
    mods: u8,
    /// 焦点域（默认 8 = shell）。
    focus: u64,
}

impl InputState {
    fn new() -> Self {
        Self {
            ring: [InputEvent::default(); RING_MAX],
            head: 0,
            count: 0,
            mods: 0,
            focus: SHELL_DOMAIN,
        }
    }

    /// 压入一条事件；环满时挤掉最老的一条。
    fn push(&mut self, ev: InputEvent) {
        if self.count == RING_MAX {
            self.ring[self.head] = ev;
            self.head = (self.head + 1) % RING_MAX;
        } else {
            let idx = (self.head + self.count) % RING_MAX;
            self.ring[idx] = ev;
            self.count += 1;
        }
    }

    /// 取走全部事件（写进 `out` 返回条数）并清空环。
    fn drain(&mut self, out: *mut u8, out_max: usize) -> u64 {
        let n = self.count.min(out_max);
        let mut i = 0usize;
        while i < n {
            let idx = (self.head + i) % RING_MAX;
            unsafe {
                let dst = out.add(i * core::mem::size_of::<InputEvent>()) as *mut InputEvent;
                core::ptr::write_unaligned(dst, self.ring[idx]);
            }
            i += 1;
        }
        self.head = (self.head + n) % RING_MAX;
        self.count -= n;
        n as u64
    }
}

/// `INPUT_OP_STATUS`：把版本/焦点/修饰键快照写进调用方共享页 `buf`，回复 1。
fn serve_status(st: &InputState, buf: u64) -> u64 {
    if buf == 0 {
        return 0;
    }
    let out = InputStatus {
        version: INPUT_PROTO_VERSION,
        focus: st.focus,
        mods: st.mods as u64,
    };
    unsafe {
        core::ptr::write_unaligned(buf as *mut InputStatus, out);
    }
    1
}

/// `INPUT_OP_INJECT`：把 `arg` 条事件从调用方共享页 `buf` 灌进事件环。
///
/// 事件自带修饰键快照，服务采信注入方（驱动）的最新 `mods`。回复成功注入条数。
fn serve_inject(st: &mut InputState, arg: u64, buf: u64) -> u64 {
    let n = (arg as usize).min(INPUT_INJECT_MAX);
    if buf == 0 {
        return 0;
    }
    let mut i = 0usize;
    while i < n {
        let ev = unsafe {
            core::ptr::read_unaligned(
                (buf as *const u8).add(i * core::mem::size_of::<InputEvent>()) as *const InputEvent,
            )
        };
        st.mods = ev.mods;
        st.push(ev);
        i += 1;
    }
    n as u64
}

/// 域 29 — input_srv 入口。
pub fn run() {
    let mut st = InputState::new();
    print("input_srv: skeleton up (events/focus ready, focus=");
    print_u64(st.focus);
    println(")");
    loop {
        let mut msg = Message {
            from: 0,
            to: 0,
            tag: 0,
            payload: [0; PAYLOAD_LEN],
        };
        if sys_try_recv(&mut msg as *mut Message as *mut u8) == u64::MAX {
            sys_sleep(20);
            continue;
        }
        let reply = match msg.tag {
            INPUT_REQ_TAG => {
                let req: InputReq =
                    unsafe { core::ptr::read_unaligned(msg.payload.as_ptr() as *const InputReq) };
                match req.op {
                    INPUT_OP_STATUS => serve_status(&st, req.buf),
                    INPUT_OP_SET_FOCUS => {
                        st.focus = req.arg;
                        print("input_srv: focus -> ");
                        print_u64(req.arg);
                        println("");
                        1
                    }
                    INPUT_OP_POLL => st.drain(req.buf as *mut u8, INPUT_POLL_MAX),
                    INPUT_OP_INJECT => serve_inject(&mut st, req.arg, req.buf),
                    _ => 0,
                }
            }
            _ => 0,
        };
        let _ = sys_reply(reply);
    }
}
