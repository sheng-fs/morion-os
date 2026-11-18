//! **通用 DMA 池**（1C）: 给驱动域提供物理连续、零初始化、按域配额的内存。
//!
//! 与 [`super::frame_allocator::allocate_frames`] 的区别只在"记账与地址"这一层:
//! 帧分配器只管翻位图, 这里负责
//!
//!   1. 按 4 KiB 向上取整并检查单次 / 每域 / 全系统上限;
//!   2. 把物理连续帧映射到**固定的 DMA 池虚拟窗口** (每域独立页表, 故窗口可复用);
//!   3. 登记 `{domain, vaddr, paddr, pages}`, 供 [`syscall_free`] 与域退出回收;
//!   4. 域销毁 / 原地重启时 ([`release_domain`]) 逐页解映射并归还帧。
//!
//! DMA 池窗口从 `USER_SPACE_BASE + 16 MiB` 起、共 1 MiB, 与用户镜像 / 栈
//! (`+0x3F_9000`)、单实例设备窗口 (`+0x81_0000`)、多实例设备窗口 (`+0x60_0000`)
//! 均不重叠。窗口内按页 bump 分配; 某域最后一个分配释放后游标回到窗口起点。
//!
//! 记账表是**固定数组** (无 Vec / 堆): 池本身是内核 TCB 的一部分, 不应该在
//! 分配路径上再依赖堆。
//!
//! 并发: 与内核其它全局表一致, 整张表由 `spin::Mutex` 保护。syscall 入口已清 IF,
//! 单核下不会与中断处理并发; 锁仍保留, 以覆盖 boot / 未来 SMP 的调用。

use crate::cap::Capability;
use crate::memory::{frame_allocator, paging};

/// 页大小 (字节)。
const PAGE: u64 = 4096;

/// 单次分配上限: 64 页 = 256 KiB。
pub const MAX_ALLOC_PAGES: usize = 64;

/// 每域累计上限: 1 MiB。
pub const DOMAIN_LIMIT_BYTES: u64 = 1024 * 1024;

/// 全系统同时存活的分配数上限 (固定表大小)。
pub const MAX_ALLOCS: usize = 64;

/// 按域下标记账的域数上限 (`irq::ANY_MAX_DOMAINS` / 任务表上限同量级)。
pub const MAX_DOMAINS: usize = 64;

/// DMA 池虚拟窗口基址 (`USER_SPACE_BASE + 16 MiB`)。
pub const POOL_VADDR: u64 = paging::USER_SPACE_BASE + 0x100_0000;

/// DMA 池窗口大小 (1 MiB, 与每域累计上限一致)。
pub const POOL_BYTES: u64 = 1024 * 1024;

/// `SYS_DMA_ALLOC` 回写给用户态的分配描述 (24 字节, `#[repr(C)]`)。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct DmaBuf {
    /// 本域内的虚拟地址 (页对齐)。
    pub vaddr: u64,
    /// 物理基址 (页对齐、物理连续)。
    pub paddr: u64,
    /// 实际长度 (字节, 4 KiB 的整数倍)。
    pub len: u64,
}

/// 回写描述的长度 (用户态 ABI)。
pub const DMA_BUF_BYTES: usize = core::mem::size_of::<DmaBuf>();

/// 一条活动分配。
#[derive(Clone, Copy)]
struct DmaAlloc {
    domain: u64,
    vaddr: u64,
    paddr: u64,
    pages: u64,
    used: bool,
}

impl DmaAlloc {
    const EMPTY: DmaAlloc = DmaAlloc {
        domain: 0,
        vaddr: 0,
        paddr: 0,
        pages: 0,
        used: false,
    };
}

struct DmaState {
    allocs: [DmaAlloc; MAX_ALLOCS],
    /// 每域已用字节 (`DMA_USED[domain]`)。
    used: [u64; MAX_DOMAINS],
    /// 每域下一次分配的虚拟地址 (bump 游标)。
    next: [u64; MAX_DOMAINS],
}

static STATE: spin::Mutex<DmaState> = spin::Mutex::new(DmaState {
    allocs: [DmaAlloc::EMPTY; MAX_ALLOCS],
    used: [0; MAX_DOMAINS],
    next: [POOL_VADDR; MAX_DOMAINS],
});

/// `bytes` 向上取整后的页数; 0 或超过单次上限返回 `None`。
///
/// 纯函数 (不碰全局表), 供 syscall 与单测共用。
fn pages_for(bytes: u64) -> Option<usize> {
    if bytes == 0 {
        return None;
    }
    let pages = bytes.div_ceil(PAGE);
    if pages > MAX_ALLOC_PAGES as u64 {
        None
    } else {
        Some(pages as usize)
    }
}

/// 该域在已用 `used` 字节时再分配 `pages` 页是否仍在 1 MiB 配额内。
fn quota_allows(used: u64, pages: usize) -> bool {
    match used.checked_add(pages as u64 * PAGE) {
        Some(total) => total <= DOMAIN_LIMIT_BYTES,
        None => false,
    }
}

/// 从游标 `next` 起给 `pages` 页挑虚拟地址; 越过池窗口返回 `None`。
fn vaddr_fits(next: u64, pages: usize) -> Option<u64> {
    if next < POOL_VADDR || next & (PAGE - 1) != 0 {
        return None;
    }
    let end = next.checked_add(pages as u64 * PAGE)?;
    if end > POOL_VADDR + POOL_BYTES {
        None
    } else {
        Some(next)
    }
}

/// `SYS_DMA_ALLOC`: 分配 `bytes` 字节的物理连续、零初始化 DMA 缓冲。
///
/// 成功返回 1 并把 [`DmaBuf`] 写到用户态 `out_ptr`; 无权限 / 超配额 / 无内存 /
/// 坏指针返回 0。
pub fn syscall_alloc(bytes: u64, out_ptr: u64) -> u64 {
    let me = crate::scheduler::current_domain();
    if !crate::cap::has(me, Capability::Dma) {
        return 0;
    }
    let Some(pages) = pages_for(bytes) else {
        return 0;
    };
    // 用户输出指针先验: 分配本身有副作用, 坏指针不该白占配额。
    if !crate::syscall::user_buf_ok(out_ptr, DMA_BUF_BYTES as u64) {
        return 0;
    }

    let mut state = STATE.lock();
    let di = me as usize;
    if di >= MAX_DOMAINS {
        return 0;
    }
    if !quota_allows(state.used[di], pages) {
        return 0;
    }
    let Some(vaddr) = vaddr_fits(state.next[di], pages) else {
        return 0;
    };
    // 池窗口是约定保留的, 但用户仍可能用 `SYS_ALLOC_PAGE` 抢占该地址 ——
    // 已有映射时整体拒绝, 不覆盖别人的页。
    for i in 0..pages as u64 {
        if paging::resolve_user_page(me, vaddr + i * PAGE).is_some() {
            return 0;
        }
    }
    let Some(slot) = state.allocs.iter().position(|a| !a.used) else {
        return 0;
    };
    let Some(paddr) = frame_allocator::allocate_frames(pages) else {
        return 0;
    };
    // 交给设备/驱动前必须清零 (分配器只翻位图, 帧里是上一任占用者的残留)。
    unsafe {
        core::ptr::write_bytes(paddr as *mut u8, 0, pages * PAGE as usize);
    }

    let mut mapped = 0u64;
    for i in 0..pages as u64 {
        match paging::try_map_user_page(
            me,
            vaddr + i * PAGE,
            paddr + i * PAGE,
            paging::UserPagePerm::ReadWrite,
        ) {
            Ok(()) => mapped += 1,
            Err(_) => break,
        }
    }
    if mapped != pages as u64 {
        // 半成品回收: 已建映射逐页撤销, 整段物理帧归还。
        for i in 0..mapped {
            paging::unmap_user_page(me, vaddr + i * PAGE);
        }
        for i in 0..pages as u64 {
            frame_allocator::free_frame(paddr + i * PAGE);
        }
        return 0;
    }

    state.allocs[slot] = DmaAlloc {
        domain: me,
        vaddr,
        paddr,
        pages: pages as u64,
        used: true,
    };
    state.used[di] += pages as u64 * PAGE;
    state.next[di] = vaddr + pages as u64 * PAGE;

    let rec = DmaBuf {
        vaddr,
        paddr,
        len: pages as u64 * PAGE,
    };
    unsafe {
        core::ptr::write(out_ptr as *mut DmaBuf, rec);
    }
    1
}

/// `SYS_DMA_FREE`: 释放本域 `vaddr` 处由 `SYS_DMA_ALLOC` 得到的分配。
///
/// 只认本域登记过的地址; 成功返回 1, 否则 0。
pub fn syscall_free(vaddr: u64) -> u64 {
    let me = crate::scheduler::current_domain();
    if !crate::cap::has(me, Capability::Dma) {
        return 0;
    }

    let alloc = {
        let mut state = STATE.lock();
        let Some(idx) = state
            .allocs
            .iter()
            .position(|a| a.used && a.domain == me && a.vaddr == vaddr)
        else {
            return 0;
        };
        let alloc = state.allocs[idx];
        state.allocs[idx] = DmaAlloc::EMPTY;
        let di = me as usize;
        if di < MAX_DOMAINS {
            state.used[di] = state.used[di].saturating_sub(alloc.pages * PAGE);
            // 该域已无活动分配: 游标回到窗口起点, 避免反复 alloc/free 把 VA 耗尽。
            if !state.allocs.iter().any(|a| a.used && a.domain == me) {
                state.next[di] = POOL_VADDR;
            }
        }
        alloc
    };

    release_alloc(me, alloc, true);
    1
}

/// 域销毁 / 原地重启时回收该域的全部 DMA 分配。
///
/// 调用者须在域仍然存活 (PML4 仍可取) 时调用 —— `domain::destroy` / `domain::reset`
/// 都在清地址空间之前调它。
pub fn release_domain(domain: u64) {
    let di = domain as usize;
    let mut drained = [DmaAlloc::EMPTY; MAX_ALLOCS];
    let mut count = 0usize;
    {
        let mut state = STATE.lock();
        for slot in state.allocs.iter_mut() {
            if slot.used && slot.domain == domain {
                if count < drained.len() {
                    drained[count] = *slot;
                    count += 1;
                }
                *slot = DmaAlloc::EMPTY;
            }
        }
        if di < MAX_DOMAINS {
            state.used[di] = 0;
            state.next[di] = POOL_VADDR;
        }
    }
    for alloc in &drained[..count] {
        // 域仍存活时才能安全遍历它的页表; 已销毁的域只剩物理帧需要归还。
        release_alloc(domain, *alloc, crate::domain::is_alive(domain));
    }
}

/// 逐页撤销映射并归还物理帧。
fn release_alloc(domain: u64, alloc: DmaAlloc, unmap: bool) {
    for i in 0..alloc.pages {
        if unmap {
            paging::unmap_user_page(domain, alloc.vaddr + i * PAGE);
        }
        frame_allocator::free_frame(alloc.paddr + i * PAGE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 字节数 → 页数: 向上取整; 0 与超过 64 页一律拒绝。
    #[test]
    fn pages_round_up_and_bounds() {
        assert_eq!(pages_for(0), None);
        assert_eq!(pages_for(1), Some(1));
        assert_eq!(pages_for(PAGE), Some(1));
        assert_eq!(pages_for(PAGE + 1), Some(2));
        assert_eq!(pages_for(8 * PAGE), Some(8));
        assert_eq!(
            pages_for(MAX_ALLOC_PAGES as u64 * PAGE),
            Some(MAX_ALLOC_PAGES)
        );
        assert_eq!(pages_for(MAX_ALLOC_PAGES as u64 * PAGE + 1), None);
    }

    /// 每域配额: 恰好 1 MiB 放行, 再多一页拒绝; 已用值异常 (加法溢出) 也拒绝。
    #[test]
    fn quota_enforces_one_mebibyte_per_domain() {
        assert!(quota_allows(0, MAX_ALLOC_PAGES));
        assert!(quota_allows(
            DOMAIN_LIMIT_BYTES - MAX_ALLOC_PAGES as u64 * PAGE,
            MAX_ALLOC_PAGES
        ));
        assert!(!quota_allows(DOMAIN_LIMIT_BYTES - PAGE, 2));
        assert!(quota_allows(DOMAIN_LIMIT_BYTES, 0)); // 0 页不占配额 (由 pages_for 挡)
        assert!(!quota_allows(u64::MAX - PAGE + 1, 2)); // 加法溢出
    }

    /// 池虚拟窗口: 越界 / 未对齐 / 加法溢出都必须拒绝。
    #[test]
    fn pool_window_bounds() {
        assert_eq!(vaddr_fits(POOL_VADDR, 1), Some(POOL_VADDR));
        assert_eq!(
            vaddr_fits(POOL_VADDR + POOL_BYTES - PAGE, 1),
            Some(POOL_VADDR + POOL_BYTES - PAGE)
        );
        assert_eq!(vaddr_fits(POOL_VADDR + POOL_BYTES - PAGE, 2), None);
        assert_eq!(vaddr_fits(POOL_VADDR - PAGE, 1), None);
        assert_eq!(vaddr_fits(POOL_VADDR + 1, 1), None);
        assert_eq!(vaddr_fits(u64::MAX & !(PAGE - 1), 2), None);
    }
}
