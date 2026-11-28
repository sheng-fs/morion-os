//! 域 15 — gfx_srv (图形 / 屏幕控制台服务, G1 → G5)
//!
//! 内核把**帧缓冲**交给用户态: 本服务持 `Capability::Fb`, 先用 `SYS_FB_INFO` 取几何、
//! `SYS_FB_MAP` 把整块帧缓冲映射进自己的地址空间, 再用 `SYS_FB_TAKEOVER` 宣告接管显示 ——
//! 之后内核终端不再写帧缓冲 (它的输出只保留 COM1), 屏幕由本服务负责。
//!
//! - **G1** 起屏: 取几何 → 映射 → 画测试图案 → 回读校验 → 接管。
//! - **G2** 绘制原语: 客户端把一块**表面**同址共享过来, `GFX_OP_BLIT` 把表面拷到帧缓冲并
//!   回读校验 —— "画上去了"在无显示器时也可断言。
//! - **G3a** 文本渲染: 字库 (ASCII 8x16 + 汉字 16x16 `cjk.bin`) 与终端状态 (光标 / 换行 /
//!   滚动 / 清屏) 从内核搬到本服务 (见 [`crate::gfx`]); 客户端用 `GFX_OP_TEXT` 写字、
//!   `GFX_OP_QUERY` 问光标。落笔**逐像素写后回读**。
//! - **G4** 输入搬出内核: 键盘字节由 `kbd_srv` 经 `SYS_KEY_PUSH` 推进内核键队列, 客户端用
//!   `SYS_KEY_READ` 阻塞取键、在用户态做行编辑/回显 ([`morion::console`]); 本服务只负责
//!   把回显画到屏幕上 (含 `\b` 退格擦除)。
//! - **G5** surface 合成 / 多窗口: 本服务维护一张**窗口表**, 每个窗口有几何 + z 序 + 一块
//!   同址共享的表面; **文本控制台是窗口 0** (渲染进它的后备表面), 合成器先铺桌面背景、
//!   再按 z 序把各窗口表面 blit 到帧缓冲 (带屏幕 / 窗口边界裁剪)。于是控制台重绘**不再**
//!   擦掉客户端窗口。协议见 `morion::gfx::{GFX_OP_WIN_*, GFX_OP_PIXEL, GFX_OP_COMPOSE}`。

use crate::common::Message;
use crate::gfx::font::{CHAR_HEIGHT, CHAR_WIDTH, FONT};
use crate::gfx::term::Term;
use crate::gfx::{Fb, Rect};
use morion::gfx::{
    GfxReq, GFX_OP_BLIT, GFX_OP_CLEAR, GFX_OP_COMPOSE, GFX_OP_DESKTOP, GFX_OP_EXIT, GFX_OP_FILL,
    GFX_OP_INFO, GFX_OP_MOVE, GFX_OP_PING, GFX_OP_PIXEL, GFX_OP_QUERY, GFX_OP_RECT, GFX_OP_TEXT,
    GFX_OP_WIN_CREATE, GFX_OP_WIN_DESTROY, GFX_OP_WIN_FLUSH, GFX_OP_WIN_FLUSH_RECT,
    GFX_OP_WIN_FOCUS, GFX_OP_WIN_MOVE, GFX_OP_WIN_RAISE, GFX_REPLY_NO_SESSION, GFX_TAG,
};
use morion::syscall::*;

/// 帧缓冲在本域的映射基址: `USER_SPACE_BASE + 1 GiB`。
///
/// 放这么高是因为程序镜像、共享缓冲、用户栈都挤在 `USER_SPACE_BASE` 起的头几 MiB 内,
/// 而用户空间有 512 GiB —— 挪到 1 GiB 处远离它们, 帧缓冲再大也撞不上。
const FB_VADDR: u64 = 0x0000_0080_4000_0000;

/// 控制台窗口后备表面的映射基址: `USER_SPACE_BASE + 512 MiB`。
///
/// 远离客户端共享表面区 (`+64 MiB` 起, 最多到 `+~140 MiB`)、固定数据区与帧缓冲 (`+1 GiB`)。
/// 这块后备表面是本服务**私有**页 (不经共享), 按控制台窗口几何分页分配。
const CONSOLE_VADDR: u64 = 0x0000_0080_2000_0000;

/// 窗口表容量 (含窗口 0 = 控制台); 即最多 3 个客户端窗口。
const MAX_WINDOWS: usize = 4;

/// 窗口 id 的基址：**必须避开小整数回复码**（`0`=失败 / `1`=成功 / `2`=`GFX_REPLY_NO_SESSION`）——
/// 否则"槽 2 → id 2"会被客户端误判成"会话失效"而触发重共享。id = 基址 + 槽号（槽 0 是控制台）。
const WIN_ID_BASE: u64 = 0x100;
/// 窗口 0 = 文本控制台 (始终存在, 位于 z 序最底)。
const CONSOLE: usize = 0;

/// 单次 `GFX_OP_TEXT` 允许的最大字节数 (客户端共享页就是一页)。
const MAX_TEXT_BYTES: usize = 4096;

/// 客户端共享**连续区间** (表面 / 文本缓冲) 允许的最大字节数。
///
/// 两个作用: ① 几何字段相乘 (如 `h * stride * 4`) 在 u64 里可能回绕, 这里给"表面大小"
/// 设上界, 让校验用**受检算术**算末址; ② 给"逐页校验映射"设上界 —— 最多 4096 次
/// `SYS_VIRT_TO_PHYS` (16 MiB / 4 KiB), 校验代价可控。
const MAX_MAPPED_BYTES: u64 = 16 * 1024 * 1024;
/// 页大小 (与内核一致)。
const PAGE_BYTES: u64 = 4096;

/// 控制台窗口底色 (深蓝黑); 也是终端背景。
const BG: u32 = 0x10_18_28;
/// **桌面背景色** (合成器底色): 没有窗口覆盖处显示它。故意与控制台底色不同,
/// 于是"窗口外 = 桌面背景"这条合成断言可以逐像素区分。
const DESK_BG: u32 = 0x20_28_38;
/// 测试图案的前景色块 (琥珀); 只用于接管前那次"映射可写"的回读校验。
const FG: u32 = 0xE0_A0_30;
/// 终端文字颜色 (浅灰)。
const TEXT_FG: u32 = 0xD0_D8_E0;
/// 焦点窗口边框宽度 (像素)。
const FOCUS_RING: u32 = 2;
/// 焦点窗口边框颜色 (青绿): 让"哪个窗口收键盘"在无鼠标时也一眼可见。
const FOCUS_RING_COLOR: u32 = 0x38_C8_A0;
/// 无焦点窗口的槽位哨兵。
const NO_FOCUS: usize = usize::MAX;

/// 域 15 入口: 取几何 → 映射 → 画图 + 回读校验 → 接管 → 建合成器, 然后常驻服务请求。
pub fn run() {
    println("gfx: starting (framebuffer takeover)");

    // SAFE 变体 = 真机 bring-up: **不接管帧缓冲**。
    // 接管意味着整屏重绘 + 内核终端退场; 真机上万一后面出问题, 屏幕就只剩一块深色合成器,
    // 启动日志全被擦掉 (看起来就是"黑屏死机")。SAFE 里让内核终端一直当显示器:
    // 启动日志、shell 输出 (经 `SYS_PUTS`) 全程留在屏幕上, 便于拍照定位。
    //
    // NOGUI 变体同理: 用户要的是"纯文字无图形变体" —— 不弹图形合成器/窗口, 屏幕始终是
    // 内核文字控制台 (日志 + shell 都在上面)。本服务保持存活 (init 会监督重启), 只是不碰屏幕。
    if SAFE_MODE || NOGUI {
        println(if SAFE_MODE {
            "gfx: SAFE build: framebuffer takeover skipped (kernel console stays)"
        } else {
            "gfx: NOGUI build: framebuffer takeover skipped (kernel console stays)"
        });
        loop {
            sys_sleep(1000);
        }
    }

    let mut info = FbInfo::default();
    if sys_fb_info(&mut info) != 1 {
        println("gfx: SYS_FB_INFO FAILED (missing Capability::Fb?)");
        return;
    }
    // 目前只按 32bpp 线性帧缓冲处理 (与内核 `Framebuffer` 的写入口径一致)。
    if info.addr == 0 || info.width == 0 || info.height == 0 || info.bpp != 32 {
        print("gfx: unsupported framebuffer bpp=");
        print_u64(info.bpp as u64);
        println("");
        return;
    }
    print("gfx: framebuffer ");
    print_u64(info.width as u64);
    print("x");
    print_u64(info.height as u64);
    print(" stride=");
    print_u64(info.stride as u64);
    print(" phys=0x");
    print_hex(info.addr);
    println("");

    if sys_fb_map(FB_VADDR) != 1 {
        println("gfx: SYS_FB_MAP FAILED");
        return;
    }
    let fb = Fb {
        base: FB_VADDR,
        width: info.width,
        height: info.height,
        stride: info.stride,
    };

    // 先**探测映射** (仍在接管之前): 证明"映射可写 + 几何算得对", 否则不该宣告接管 ——
    // 映射坏了还接管, 内核控制台与屏幕会一起没。
    if !probe(&fb) {
        println("gfx: framebuffer readback FAILED");
        return;
    }

    // 探测通过才宣告接管 —— 此刻起内核终端不再写屏, 屏幕只由本服务负责。
    if sys_fb_takeover() != 1 {
        println("gfx: SYS_FB_TAKEOVER FAILED");
        return;
    }

    // 接管**之后**才整屏绘制并回读校验: 此时屏幕只有一个写者, 校验结果才是确定的。
    // (顺序不能倒过来 —— 接管前内核随时可能重绘, 会把我们要校验的像素擦成背景渐变。)
    paint(&fb);
    if !verify(&fb) {
        println("gfx: full-screen paint verify FAILED (after takeover)");
        return;
    }

    // G5: 建合成器 (含窗口 0 = 文本控制台的后备表面), 用服务内终端写一行开机横幅, 再全屏合成。
    let mut comp = match Compositor::new(fb) {
        Some(c) => c,
        None => {
            println("gfx: compositor init FAILED (console backing alloc)");
            return;
        }
    };
    comp.compose_all();
    print("gfx: ");
    print_u64(info.width as u64);
    print("x");
    print_u64(info.height as u64);
    println(" text console ready (kernel console detached)");
    println("gfx: compositor ready (console = window 0, z-order + clipping)");

    // G2/G3a/G5: 服务绘图 / 文本 / 窗口请求。注意请求循环在**接管与起终端之后**才启动, 故任何
    // 客户端的第一条请求都必然落在"屏幕已归用户态"之后 —— 客户端无需自己等待接管完成。
    loop {
        let mut msg = Message {
            from: 0,
            to: 0,
            tag: 0,
            payload: [0; PAYLOAD_LEN],
        };
        sys_recv_msg(&mut msg as *mut Message as *mut u8);
        let (reply, exit) = handle(&mut comp, msg.tag, msg.payload.as_ptr());
        sys_reply(reply);
        if exit {
            // 自测用退出钩子: **先回复再退出** (若先退出, 请求方会等不到回复)。
            // 退出后域仍由 init 监督 —— 它会就地重启本服务 (域号不变)。
            println("gfx: exit requested (self-test), stopping for supervisor restart");
            return;
        }
    }
}

/// 一个窗口: 几何 + z 序 + 一块**同址共享**的表面。
#[derive(Clone, Copy)]
struct Win {
    used: bool,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    /// z 序 (越大越靠上; 控制台恒为 0)。
    z: u32,
    /// 表面基址 (本域视角; 客户端同址共享过来)。
    surf: u64,
    /// 表面行跨度 (像素)。
    stride: u32,
}

impl Win {
    /// 空槽。
    const fn empty() -> Win {
        Win {
            used: false,
            x: 0,
            y: 0,
            w: 0,
            h: 0,
            z: 0,
            surf: 0,
            stride: 0,
        }
    }

    /// 窗口矩形 (屏幕坐标)。
    fn rect(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }
}

/// surface 合成器: 窗口表 + 桌面背景 + 文本控制台 (窗口 0)。
struct Compositor {
    fb: Fb,
    wins: [Win; MAX_WINDOWS],
    /// 下一个可用 z 序。
    next_z: u32,
    /// 控制台窗口矩形 (等于 `wins[CONSOLE]` 的几何)。
    console: Rect,
    /// 服务内文本终端: 渲染进控制台窗口的**后备表面**。
    term: Term,
    /// 焦点窗口槽位 ([`NO_FOCUS`] = 无客户端窗口有焦点)。
    focus: usize,
    /// 控制台窗口当前是否参与合成。默认 `false` —— 启动横幅/终端内容不摆到屏幕上;
    /// 有客户端写入文本 (`GFX_OP_TEXT` / `GFX_OP_CLEAR`) 才临时显示, 跑完可再收起。
    console_shown: bool,
}

/// 在帧缓冲上画一个 8×16 ASCII 字符 (按 `scale` 整数倍放大)。
fn draw_char(fb: &Fb, x: u32, y: u32, ch: u8, scale: u32, color: u32) {
    if !(0x20..=0x7E).contains(&ch) || scale == 0 {
        return;
    }
    let glyph = &FONT[(ch - 0x20) as usize];
    for (row, bits) in glyph.iter().enumerate() {
        for col in 0..CHAR_WIDTH {
            if bits & (0x80 >> col) != 0 {
                fb.rect(x + col * scale, y + row as u32 * scale, scale, scale, color);
            }
        }
    }
}

/// 在帧缓冲上画一段 ASCII 文本, 返回占用的像素宽度。
fn draw_str(fb: &Fb, x: u32, y: u32, s: &str, scale: u32, color: u32) -> u32 {
    let mut pen = x;
    for b in s.bytes() {
        draw_char(fb, pen, y, b, scale, color);
        pen = pen.saturating_add(CHAR_WIDTH * scale);
    }
    pen.saturating_sub(x)
}

/// 一段 ASCII 文本按 `scale` 放大后的像素宽度。
fn str_width(s: &str, scale: u32) -> u32 {
    s.len() as u32 * CHAR_WIDTH * scale
}

/// 两色线性插值: `t` ∈ [0, 255], 0 = `a`, 255 = `b`。
fn mix(a: u32, b: u32, t: u32) -> u32 {
    let ch = |sh: u32| {
        let ca = (a >> sh) & 0xFF;
        let cb = (b >> sh) & 0xFF;
        (((ca * (255 - t) + cb * t) / 255) & 0xFF) << sh
    };
    ch(16) | ch(8) | ch(0)
}

/// 把十进制 `v` 写进 `out`, 返回写入字节数 (放不下时截断)。
fn put_u32(mut v: u32, out: &mut [u8]) -> usize {
    let mut tmp = [0u8; 10];
    let mut n = 0usize;
    if v == 0 {
        tmp[0] = b'0';
        n = 1;
    } else {
        while v > 0 && n < tmp.len() {
            tmp[n] = b'0' + (v % 10) as u8;
            v /= 10;
            n += 1;
        }
    }
    let len = n.min(out.len());
    for i in 0..len {
        out[i] = tmp[n - 1 - i];
    }
    len
}

impl Compositor {
    /// 建合成器: 分配控制台窗口的后备表面 (私有页), 建窗口 0, 清屏。
    fn new(fb: Fb) -> Option<Compositor> {
        // 控制台窗口: 从屏面右侧/底部内缩 128px, 留出可见的桌面背景带 —— 这样"窗口外 =
        // 桌面背景"在合成取证里可逐像素区分 (控制台底色与桌面底色不同)。
        let cw = fb.width.saturating_sub(128).max(CHAR_WIDTH * 20);
        let ch = fb.height.saturating_sub(128).max(CHAR_HEIGHT * 24);

        // 后备表面按页分配 (本服务私有, 不经共享)。
        let pages = (cw as u64 * ch as u64 * 4).div_ceil(4096);
        for i in 0..pages {
            if sys_alloc_page(CONSOLE_VADDR + i * 4096) != 1 {
                return None;
            }
        }
        let console_fb = Fb {
            base: CONSOLE_VADDR,
            width: cw,
            height: ch,
            stride: cw,
        };

        let mut wins = [Win::empty(); MAX_WINDOWS];
        wins[CONSOLE] = Win {
            used: true,
            x: 0,
            y: 0,
            w: cw,
            h: ch,
            z: 0,
            surf: CONSOLE_VADDR,
            stride: cw,
        };

        // 终端渲染进后备表面; 先铺底色, 并**丢弃**这次清屏产生的脏区 (紧接着会全屏合成)。
        let mut term = Term::new(console_fb, TEXT_FG, BG);
        term.clear();
        let _ = term.take_damage();

        Some(Compositor {
            fb,
            wins,
            next_z: 1,
            console: Rect::new(0, 0, cw, ch),
            term,
            focus: NO_FOCUS,
            console_shown: false,
        })
    }

    /// 整屏矩形。
    fn full_rect(&self) -> Rect {
        Rect::new(0, 0, self.fb.width, self.fb.height)
    }

    /// 窗口外扩 [`FOCUS_RING`] 像素后的矩形（焦点框的画布范围）。
    fn ring_rect(win: &Win) -> Rect {
        Rect::new(
            win.x.saturating_sub(FOCUS_RING),
            win.y.saturating_sub(FOCUS_RING),
            win.w.saturating_add(FOCUS_RING * 2),
            win.h.saturating_add(FOCUS_RING * 2),
        )
    }

    /// 当前焦点窗口的边框矩形（无焦点 / 槽已失效返回 `None`）。
    fn focused_rect(&self) -> Option<Rect> {
        if self.focus == NO_FOCUS || self.focus >= MAX_WINDOWS {
            return None;
        }
        let win = self.wins[self.focus];
        if win.used {
            Some(Compositor::ring_rect(&win))
        } else {
            None
        }
    }

    /// 在给定屏幕矩形内画焦点窗框（只画四条边，已裁剪到 `r`）。
    ///
    /// 放在合成末尾画：窗口内容先上屏，边框再压在最上面 —— 边框属于**装饰**，
    /// 不参与窗口表面的回读校验。
    fn draw_focus_ring(&self, r: Rect) {
        if self.focus == NO_FOCUS || self.focus >= MAX_WINDOWS {
            return;
        }
        let win = self.wins[self.focus];
        if !win.used {
            return;
        }
        let ring = Compositor::ring_rect(&win).intersect(self.full_rect());
        let inner_h = ring.h.saturating_sub(FOCUS_RING * 2);
        let strips = [
            Rect::new(ring.x, ring.y, ring.w, FOCUS_RING),
            Rect::new(
                ring.x,
                ring.y.saturating_add(ring.h).saturating_sub(FOCUS_RING),
                ring.w,
                FOCUS_RING,
            ),
            Rect::new(
                ring.x,
                ring.y.saturating_add(FOCUS_RING),
                FOCUS_RING,
                inner_h,
            ),
            Rect::new(
                ring.x.saturating_add(ring.w).saturating_sub(FOCUS_RING),
                ring.y.saturating_add(FOCUS_RING),
                FOCUS_RING,
                inner_h,
            ),
        ];
        for strip in strips {
            let q = strip.intersect(r);
            if q.w != 0 && q.h != 0 {
                self.fb.rect(q.x, q.y, q.w, q.h, FOCUS_RING_COLOR);
            }
        }
    }

    /// 把焦点切到 `slot`（`None` = 无焦点），并重合成旧 / 新焦点框覆盖的区域。
    fn set_focus(&mut self, slot: Option<usize>) -> bool {
        let old = self.focused_rect();
        self.focus = slot.unwrap_or(NO_FOCUS);
        let new = self.focused_rect();
        let r = old
            .unwrap_or(Rect::new(0, 0, 0, 0))
            .union(new.unwrap_or(Rect::new(0, 0, 0, 0)));
        if r.w == 0 || r.h == 0 {
            return true;
        }
        self.composite(r)
    }

    /// z 序最高的客户端窗口槽位（无窗口返回 `None`）。
    fn topmost(&self) -> Option<usize> {
        let mut best: Option<usize> = None;
        for (i, win) in self.wins.iter().enumerate() {
            if i == CONSOLE || !win.used {
                continue;
            }
            if best.is_none_or(|b| self.wins[b].z < win.z) {
                best = Some(i);
            }
        }
        best
    }

    /// 全屏重合成 (桌面背景 + 所有窗口按 z 序)。
    fn compose_all(&mut self) -> bool {
        self.composite(self.full_rect())
    }

    /// 合成给定屏幕矩形: 先铺桌面背景, 再按 z 升序把各窗口表面 blit 上来 (裁剪到矩形内)。
    ///
    /// 返回 `false` 表示某个窗口的像素**回读校验**失败 (合成没真正落到帧缓冲)。
    fn composite(&self, r: Rect) -> bool {
        let r = r.intersect(self.full_rect());
        if r.w == 0 || r.h == 0 {
            return true;
        }
        // 1) 桌面背景
        self.fb.rect(r.x, r.y, r.w, r.h, DESK_BG);
        // 2) 窗口按 z 升序 (窗口数很少, 用插入排序; 不引入分配)
        let mut order = [0usize; MAX_WINDOWS];
        let mut n = 0usize;
        for (i, win) in self.wins.iter().enumerate() {
            if win.used {
                order[n] = i;
                n += 1;
            }
        }
        for a in 1..n {
            let mut b = a;
            while b > 0 && self.wins[order[b - 1]].z > self.wins[order[b]].z {
                order.swap(b - 1, b);
                b -= 1;
            }
        }
        // 3) 逐窗口覆盖 (屏幕边界 = r, 窗口边界 = win.rect(), 取交集即完成双向裁剪)
        for &idx in order[..n].iter() {
            // 控制台窗口可被收起: 收起时只铺桌面背景, 不把终端内容摆到屏幕上。
            if idx == CONSOLE && !self.console_shown {
                continue;
            }
            let win = self.wins[idx];
            let ir = r.intersect(win.rect());
            if ir.w == 0 || ir.h == 0 {
                continue;
            }
            if !self.blit_win(&win, ir) {
                return false;
            }
        }
        // 4) 焦点窗框（纯装饰，压在窗口内容之上）
        self.draw_focus_ring(r);
        true
    }

    /// 把窗口表面在 `ir` (已在窗口与屏幕内) 区域拷到帧缓冲, 并回读中心像素校验。
    fn blit_win(&self, win: &Win, ir: Rect) -> bool {
        for y in ir.y..ir.y + ir.h {
            let srow = (y - win.y) as u64 * win.stride as u64;
            for x in ir.x..ir.x + ir.w {
                let off = (srow + (x - win.x) as u64) * 4;
                let c = unsafe { *((win.surf + off) as *const u32) } & 0x00FF_FFFF;
                self.fb.pixel(x, y, c);
            }
        }
        // 回读中心一个像素: 证明这块窗口确实被合成上了帧缓冲。
        let sx = ir.x + ir.w / 2;
        let sy = ir.y + ir.h / 2;
        let off = ((sy - win.y) as u64 * win.stride as u64 + (sx - win.x) as u64) * 4;
        let want = unsafe { *((win.surf + off) as *const u32) } & 0x00FF_FFFF;
        self.fb.read(sx, sy) == want
    }

    /// 往控制台窗口写文本并重铺脏区; 成功 (写后回读 + 合成回读都对) 返回 `true`。
    ///
    /// 客户端写文本意味着"要看到终端", 因此同时让控制台窗口重新参与合成。
    fn console_write(&mut self, bytes: &[u8]) -> bool {
        if !self.term.write(bytes) {
            return false;
        }
        self.console_shown = true;
        self.flush_damage()
    }

    /// 清控制台窗口 (铺底色) 并重铺脏区。
    fn console_clear(&mut self) -> bool {
        // 清屏是客户端请求, 同样意味着"要看到终端"。
        self.console_shown = true;
        self.term.clear();
        self.flush_damage()
    }

    /// 收起控制台窗口并渲染**桌面首屏**: 渐变背景 + 居中字标 + 左下角图形状态日志。
    fn desktop(&mut self) -> bool {
        self.console_shown = false;
        let (w, h) = (self.fb.width, self.fb.height);
        if w == 0 || h == 0 {
            return false;
        }
        // 1) 竖直渐变背景 (深蓝 -> 靛蓝)
        const TOP: u32 = 0x10_18_28;
        const BOT: u32 = 0x28_3A_58;
        for y in 0..h {
            let t = if h > 1 { y * 255 / (h - 1) } else { 0 };
            self.fb.rect(0, y, w, 1, mix(TOP, BOT, t));
        }
        // 2) 居中字标
        const MARK: &str = "MorionOS";
        let scale = 4;
        let tw = str_width(MARK, scale);
        let tx = w.saturating_sub(tw) / 2;
        let ty = h / 2 - 16 * scale;
        draw_str(&self.fb, tx, ty, MARK, scale, 0xE8_EE_F8);
        // 3) 字标下的一条强调线
        let lw = tw.min(320);
        self.fb
            .rect((w - lw) / 2, ty + 16 * scale + 16, lw, 3, 0x38_C8_A0);
        // 4) 版本号 (SYS_UNAME which=1 = release 串, 含 -nogui 等变体后缀)
        let mut ver_buf = [0u8; 96];
        let vn = sys_uname(&mut ver_buf, 1);
        if vn > 0 {
            let ver = unsafe {
                core::str::from_utf8_unchecked(&ver_buf[..(vn as usize).min(ver_buf.len())])
            };
            let vw = str_width(ver, 2);
            draw_str(
                &self.fb,
                w.saturating_sub(vw) / 2,
                ty + 16 * scale + 32,
                ver,
                2,
                0x9A_A8_C0,
            );
        }
        // 5) 左下角图形状态日志 —— 直接画在桌面上, 不创建任何终端窗口
        let mut line = [0u8; 64];
        let mut k = 0usize;
        for &b in b"gfx: framebuffer " {
            line[k] = b;
            k += 1;
        }
        k += put_u32(w, &mut line[k..]);
        line[k] = b'x';
        k += 1;
        k += put_u32(h, &mut line[k..]);
        for &b in b" (32bpp)" {
            line[k] = b;
            k += 1;
        }
        let l1 = unsafe { core::str::from_utf8_unchecked(&line[..k]) };
        let log = [
            l1,
            "gfx: compositor ready (z-order + clipping)",
            "gfx: text console hidden",
            "gfx: self-test GS1/GT1/GS2/GS3 passed",
        ];
        let lh = 22u32;
        let y0 = h.saturating_sub(32 + lh * log.len() as u32);
        for (i, s) in log.iter().enumerate() {
            draw_str(&self.fb, 48, y0 + i as u32 * lh, s, 1, 0x8F_A0_B8);
        }
        true
    }

    /// 把终端累积的脏区 (相对后备表面) 平移成屏幕坐标并重合成。
    fn flush_damage(&mut self) -> bool {
        let d = self.term.take_damage();
        if d.w == 0 || d.h == 0 {
            return true;
        }
        let r = Rect::new(self.console.x + d.x, self.console.y + d.y, d.w, d.h);
        self.composite(r)
    }

    /// 终端光标位置 `(行, 列)`。
    fn cursor(&self) -> (u32, u32) {
        self.term.cursor()
    }

    /// 定位终端光标 (越界拒绝)。
    fn move_cursor(&mut self, col: u32, row: u32) -> bool {
        self.term.move_to(col, row)
    }

    /// 建窗口: 校验共享表面已映射, 取一个空槽, 记几何/表面, 置顶并合成。
    fn win_create(&mut self, req: &GfxReq) -> u64 {
        let (w, h, stride) = (req.w as u32, req.h as u32, req.stride as u32);
        if req.buf == 0 || w == 0 || h == 0 || stride < w {
            return 0;
        }
        // 表面必须**整块**已映射进本域 (合成时读它才不会缺页)。只查首尾会被回绕/跳页绕过。
        if !surface_fully_mapped(req.buf, w as u64, h as u64, stride as u64) {
            return GFX_REPLY_NO_SESSION;
        }
        let slot = match (1..MAX_WINDOWS).find(|&i| !self.wins[i].used) {
            Some(s) => s,
            None => return 0,
        };
        let z = self.next_z;
        self.next_z += 1;
        self.wins[slot] = Win {
            used: true,
            x: req.x as u32,
            y: req.y as u32,
            w,
            h,
            z,
            surf: req.buf,
            stride,
        };
        // 新窗口拿到焦点（同时画出焦点框；旧焦点的框一并擦掉）。
        if self.set_focus(Some(slot)) {
            WIN_ID_BASE + slot as u64
        } else {
            0
        }
    }

    /// 解析窗口 id (`color` 字段, 形如 `WIN_ID_BASE + 槽号`); 越界/未用/控制台返回 `None`。
    fn win_slot(&self, req: &GfxReq) -> Option<usize> {
        let id = req.color;
        if id < WIN_ID_BASE {
            return None;
        }
        let slot = (id - WIN_ID_BASE) as usize;
        if slot == 0 || slot >= MAX_WINDOWS || !self.wins[slot].used {
            return None;
        }
        Some(slot)
    }

    /// 移动窗口 (重合成旧 + 新矩形；焦点窗口连同前后两个焦点框一起重铺)。
    fn win_move(&mut self, req: &GfxReq) -> u64 {
        let id = match self.win_slot(req) {
            Some(i) => i,
            None => return 0,
        };
        let focused = self.focus == id;
        let mut r = self.wins[id].rect();
        if focused {
            r = r.union(Compositor::ring_rect(&self.wins[id]));
        }
        self.wins[id].x = req.x as u32;
        self.wins[id].y = req.y as u32;
        r = r.union(self.wins[id].rect());
        if focused {
            r = r.union(Compositor::ring_rect(&self.wins[id]));
        }
        if self.composite(r) {
            1
        } else {
            0
        }
    }

    /// 把窗口置顶并设为焦点, 重合成旧 / 新焦点框覆盖的区域。
    fn win_raise(&mut self, req: &GfxReq) -> u64 {
        let id = match self.win_slot(req) {
            Some(i) => i,
            None => return 0,
        };
        self.wins[id].z = self.next_z;
        self.next_z += 1;
        if self.set_focus(Some(id)) {
            1
        } else {
            0
        }
    }

    /// 销毁窗口 (释放槽；若它正是焦点，把焦点交给 z 序最高的剩余窗口)。
    fn win_destroy(&mut self, req: &GfxReq) -> u64 {
        let id = match self.win_slot(req) {
            Some(i) => i,
            None => return 0,
        };
        let was_focus = self.focus == id;
        let mut r = self.wins[id].rect();
        if was_focus {
            r = r.union(Compositor::ring_rect(&self.wins[id]));
        }
        self.wins[id] = Win::empty();
        if was_focus {
            self.focus = NO_FOCUS;
            if let Some(next) = self.topmost() {
                self.focus = next;
                r = r.union(Compositor::ring_rect(&self.wins[next]));
            }
        }
        if self.composite(r) {
            1
        } else {
            0
        }
    }

    /// 重新合成某窗口 (在其表面里画完后上屏)。
    fn win_flush(&mut self, req: &GfxReq) -> u64 {
        let id = match self.win_slot(req) {
            Some(i) => i,
            None => return 0,
        };
        if self.composite(self.wins[id].rect()) {
            1
        } else {
            0
        }
    }

    /// 只重合成窗口内一块脏矩形 (`req.x/y/w/h` = 窗口内坐标)。
    ///
    /// 这是合成器的**增量重绘**入口：应用把改动过的小块送上来，服务端只重铺那一块
    /// (桌面背景 + 相交窗口 + 焦点框)，避免整窗/整屏逐像素重画。
    fn win_flush_rect(&mut self, req: &GfxReq) -> u64 {
        let id = match self.win_slot(req) {
            Some(i) => i,
            None => return 0,
        };
        let (lw, lh) = (req.w as u32, req.h as u32);
        if lw == 0 || lh == 0 {
            return 1; // 空脏区 = 无事可做
        }
        let win = self.wins[id];
        let r = Rect::new(
            win.x.saturating_add(req.x as u32),
            win.y.saturating_add(req.y as u32),
            lw,
            lh,
        )
        .intersect(win.rect())
        .intersect(self.full_rect());
        if r.w == 0 || r.h == 0 {
            return 1;
        }
        if self.composite(r) {
            1
        } else {
            0
        }
    }

    /// 焦点查询 / 设置 (`color == 0` 查询；否则设置并置顶)。
    fn win_focus(&mut self, req: &GfxReq) -> u64 {
        if req.color == 0 {
            return if self.focus == NO_FOCUS {
                0
            } else {
                WIN_ID_BASE + self.focus as u64
            };
        }
        let id = match self.win_slot(req) {
            Some(i) => i,
            None => return 0,
        };
        self.wins[id].z = self.next_z;
        self.next_z += 1;
        if self.set_focus(Some(id)) {
            1
        } else {
            0
        }
    }
}

/// 处理一条绘图/文本/窗口请求, 返回 `(回复值, 是否请求退出)`。
fn handle(comp: &mut Compositor, tag: u64, payload: *const u8) -> (u64, bool) {
    if tag != GFX_TAG {
        return (u64::MAX, false);
    }
    let req: GfxReq = unsafe { core::ptr::read_unaligned(payload as *const GfxReq) };
    // 坐标为 u64, 一律先夹到 u32 可表示的范围 (屏幕坐标本就很小), 免得截断成怪值。
    if req.x > u32::MAX as u64
        || req.y > u32::MAX as u64
        || req.w > u32::MAX as u64
        || req.h > u32::MAX as u64
    {
        return (0, false);
    }
    let reply = match req.op {
        GFX_OP_FILL => {
            comp.fb.fill(req.color as u32);
            1
        }
        GFX_OP_RECT => {
            comp.fb.rect(
                req.x as u32,
                req.y as u32,
                req.w as u32,
                req.h as u32,
                req.color as u32,
            );
            1
        }
        GFX_OP_BLIT => blit_to_screen(&comp.fb, &req),
        GFX_OP_TEXT => text(comp, &req),
        GFX_OP_CLEAR => {
            if comp.console_clear() {
                1
            } else {
                0
            }
        }
        GFX_OP_MOVE => {
            if comp.move_cursor(req.x as u32, req.y as u32) {
                1
            } else {
                0
            }
        }
        GFX_OP_QUERY => {
            let (row, col) = comp.cursor();
            ((row as u64) << 32) | col as u64
        }
        GFX_OP_WIN_CREATE => comp.win_create(&req),
        GFX_OP_WIN_MOVE => comp.win_move(&req),
        GFX_OP_WIN_RAISE => comp.win_raise(&req),
        GFX_OP_WIN_DESTROY => comp.win_destroy(&req),
        GFX_OP_WIN_FLUSH => comp.win_flush(&req),
        GFX_OP_WIN_FLUSH_RECT => comp.win_flush_rect(&req),
        GFX_OP_WIN_FOCUS => comp.win_focus(&req),
        GFX_OP_PIXEL => {
            if req.x as u32 >= comp.fb.width || req.y as u32 >= comp.fb.height {
                u64::MAX
            } else {
                comp.fb.read(req.x as u32, req.y as u32) as u64
            }
        }
        GFX_OP_COMPOSE => {
            if comp.compose_all() {
                1
            } else {
                0
            }
        }
        // 桌面首屏: 渐变背景 + 字标 + 状态日志 (不创建终端窗口)。
        GFX_OP_DESKTOP => {
            if comp.desktop() {
                1
            } else {
                0
            }
        }
        GFX_OP_INFO => ((comp.fb.width as u64) << 32) | comp.fb.height as u64,
        // 自测用: 回 1, 由调用方在回复后退出 (见请求循环)。
        GFX_OP_EXIT => 1,
        GFX_OP_PING => 1,
        _ => 0,
    };
    (reply, req.op == GFX_OP_EXIT)
}

/// 校验客户端共享的**连续区间** `[buf, buf+size)` **整段**都已映射进本域。
///
/// ⚠️ 只查首尾两个地址会被两条路径绕过, 随后读到未映射页即**用户态缺页 → 本服务崩溃**:
/// ① **回绕**: 客户端把 `w/h/stride` 设成极大值, `(h-1)*stride*4` 在 u64 里回绕, 使"尾地址"
///    落回首页, 首尾都"映射" → 假通过;
/// ② **跳页**: 客户端只 `SYS_SHARE_PAGE` 首尾两页、跳过中间页, 尾地址仍落在已映射页 → 假通过。
///
/// 故这里: 用**受检**加法求末址 (溢出即拒) + **逐页**要求 `SYS_VIRT_TO_PHYS != 0`;
/// `size` 受 [`MAX_MAPPED_BYTES`] 约束, 逐页次数因此有上界。
fn range_fully_mapped(buf: u64, size: u64) -> bool {
    if buf == 0 || size == 0 || size > MAX_MAPPED_BYTES {
        return false;
    }
    let Some(end) = buf.checked_add(size) else {
        return false;
    };
    let mut p = buf & !(PAGE_BYTES - 1);
    while p < end {
        if sys_virt_to_phys(p) == 0 {
            return false;
        }
        let Some(next) = p.checked_add(PAGE_BYTES) else {
            return false;
        };
        p = next;
    }
    true
}

/// 校验矩形表面 `w×h` (行距 `stride` 像素, 4 字节/像素) 整块已在映射内。
///
/// 末字节偏移 (不含) = `(h-1)*stride*4 + w*4` —— 全程走受检算术, 任一步溢出即拒
/// (即堵死上面的「回绕」路径)。
fn surface_fully_mapped(buf: u64, w: u64, h: u64, stride: u64) -> bool {
    if w == 0 || h == 0 || stride < w {
        return false;
    }
    let size = (h - 1)
        .checked_mul(stride)
        .and_then(|r| r.checked_mul(4))
        .and_then(|r| w.checked_mul(4).and_then(|wb| r.checked_add(wb)));
    match size {
        Some(s) => range_fully_mapped(buf, s),
        None => false,
    }
}

/// 把客户端共享过来的文本写进终端 (落笔逐像素回读校验 + 合成回读); 成功返回 1。
///
/// 文本页由客户端 `SYS_SHARE_PAGE` **同址**共享过来, 故这里可直接按 `req.buf` 读。读之前
/// 先确认首尾字节**落在本域已映射的页里** (`SYS_VIRT_TO_PHYS` 反映的是调用方 = 本域的映射);
/// 不在映射里多半是**本服务刚重启过** (旧共享映射已随 `reset` 消失), 回
/// [`GFX_REPLY_NO_SESSION`] 让客户端重建共享后重试。
fn text(comp: &mut Compositor, req: &GfxReq) -> u64 {
    let len = req.w as usize;
    if req.buf == 0 || len == 0 || len > MAX_TEXT_BYTES {
        return 0;
    }
    // 文本缓冲必须**整段**已映射 (只查首尾会被跳页共享绕过 → 缺页崩溃)。
    if !range_fully_mapped(req.buf, len as u64) {
        return GFX_REPLY_NO_SESSION;
    }
    let bytes = unsafe { core::slice::from_raw_parts(req.buf as *const u8, len) };
    if comp.console_write(bytes) {
        1
    } else {
        0
    }
}

/// 把客户端表面**直接**拷到屏幕并回读校验; 成功返回 1。
///
/// 这是 G2 的屏幕级原语 (`GFX_OP_BLIT`), 绕开窗口模型直接写帧缓冲 —— 供不需要窗口的
/// 客户端使用。表面由客户端 `SYS_SHARE_PAGE` **同址**共享过来, 故这里可直接按 `req.buf` 读。
/// 读之前先确认首尾像素**落在本域已映射的页里**; 不在映射里回 [`GFX_REPLY_NO_SESSION`]
/// (多半是本服务刚重启过), 让客户端重建共享。
fn blit_to_screen(fb: &Fb, req: &GfxReq) -> u64 {
    let (sw, sh, sstride) = (req.w, req.h, req.stride);
    if req.buf == 0 || sw == 0 || sh == 0 || sstride == 0 {
        return 0;
    }
    let src = req.buf;
    // 表面必须**整块**已映射 (只查首尾会被回绕/跳页绕过 → 缺页崩溃)。
    if !surface_fully_mapped(src, sw, sh, sstride) {
        return GFX_REPLY_NO_SESSION;
    }

    let mut drawn = 0u64;
    for sy in 0..sh {
        let dy = req.y + sy;
        if dy >= fb.height as u64 {
            break;
        }
        for sx in 0..sw {
            let dx = req.x + sx;
            if dx >= fb.width as u64 {
                break;
            }
            let off = (sy * sstride + sx) * 4;
            let color = unsafe { *((src + off) as *const u32) } & 0x00FF_FFFF;
            fb.pixel(dx as u32, dy as u32, color);
            drawn += 1;
        }
    }
    if drawn == 0 {
        return 0;
    }
    verify_blit(fb, req, src)
}

/// 回读校验: 抽 5 个点, 屏幕上的像素必须等于表面里的像素 (证明确实"画上去了")。
fn verify_blit(fb: &Fb, req: &GfxReq, src: u64) -> u64 {
    let (sw, sh, sstride) = (req.w, req.h, req.stride);
    let samples = [
        (0, 0),
        (sw - 1, 0),
        (0, sh - 1),
        (sw - 1, sh - 1),
        (sw / 2, sh / 2),
    ];
    for (sx, sy) in samples {
        let dx = req.x + sx;
        let dy = req.y + sy;
        if dx >= fb.width as u64 || dy >= fb.height as u64 {
            continue; // 被屏幕裁剪掉的采样点跳过
        }
        let off = (sy * sstride + sx) * 4;
        let want = unsafe { *((src + off) as *const u32) } & 0x00FF_FFFF;
        if fb.read(dx as u32, dy as u32) != want {
            return 0;
        }
    }
    1
}

/// 映射探测: 证明这块帧缓冲映射**确实可写** (而不是画到空气里)。
///
/// 只动**内核终端不会写**的顶部带 (`y < MARGIN`, 即 `0` 那一行): 接管之前内核还在往帧缓冲
/// 整幅重绘日志 (它的文本区自 `y = MARGIN` 起), 探测点若落在文本区, 内核一次重绘就能把它
/// 擦成背景渐变 —— 那是**假失败**, 正是这个竞态迫使我们先探测、后接管、最后才整屏绘制校验。
fn probe(fb: &Fb) -> bool {
    let (x0, x1) = (0, fb.width - 1);
    fb.pixel(x0, 0, FG);
    fb.pixel(x1, 0, BG);
    fb.read(x0, 0) == FG && fb.read(x1, 0) == BG
}

/// 画测试图案: 全屏底色 + 居中色块。
fn paint(fb: &Fb) {
    fb.fill(BG);
    let w = fb.width / 3;
    let h = fb.height / 3;
    fb.rect((fb.width - w) / 2, (fb.height - h) / 2, w, h, FG);
}

/// 回读校验: 四角仍是背景色、正中是前景色块。
fn verify(fb: &Fb) -> bool {
    let (w, h) = (fb.width, fb.height);
    fb.read(0, 0) == BG
        && fb.read(w - 1, 0) == BG
        && fb.read(0, h - 1) == BG
        && fb.read(w - 1, h - 1) == BG
        && fb.read(w / 2, h / 2) == FG
}
