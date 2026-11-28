use crate::common::*;
use morion::syscall::*;

/// 每个域是否已经报告过缺页映射失败（只报第一次，避免故障域自我循环时刷爆控制台）。
const REPORT_DOMAINS: usize = 64;
static mut REPORTED: [bool; REPORT_DOMAINS] = [false; REPORT_DOMAINS];

/// 域 2 — 分页器: 经通用 IPC 阻塞接收缺页消息, 映射匿名零帧并回复。
pub fn run() {
    loop {
        let mut msg = Message {
            from: 0,
            to: 0,
            tag: 0,
            payload: [0; PAYLOAD_LEN],
        };
        sys_recv_msg(&mut msg as *mut Message as *mut u8);

        // 从 payload 前 24 字节解出缺页信息。
        let info: PageFaultInfo =
            unsafe { core::ptr::read_unaligned(msg.payload.as_ptr() as *const PageFaultInfo) };

        if sys_map_anon(info.fault_domain, info.fault_addr) != 1 {
            // 每个域只报一次：故障任务若陷入「缺页 → 补不上 → 再缺页」的循环，
            // 逐次打印会把串口/屏幕刷爆，反而让 shell 和日志都看不见。
            let d = info.fault_domain as usize;
            let first = unsafe {
                if d < REPORT_DOMAINS && !REPORTED[d] {
                    REPORTED[d] = true;
                    true
                } else {
                    false
                }
            };
            if first {
                print("pager: map_anon FAILED domain=");
                print_u64(info.fault_domain);
                print(" addr=0x");
                print_hex(info.fault_addr);
                print(" err=0x");
                print_hex(info.error_code);
                println("");
            }
        }

        sys_page_fault_reply();
    }
}
