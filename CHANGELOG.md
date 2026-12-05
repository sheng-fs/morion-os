# 变更记录 · Changelog

本文件记录 MorionOS 面向用户的版本变更。版本串由内核
[`kernel/src/version.rs`](./kernel/src/version.rs) **单一维护**，shell 的 `uname` / `version`
命令经 `SYS_UNAME(51)` 读出。

格式参考 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)。

## [Unreleased] — 2026-12-05

### 性能

- **控制台输出合并重绘，真机多行输出明显提速**（`kernel/src/video/mod.rs`）：
  真机帧缓冲是未缓存 MMIO，一次整屏重绘要写约 120 万像素。此前历史区一满，
  **每输出一行都会整屏重绘**，且整段重绘都在关中断状态下进行 —— `ls` / `dmesg -a` /
  启动自测这类多行输出会按行数线性变慢，键盘与驱动中断也被连续推迟。
  现在按 16 ms 窗口合并突发输出：窗口内的多行只进历史，下一个窗口一次整屏刷新；
  交互式提示符（`SYS_CONSOLE_LINE_EDIT`）到来时强制刷新，保证命令输出不会少一截、
  提示符不会不出现。串口镜像与 `dmesg` 环形日志不受影响（每行仍完整保留）。

## [Unreleased] — 2026-11-30

### 新增

- **引导分区识别 + 启动分区只读**：引导器从启动卷的 UEFI Device Path 里取出
  `Media/HardDrive` 节点（`partition_start/size`），经 `BootInfo v6` 交给内核；
  内核新增 `SYS_BOOT_INFO(79)`，块服务开机读一次，把卷表里**与启动分区完全吻合**的
  卷标成 `[boot] [ro]`。写路径（NVMe / AHCI / USB、单笔与批写）在块服务层统一拒绝，
  分区表建/删/清也在启动盘上拒绝；读操作不受影响。其余 USB 卷保持正常可写。
- shell 新增 `boot` 命令显示启动分区区间；`mount` / `drives` 卷表追加 `[boot] [ro]`
  标记。`report` 跳过只读卷，不再尝试把日志写进启动分区。
- **fat32 的 FS-1 写自测在只读启动分区上自动跳过**：USB-only 启动时默认 FAT 卷就是
  启动分区，旧逻辑会让自测必然失败并触发 `init` 反复重启 `fat32_srv`。

## [Unreleased] — 2026-11-29

### 修复

- **`report` 不再把日志写进 Windows 的 EFI 分区**（`user/srv/src/shell.rs`）：
  真机的根 `/` 实际是 `nvme0n1p1`（Windows SYSTEM/EFI，450 MiB FAT32），旧版
  `report` 直接写 `/diag.log` 会污染引导分区。现在 `report` 只从卷表里挑
  **`nsid == 0`（USB/AHCI 后端，非 NVMe）** 的卷：优先 64 MiB FAT32 引导分区，
  其次 exFAT PERSIST，按默认路径挂到 `/usb<id>` 后写 `/usb<id>/diag.log`；
  找不到合适的卷就**拒绝写入**并提示用 `dmesg -a <path>`。
- **ROG 无线接收器**（`0xb05/0x1ace`，4 接口非 boot HID）暂不处理——按用户要求
  留到鼠标驱动阶段。
- **日志视口卡死 → “命令没输出、输入行消失”**（`kernel/src/video/mod.rs`）：
  - `handle_scancode` 的 E0 扩展前缀原先只在“非扩展”分支清除。一旦控制器/轮询与 IRQ
    抢字节丢掉配对的第二字节，`SCANCODE_EXT` 会永久卡住：之后所有按键都被当成扩展键、
    不再回到底部，用户看到的就是**输入行消失、命令输出全落进看不见的历史**。
    现在任何非翻页键都会消费前缀并强制 `scroll_to_bottom()`。
  - 编辑期日志到达时改为**只重画受影响的两行**（被日志覆盖的旧输入行 + 新的输入行），
    不再整屏重画，消除真机未缓存 MMIO 上日志频繁时的闪屏/“输入框闪烁”。
- **USB HID 全速端点 `cc=17`**（`xhci_srv.rs`）：新增“FS 指数间隔”重试。
  Linux 变更记录明确记载 NEC xHCI 对全速端点按 125µs 指数解释 Interval、要求 `≥3`，
  否则回 `0x11`(17)；真机两台键盘都是全速、`bInterval=1`，正好命中。
  换算 `field = 3 + ceil(log2(bInterval))`，作为独立重试项。

### 发现

- **1 TB U 盘（976 GB, exFAT）在 USB 层已识别**：
  `USB1 xhci OK, cap=2048000000 sector=0x-exfat`。它没进卷表的原因是
  `block_srv` 只接受**第一个** USB 存储后端（先被 thinkplus 占用）。
  下一步需要“多 USB 存储设备 / 多卷”支持，而不是枚举问题。

## [Unreleased] — 2026-11-28

**真机修复：IPC 回环刷屏、shell 输入行被日志冲掉、USB 键盘 cc=17、一次性诊断。**

### 修复

- **`print` 在调度器初始化前 panic**（`kernel/src/video/mod.rs`）：新增的“终端前端输出强制回底部”
  安全网原先无条件求值 `current_domain()`，而早期启动日志发生时调度器尚未初始化，
  真机/QEMU 都会 `KERNEL PANIC: scheduler not initialized`。改为先用
  `CONSOLE_USER != u64::MAX` 短路，绝不提前调用 `current_domain()`。
- **命令输出“消失”兜底 + Ctrl+L 恢复**（`kernel/src/video/mod.rs`、`libmorion/src/console.rs`）：
  - shell（终端前端）打印时若视口停在历史里，自动回到底部，保证命令输出永远可见；
  - `readline` 新增 **Ctrl+L**：清屏并原样重画提示符 + 已输入内容，屏幕状态异常时可一键恢复。
- **`kbdtest` 防护**（`shell.rs`）：最多打印 32 个按键（坏键不会刷爆屏幕）、每 2 s 一行心跳
  （区分“卡住”与“在等键”）、结束固定打印 `kbdtest: done, N key(s) seen`。
- **USB HID `cc=17` 多策略**（`xhci_srv.rs`）：在原有字段修正之外，
  1) 失败时把 `2..dci` 的中间端点上下文也填成合法上下文（真机 AMD xHCI 对
     `Context Entries=3` 但 DCI 2 全 0 的输入上下文回 `cc=17`）；
  2) 兼容两种顺序：`SET_CONFIGURATION → Configure Endpoint` 失败时，改为先配置端点再
     `SET_CONFIGURATION`；
  3) 全部失败时 dump 输入控制 / Slot / 端点上下文的原始 dword，下次真机日志可直接定位。

### 修复（首批）

- **`nvme: unexpected tag=0` 无限刷屏**（`block_srv.rs`、`ahci_srv.rs`、`xhci_srv.rs`、
  `net_srv.rs`、`netstack_srv.rs`、`r8169_srv.rs`、`intel_nic.rs`）：根因是服务对
  **未知 tag** 调 `sys_reply(0)`。若对端也是服务、又同样对未知 tag 回 0，就形成
  `0 → 0 → 0 …` 的无限 ping-pong；`block_srv` 的这行日志因此被反复触发，并把 shell
  输入行冲掉。现在所有服务的未知 tag 一律**丢弃、不回复**（`block_srv` 同一 tag 只
  告警一次，并打印 `from=`）。合法请求的失败回复不受影响。
- **shell 输入行整行消失 / 回车瞬间倾泻日志 / 提示符“反复跳舞”**
  （`kernel/src/video/mod.rs`）：先前的“延迟到回车再补显”会让输入框被冲掉并一次性
  倾泻；改成“把输入行提交进历史再重画”后，每来一行异步日志就多出一行提示符，真机上
  看着像输入框在跳舞。最终做法：日志到来时**直接覆盖当前提示符行**（先备份输入行、
  不写入历史），日志照常显示，再把输入行整体下移一行重画。提示符永不重复、输入行
  永不被冲掉、也不会积压日志。
- **提示符与异步日志竞争**（`user/libmorion/src/console.rs` + `shell.rs`）：新增
  `console::begin_line_edit()`，shell 在**打印提示符之前**进入行编辑态；`login:` /
  `Password:` 等口令提示同样接入，口令输入期间也不会被驱动日志冲掉。
- **USB HID `Configure Endpoint cc=17`（Parameter Error）**（`xhci_srv.rs`）：
  cc=17 表示「输入上下文里有非法成员」，不是环地址错。补上此前漏写的字段：
  - **Average TRB Length**（DWORD4 偏移 16 的 bits 15:0）= 1024（xHCI 规范对中断端点的
    建议值，EDK2 亦按 0x1000 填）；
  - **Max ESIT Payload**（DWORD4 的 bits 31:16）= `(MaxBurst+1) × MPS`；
  - **Max Burst Size**（DWORD1 bits 15:8）取 Endpoint Companion 的 `bMaxBurst`
    （SuperSpeed 设备必需；USB2 为 0）。
  注意 DWORD2/DWORD3 是 64 位 Dequeue Pointer，这两个字段在 **DWORD4（偏移 16）**。
  `USB HID keyboard ready` 一行补打 `spd=` / `mps=` / `burst=`，失败行补打
  `burst=` / `esit=`，便于真机核对是哪一项不合法。

### 新增

- **`diag` 一次性诊断**（`shell.rs`）：一条命令打印版本、卷表/挂载、网络、PCI，并按
  `xhci/kbd/hub/usb/nvme/block/mount/net` 分段过滤**开机以来**的日志。所有分段共用
  同一个日志快照，后一段不会把前一段自己的输出读进来。真机测试不必再逐条敲命令。
- **`kbdtest [秒数]`**（`shell.rs`）：轮询内核按键队列并回显原始字节（十六进制 +
  十进制 + 可打印字符）。PS/2 与外接 USB 键盘最终都进这条队列，所以只要能打印出
  字节就证明「驱动 → 内核键队列」是通的；一个字节都没有则问题在 HID 端点/报告解析。
- **`dmesg -t [N]`**（`shell.rs`）：只看最后 N 行（默认 30，上限 80），两遍扫描、
  不占大缓冲。排查“刚刚发生了什么”比 `dmesg -a` 快得多。
- **`diag` 扩充**：在版本/卷表/网络/PCI 之外再加 `df` 与 `dev.list`，仍是共用同一
  个日志快照，一条命令即可拍全测试现场。

## [Unreleased] — 2026-11-27

**真机回归修复：mount 卷表、dhcp 误报、IRQ1 伪中断、USB 键盘接口号、终端大字号。**

### 修复

- **`mount` 卷表全是 `unknown 0 sectors`**（`user/srv/src/shell.rs`）：`shell_mount`
  误用了 app 的 `RESULT_BUF`，而 shell 只把 `SHELL_RESULT_BUF` 共享给了 block_srv，
  卷描述符写进了一个 shell 看不到的页。改用 `SHELL_RESULT_BUF` 后，`mount` 能显示
  真实的卷号 / 文件系统 / 扇区数。
- **手动 `dhcp` 首包失败就误报 failed**（`netstack_srv.rs` + `shell.rs`）：USB 网卡
  链路刚 up 时 RNDIS 的 TX 端点可能还没就绪，第一包 DISCOVER 发不出去并不代表失败；
  `dhcp_tick` 每 500 ms 会继续重发。现在 `NETS_OP_DHCP_RENEW` 一律回「已受理」，
  shell 等待 2 s 后再打印 `net` 的最终租约，不再出现「命令说 failed、几秒后自己拿到
  地址」的矛盾日志。
- **IRQ1 伪中断 / 鼠标字节被键盘吃掉**（`kernel/src/arch/idt.rs` + `keyboard.rs`）：
  中断处理不再无条件读 0x60 —— 先查输出缓冲 OBF、再排除 AUX（鼠标）字节，且丢弃
  `0x00/0xFF`。此前每个 IRQ1 都把残留 0 当成 scancode 投递，导致 kbd 的「5 s 无键」
  诊断被反复重置成刷屏，鼠标包也可能被读走一半。
- **USB HID `SET_PROTOCOL` 发错接口**（`xhci_srv.rs`）：wIndex 以前恒为 0；复合设备
  （键盘 + 鼠标 + 多媒体键共用一个接收器）里接口 0 常常不是键盘，boot 协议没切过去，
  自然一个键都读不出。现在按实际 HID 接口号发送，并在 `USB HID keyboard ready`
  一行打印 `iface=` / `boot=`，便于真机核对。
- **xHCI 控制器命令环超时**（`xhci_srv.rs`）：新增 `cmd-timeout` 现场日志
  （USBCMD / USBSTS / CONFIG / CRCR / DCBAAP / ERDP / 两条环游标），并在**首次枚举**
  遇到 Enable Slot 超时时做一次硬恢复（HCRST → 重新编程 ERST/DCBAAP/CONFIG/CRCR →
  重启 → 重发 Enable Slot）。现场证据 `USBCMD=0x8 / USBSTS=0x1011 / CRCR=0` 说明控制器
  已进入 HCE、RS 被自动清零，只拨 RS 回不来。运行期热插拔不触发恢复，避免打断正在
  工作的手机共享/键盘。
- **PCI 设备从 D3hot 拉回 D0**（`kernel/src/arch/pci.rs` + `device.rs`）：真机
  ctrl#1/2 的 xHCI 被固件留在 D3hot —— CAP 寄存器能读，但 USBCMD.RS / CRCR 写进去
  读回仍是 0。设备授权时先遍历 PM 能力、把 PMCSR 的 PowerState 清 0（D0），再开
  Memory Space / Bus Master，并打印 `pci: device b:d.f powered D0 (was D3)`。
- **多实例 DMA 窗口重叠**（`kernel/src/device.rs`）：`DEVICE_MULTI_DMA_STRIDE` 还是
  旧的 24 页，而 xHCI 每个实例已经要 46 页 —— ctrl#1/2 的 DMA 映射会覆盖前一台控制器
  的 slot 页。步长改为 46 页，DMA 窗口从 `+0x65_0000` 移到 `+0x100_0000`（16 MiB），
  避开单实例设备窗口、NIC 表与 wifi/input 共享页。
- **xHCI 诊断再补两项**：初始化/恢复后立刻回读 CRCR（写丢时打印
  `CRCR write lost: want=… read=…`），并在控制器头打印 `rt=+0x… db=+0x…`，
  用于判断运行时寄存器是否落在 BAR 映射范围内。
- **PCI 枚举回退为全总线扫描 + xHCI BAR0 去重**：曾尝试"只沿 PCI-to-PCI 桥递归"，
  在 QEMU 回归通过，但真机上漏掉了两颗 NVMe（`block_srv` 回退 IDE、MFS 无法挂载、
  shell 卡在登录前）。已恢复原全总线扫描；幽灵 xHCI 的防护改由驱动侧
  **BAR0 去重**承担（`xhci: skip duplicate controller …`）。
- **PS/2 内置键盘完整初始化**（`kbd.rs`）：只发 `0xAE + 0xF4` 在真机上不够 ——
  ASUS 笔记本固件把配置字节的 **translation(bit6)** 关掉、或把**键盘时钟(bit4)** 禁止，
  于是收到 set 2 码却按 set 1 解码，或键盘根本不发字节。现在按 Linux `atkbd` 序列：
  `0xAD` → 读配置字节 → 开 IRQ1/translation、清时钟禁止 → `0x60` 写回 → `0xAE`
  → `0xF4` 等 ACK，并打印 `kbd: controller init cfg=0x… scan=on/no-ack`。
- **盘符**（`shell.rs`）：卷号 0..23 对应 `C:`..`Z:`。`mount`/`drives` 的卷表每行
  显示盘符；`mount C: [path]`、`umount C:`、`ls C:`、`cd C:` 都接受盘符。
  `mount C: /data` 之后 `C:` **跟随实际挂载点**（不再硬编码 `/usb0`），`umount`
  时清掉映射。原有十进制卷号继续可用。
- **Hub 下游诊断与 USB3 描述符**（`xhci_srv.rs`）：端口上电失败、`GET_PORT_STATUS`
  无回复、端口无连接都会各打一行；CCS 等待从 200 ms 放宽到 500 ms。Hub 描述符
  改为按 **12 字节**请求，并在读 class 描述符前先 **SET_CONFIGURATION** —— 真机
  USB3 Hub 在未配置时会对 hub 描述符直接 STALL（EP0 cc=6）；USB2 Hub 返回 9 字节
  短包仍可解析。HID `Configure Endpoint` 失败时打印完成码 / DCI / MPS / interval /
  slot / 环地址，并在成功后记录 `s.bulkin_dci`（否则传输入口会敲到 DCI 0）。
- **HID cc=17（Invalid TR Dequeue Pointer）**：槽位页会在不同设备间复用，
  旧 TRB 的 cycle/param 残留会让 xHC 拒绝新环。`Ring::new` 现在先把整条环清零；
  若仍报 cc=17，自动换 **Bulk OUT 环**（HID 用不到）重试一次并打印
  `kbd endpoint ring retried with bulkout ring - OK`。
- **kbd 空闲日志不再刷屏**（`kbd.rs`）：鼠标/伪中断也会让 `got` 变 true，
  以前会把诊断计时重置成每 5 s 一条；现在 5 s 只打一次、60 s 再打一次，
  之后静默。
- **服务自报「硬件不存在」协议**（`SYS_MARK_ABSENT=77` / `SYS_DOMAIN_ABSENT=78`）：
  文件服务在确认没有对应硬件/卷后调用 `sys_mark_absent()`；`init` 巡检到任务退出时
  先查该标记，命中就打印一次 `init: <name> (domain N) hardware/volume absent -
  service disabled` 并**不再重启**。ext2 / iso9660 已接入；mfs 在没有可用 MFS 卷时
  接入。fat32 / exfat 仍保留常驻慢轮询（U 盘热插拔需要），不会被这个协议停掉。
- **MFS / ext2 启动时序**：真机上 NVMe/AHCI/USB 卷枚举可能慢于服务启动。
  `mfs_srv` 先等块层列出卷（最多 5 s）并打印 `mfs: block volumes=…`、
  `claim vol=… sectors=… kind=…`；`ext2_srv` 找不到 ext2 卷时改为 idle，
  不再被 init 反复重启、触发 “rapid failures” 把启动日志刷满。
- **NVMe 日志带 PCI 位置**：`[OK] NVMe controller at b:d.f BAR0=…`，便于确认真机
  选中的是 Windows 盘还是 Morion 测试盘。
- **xHCI 两阶段初始化**（`xhci_srv.rs` + `DeviceGrant` 增加 `bus/dev/func`）：
  同一 PCI 设备上的多个 xHCI 功能（真机 USB4 路由器是 `08:00.1` 与 `08:00.4`）
  共享路由器状态，对其中一个做 HCRST 会把另一个打回 `CRCR=0 / RS=0`。以前逐台
  「复位 → 编程 → 启动」，后一台的复位会把前一台刚启动的控制器干掉——真机表现正是
  ctrl#1 启动日志正常、census 时却已停机并在 IOVA 0 报 AMD-Vi 页故障。现在先对所有
  控制器做 HCRST，再统一编程环/DCBAAP/CRCR 并启动；日志增加 `ctrl#N at b:d.f`。
- **终端字号放大**（`kernel/src/video/font.rs` + `mod.rs`）：8x16 字模按 2 倍渲染成
  16x32，1080p 下远看更清楚；光标同步加粗。小屏（如 QEMU 1024x768）放不下 25 行
  LOGO 时自动退化成一行字标，不再显示被裁掉一半的图案。

### 文档

- 新增 [docs/verification-backlog.md](docs/verification-backlog.md)：按「真机通过 /
  仅 QEMU / 未测 / 阻塞 / 未实现」记录尚未验证的项，包含 1 TB 盘、USB 键盘、网络
  拔插、三变体终屏等清单与测试记录模板。

## [Unreleased] — 2026-11-23

**图形构建不再弹出 shell 文本窗口：移除 shell 输出镜像。**

### 变更

- **删除 shell 屏幕镜像**（`user/srv/src/shell.rs`、`user/libmorion/src/syscall.rs`）：
  移除 `screen_mirror_on()` 与 `sink()` 里的 `gfx::print` 分支 —— shell 的输出只走内核
  终端 + COM1，不再写进 `gfx_srv` 的屏幕控制台。图形构建跑完启动自测后，屏幕上只保留
  测试/合成器画面，不会再弹出一块覆盖图形的 shell 窗口；终端留待桌面阶段以独立窗口接回。
  `clear` 命令同步只清内核终端，不再清图形屏幕。NOGUI / SAFE 变体本来就用内核文字控制台，
  行为不变。
- **NOGUI 变体跳过图形自测**（`user/srv/src/app.rs`）：`gfx_srv` 在无图形构建里不接管
  帧缓冲也不应答请求，GS-1 / GT-1 / GS-2 / GS-3 既没有屏幕可验、首条 `SYS_CALL` 还会
  一直等不到回复。现在 NOGUI 下直接打印 `app: NOGUI build - gfx self-tests skipped` 并
  跳过，其余自测照常跑。
- **图形构建收尾渲染桌面首屏**（`user/srv/src/gfx_srv.rs` + `user/libmorion/src/gfx.rs` + `user/srv/src/app.rs`）：
  控制台窗口默认不参与合成，启动横幅只写进后备表面；客户端写入文本/清屏时才临时显示
  （GT-1 需要）。新增 `GFX_OP_DESKTOP(19)`：跑完 GS-3 后渲染渐变背景 + 居中 `MorionOS`
  字标 + 版本号 + 左下角图形状态日志（framebuffer / compositor / console hidden /
  self-test 结果），屏幕上不再残留终端窗口，也不会只剩一块纯色背景。
- **修复「第一条命令正常、第二条卡死」**（`user/srv/src/common.rs` + 各服务 `idle`）：
  Morion 的 IPC 是同步的（`SYS_CALL` 阻塞到对方回复），而多个服务在「没有设备/网卡」时
  只是 `sleep` 不收消息 —— 客户端因此永久阻塞。现在统一为 `idle_serving()`：服务保持
  存活并**对每个请求回 0**（不可用），上层立刻拿到失败并打印提示（对应 Linux 的
  `ENETDOWN` / QNX 的 `ESRCH` 语义）。涉及 netstack / net / e1000e / e1000 / r8169 /
  xhci / ahci / virtio-blk / hda / httpd。
- **网络协议栈在开机无网卡时不再退出**（`user/srv/src/netstack_srv.rs`）：原先首张网卡
  取不到 MAC 就 `idle` 退出，之后手机 USB 共享插上时没人处理 `NET_LINK_UP`。现在只把
  该链路标为 down 并继续运行，热插拔通知到达即拉起 DHCP（QEMU 实测：开机后 `device_add
  usb-net` → `netstack: nic0 link up (usb-tether OK)`）。
- **新增手动挂载与手动网络配置命令**（`shell.rs` / `mount_srv.rs` / `libmorion`）：
  - `mount` 列出挂载表与卷表（id / 文件系统 / 扇区数）；`mount <vol> [path]` 手动把卷挂到
    指定路径（省略 path 沿用 `/usb<卷号>`）；`umount <path>` 卸载。
  - `dhcp [nic]`（别名 `dhcp renew`）手动重发 DHCP DISCOVER；`ip dhcp <nic>` 从静态切回 DHCP；
    `ip <nic> <addr>/<prefix> [gw <gw>] [dns <dns>]` 配置静态 IPv4（顺带 ARP 学网关）。
  - 协议面：`MountVolReq` 增加可选前缀（新增 `mount_vol_at` / `VFS_MOUNTS_TAG`）；netstack 新增
    `NETS_OP_DHCP_RENEW / SET_IP / SET_DHCP`。内核给 shell 补 `MapInto(block)` 以便读回卷表。
  - `net` 在无租约时显示 `ipv4=no-lease gw=none`。
- **USB 网络共享拔插后能重新获取 DHCP**（`user/srv/src/common.rs` + `xhci_srv.rs` +
  `netstack_srv.rs`）：新增 `NET_LINK_DOWN_TAG`，驱动在网卡设备被移除时通知协议栈；
  协议栈把链路置 down、清地址与 DHCP 状态。真人真机上手机反复切换 USB 模式时，旧实现
  会一直认为链路 up，新的 UP 通知被"已经 up"忽略，最终停在 `ipv4=0.0.0.0` + `no route`。
  同时 `net` 命令在无租约时显示 `ipv4=no-lease gw=none`，不再打印容易误解的 `0.0.0.0`。
- **手机自带的存储接口不再当 U 盘探测**（`user/srv/src/xhci_srv.rs`）：部分手机同时暴露
  Mass Storage 接口（老"U 盘模式"/手机助手驱动盘），对它跑 SCSI INQUIRY 必然失败并引起
  重枚举。现在已知手机厂商 VID（Huawei/Google/Xiaomi/OPPO/vivo/Sony/Samsung/Apple/OnePlus）
  的 class-08 接口直接归 `other`，只保留地址、不探存储。
- **收紧 USB 设备分类，避免把手机网络共享当成 U 盘**（`user/srv/src/xhci_srv.rs`）：
  以前"存在 Bulk 端点对"就判 storage —— RNDIS/厂商自定义类的网络接口也有 Bulk 对，于是
  手机共享被误判成存储、去跑 SCSI INQUIRY 必然失败并触发重枚举。现在 (a) 只有接口
  class=0x08 (Mass Storage) 才收集 SCSI Bulk 对、才判 storage；(b) 补认华为/微软 RNDIS
  的 0xFF/0x42/0x01 封装（连同其通知端点）；(c) 有 CDC/RNDIS 接口时始终优先判 net。
- **exFAT 卷认领改为热插拔等待**（`user/srv/src/exfat_srv.rs`）：真机 USB 枚举时间不固定
  （手机共享反复重枚举时更慢），固定 10 s / 60 s 超时都可能错过。现在服务一直等到出现
  exFAT 卷为止，等待期间用非阻塞收包应答请求（一律回失败，客户端不会卡住）；卷出现即挂载，
  无需重启。仍保留"绝不回退到约定卷 5"的修正。
- **修复真机 U 盘 exFAT 分区挂不上**（`user/srv/src/exfat_srv.rs`）：真机上 xHCI 枚举比
  服务启动晚，`vol_claim_wait` 只等 10 s，超时后回退到"约定卷 5"——那其实是别的文件系统，
  于是打印 `mount FAILED vol=5 stage=2`。现在 (a) 等待上限提到 60 s（本服务在后台等卷，
  不影响 init 与 shell）；(b) 找不到 exFAT 卷时**不再回退到 5**，只打印
  `exfat: no exFAT volume present - idling` 并保持存活、请求回失败。
- **修复真机上 `exfat_srv` 挂载失败引发的无限重启**（`user/srv/src/exfat_srv.rs` +
  `user/srv/src/init.rs`）：真机 USB 启动时 `exfat: mount FAILED vol=5 stage=2`，服务直接
  `return` 退出 → init 立刻重启，循环六十多次，把控制台刷满、shell 输入被冲掉。现在挂载
  失败改为**保持存活**（对后续请求回失败），不再退出；init 另加一道**累计重启预算**
  （`MAX_TOTAL_FAILS = 20`，不清零），兜住"每次活过 2 s 仍在同一处失败"的慢循环。
- **修复变体缓存导致的交叉污染**（`Makefile`）：变体标志文件原先放在各自 `OUT_DIR`
  里，从 SAFE 切回普通构建时普通目录的标志没变，会复用上次 SAFE 产出的内核
  （实测普通 ISO 的 `uname` 报 `0.4.0-safe`）。标志改存 `build/.variant-active`
  （所有变体共用），切变体即触发内核/引导器/服务重建。

## [Unreleased] — 2026-11-22

**真机输入/网络稳定性：USB 热插拔不再复位风暴；PS/2 键盘补发扫描使能。**

### 修复

- **xhci 热插拔改为「保住设备」而非反复复位/禁用 slot**（`user/srv/src/xhci_srv.rs`）：
  已寻址但无法投入使用的设备（`result=other` / `*-fail`）**保留 slot、不再复位、不禁用**；
  只有设备真的断开（拔线 / 手机切换 USB 模式）才释放该 slot 并重新枚举。此前的
  「禁用 slot」会让设备掉线重枚举 —— 真机上这一下让 Android 判定 USB 不稳而自动关掉
  USB 网络共享，并形成复位风暴把键盘输入饿死。真机直通（华为 `12d1:108a` RNDIS）
  验证：识别为 `net`、DHCP 拿到地址、设备重枚举后自动接回。
- **PS/2 键盘补发 `0xF4`（Enable Scanning）**（`user/srv/src/kbd.rs`）：`0xAE` 只使能了
  控制器接口，部分笔记本 UEFI 会把键盘设备留在「扫描禁用」态，导致 OBF 恒为 0、IRQ 与
  轮询都拿不到字节（实机表现：按什么键都没反应、`kbd: no key in 60s`）。现在初始化即发
  `0xF4`，并在 60 s 无键时自动重发一次（不重刷也能自恢复）。Linux `atkbd` 同此做法。

## [Unreleased] — 2026-11-18

**身份模型落地：Principal + Grant（MFS9），彻底移除 uid/gid。**

### 新增

- **内核主体模型**：`Domain.principals: [u64; 4]` + `SYS_PRINCIPAL_INFO/BIND/OF(70–72)`；
  新增 `Capability::Identity`（init 绑定、mfs 只读查询、shell 过渡登录代理）。
- **MorionFS MFS9**：节点元数据 `+0` 改存属主权利位、`+32` 改存 `owner_principal: u64`；
  新增卷级 **GRANT_TABLE**（`MFGT` 块链，24 B 条目，COW + 随快照回滚，GC 视为可达根）。
- **显式授权接口**：`grant(path, principal, rights)` / `revoke(path, principal)` /
  `grants(path)`；shell 命令 `grant` / `revoke` / `grants` / `whoami` / `id`。
- **`mfs.migrate [vol]`**：把 MFS8 卷就地迁移到 MFS9（uid/gid → 主体、rwx → 权利位、
  group/other 位 → role grant）；旧卷挂载失败时 mfs_srv 进入只服务迁移的降级循环。

### 变更

- **移除 `chmod` / `chown`**：shell 不再提供；`Stat` / `DirEntry` 的 `uid/gid` 改为
  `owner: u64` + `rights: u32`；`ls -l` / `stat` 显示主体与权利。
- **`SYS_CRED(67)` 退役**：`su` / `login` 改用 `SYS_PRINCIPAL_BIND`；sysinfo 改用
  `SYS_PRINCIPAL_INFO`。
- **MFS8 卷拒绝挂载**（不再自动重格），需显式 `mfs.migrate` 或 `mkfs.mfs`。

### 安全修复（对抗性探针 SEC-1..10 驱动）

- **卷级管理操作越权**：`SNAP/SNAPLIST/SNAPRESTORE/MIGRATE/GC/FSCK/SYNC/MKFS/
  SETPRIMARY/STAT` 原先只按 tag 分发，任何能向 mfs_srv 发消息的域（含低权运行期域）
  都能调用。现在统一要求**当前卷根目录 `ADMIN`**，且未绑定域在卷切换前即被拒；
  MFS8 迁移降级循环用「已绑定且非 guest」粗筛。
- **新建卷根目录对 guest 授权过宽**：由 `MFS_R_ALL` 收紧为 `TRAVERSE|READ`。此前
  guest 凭根目录 `ADMIN` 可删除任意根级条目、调用卷级管理操作（与迁移后的授权不一致）。
- **app 自测启动竞态**：先等 `init` 完成主体绑定再跑权限/卷级用例，避免以 guest 身份
  误判文件系统故障。

### 清理（身份残渣与文档一致性）

- 删除内核 `Cred` 表、`SYS_CRED` 处理臂和用户态包装；内核不再保存 uid/gid。
- `Identity` 拆成只读 `Identity`（`SYS_PRINCIPAL_OF`）与写 `IdentityBind`
  （`SYS_PRINCIPAL_BIND`）；`mfs_srv` / `mount_srv` / `fat32_srv` 只持只读能力。
- `mount_srv` / `fat32_srv` 的写与挂载门禁由 `uid 0` 改为「已绑定且非 guest」主体判定。
- shell 账户库改为 `name:principal:home`，删除 uid/gid 字段、`uid 0` 免密/特权路径
  与未知 uid 兼容；启动会话是命名主体 `system:init`，默认账户为 `admin` / `user`。
- `SYSTEM_ROOT` → `SYSTEM_VOLUME`；MFS8 迁移映射 `uid N` → `compat:N`，无 `uid 0` 特例。
- 修复账户库创建：`fs_write_file` 不再把 tmpfs 不支持的 `TRUNCATE` 当硬错误，
  `/etc/passwd` / `/etc/shadow` 现在能在启动时生成；`su user` / `logout` 已实测通过。
- 引导早期主体回退：`mount_srv` / `fat32_srv` 在全 0 主体集时只放行静态引导域，
  避免 shell 在 `init` 绑定前挂 `/etc` 被误拒。
- 文档现状同步：shell-reference、app-dev-guide、commands、architecture、README、
  roadmap 的历史标注；design-permissions / plan-fs-streams 明确标记为历史。

### 并行收口 Wave 1（设备管理器 / 包管理 / CI）

- **驱动 manifest/ABI**：`libdevmodel` 新增 `DriverManifest` / `DRIVER_ABI_VERSION=1`
  与 `DeviceEvent` / `DeviceEventQueue`（固定容量、溢出保留最新事件）。
- **设备管理器 1B**：新增引导域 28 `devmgr_srv`（`BOOT_DOMAINS` 28→29）；
  `SYS_DEVICE_ENUM(73)` + `Capability::DeviceAdmin`（kind 10，仅域 28）；
  40 B `DeviceRec`（owner/BDF/VID:PID/class/BAR/DMA/MSI-X）；IPC `DLST/DINF/DPIN`；
  shell `dev.list` / `dev.info`。本轮**只读注册表**，claim/热插拔/持久化留 1C/1D。
- **包管理 v1 激活**：`pkg activate` 把当前代际的 `bin/*` 链接到 `/mfs/apps`；
  `install/remove/switch/rollback` 后自动激活；shell 启动时静默激活；`run` 查找顺序
  增加 `/mfs/apps`；`pkg selftest` 增加激活断言。
- **CI 矩阵**：新增 `scripts/ci-matrix.sh`（`--build-only` / `--full` / `--only`；
  default/nogui/safe/install 变体；日志在 `build/ci-matrix/`，失败非零退出）。
- **文档**：README / roadmap-driver / dev-reference / shell-reference / app-dev-guide /
  dev-workflow 同步 1B/3A/4A 现状。

### 并行收口 Wave 2（DMA 池 / syscall fuzz）

- **1C 通用 DMA 池**：新增 `kernel/src/memory/dma.rs`、`SYS_DMA_ALLOC(74)` /
  `SYS_DMA_FREE(75)`、`Capability::Dma`（kind 11，当前只授 app）；物理连续、零初始化、
  单次 ≤256 KiB、每域 ≤1 MiB、全系统 ≤64 个活动分配；固定 16 MiB VA 窗口；
  `domain::destroy/reset` 自动回收。app 自测 `DMA1 alloc/write/read/free OK`。
- **4B syscall fuzz**：hello 新增固定种子 xorshift64 fuzz 模式；`scripts/fuzz-syscall.sh`
  在 QEMU 里注入 `/tmp/fuzz.go` 开关并等待 `FUZZ OK calls=2000`，扫描 PANIC/缺页/FAILED；
  未分配号与只读查询类边界参数，黑名单排除破坏性调用。
- **文档**：dev-reference（syscall 74/75、#116）、roadmap-driver（D2c）、README、
  dev-workflow 同步。

### 并行收口 Wave 3（设备 claim / 热插拔事件 / ABI 门禁）

- **设备 claim（1D-1）**：devmgr 增加 `DCLM/DRLS/DSTA` 与固定 claim 表；只有
  `DeviceRec.owner_domain` 能认领/释放，启动时按内核授权域自动 `kernel-grant` 认领；
  shell 增加 `dev.status/claim/release`，`dev.list` 追加 `claim=<域>`。
- **热插拔事件**：`DSCN` 手动重扫 + 16 条 `added` 事件队列，`DEVT` FIFO 消费；
  明确只发 `added`（内核设备表没有撤销路径，`removed` 待设备撤销/复位）。
- **init manifest 门禁**：`DRIVER_MANIFESTS` 覆盖 kbd/net/e1000e/e1000/wifi/devmgr；
  启动与每次重启前做 `DRIVER_ABI_VERSION` 准入，不匹配拒绝重启并打印
  `init: driver <id> abi mismatch`。
- **文档**：shell-reference / roadmap-driver D1c / dev-reference #117 / README / CHANGELOG。

### 输入事件服务骨架（IN-1，为 GUI 输入铺路）

- **新增引导域 29 `input_srv`**（`BOOT_DOMAINS` 29→30）：输入从「内核 64 字节键队列」
  演进到**事件 + 焦点路由**模型 —— `InputEvent{kind,code,mods}` 4 字节事件环（64 条，
  满时挤最老）、修饰键位图（Shift/Ctrl/Alt）、焦点域（默认 8 = shell）。
- **IPC 契约**：`INPUT_REQ_TAG` + `STATUS / SET_FOCUS / POLL / INJECT`；POLL 把事件
  拷进调用方共享页并清空环；INJECT 供驱动把扫描码翻译成事件后灌入。
- **接线**：shell 启动时 `set_focus` 并打印 `input_srv: focus wired`；shell/app/gfx
  获 SendTo/MapInto 授权（gfx 备将来窗口焦点路由）；libmorion 新增 `morion::input`
  客户端（共享页基址 `0xA1_0000`，按域派生）。
- **边界**：驱动仍走现有内核键队列（两条路并行、可回退）；init 暂不监督本服务
  （DRIVER_MANIFESTS 不含）；事件翻译驱动接线是下一步。

### 修复：真机 USB 设备「重枚举风暴」拖死输入 / 手机 USB 共享自动关闭

- **现象**：真机插上手机（MTP/充电等类描述符不是存储/HID/网络）后，串口/屏幕上无限刷
  `xhci: hotplug ... connect → addressed → result=other → removed`，整机像卡住、键盘打字
  没反应（`kbd: no key in 60s`）；手机端刚打开的 **USB 网络共享**过一会儿自己关掉。
- **根因**：① 不支持设备每轮都被 `reset_port` + **禁用 slot**；xHCI 的 Disable Slot 会让
  设备掉线重枚举 —— 真机上这一下让 Android 判定 USB 不稳而关掉 USB 网络共享，重枚举又
  占满 xhci 把键盘输入饿死；② 设备每断一次就把 `port_fail` 清零，指数退避永远停在
  400 个周期 —— 风暴停不下来。
- **修复**：
  - 「已寻址但用不了」的设备（`result=other` 或 `result=*-fail`）**原样保留 slot**：
    **不禁用 slot、不释放分组、不再复位**。主机把它留在「已寻址」状态后就不再碰它，
    设备因此不会掉线，Android 也不会因为 USB 反复复位而关掉共享。
  - 只有设备**真的断开**（ccs=0，真拔线 / 手机切换 USB 模式）时才禁用该 slot、释放分组；
    下一次 ccs=1 按新设备/新 USB 模式**重新枚举**——于是手机切到 RNDIS 共享模式能被识别。
  - 移除「拔出即清零 `port_fail`」：退避恢复为真正的 400→6400 周期指数增长。
  - 保留/释放各打一行带 `class/vid/pid` 的日志（解决「出问题却什么都没有」）。
  - 同类设备已存在（如第二块 U 盘）不再误判成 `other`，统一走保留路径。
- **验证（QEMU 运行期 QMP 热插）**：
  - `device_add usb-ccid` → 一次 `result=storage-fail … -> held (addressed, untouched until unplug)`，
    随后 **零新增 hotplug 行**（不再复位/重枚举）；期间 `echo heldok` 正常回显；
    `device_del` → `held device released (unplugged)`，重插只再枚举一次。
  - `device_add usb-net`（RNDIS）→ `result=net` + `xhci: net rndis …` +
    `netstack: nic1 link up (usb-tether OK)` + DHCP —— 证明「手机切到共享模式」能被识别并拉起。

### USB 接口层 v2（Hub 热插拔 / 连接器清点）

- **slot 池扩容**：每控制器 2 组 → 6 组 slot 页，DMA 授权 24 → 44 页；
  新增 `SlotAlloc` 按位分配，拔出设备的组可回收复用。
- **Hub 常驻 + 热插拔**：Hub slot 不再扫完即丢；运行期每 20 轮轮询下游
  `GET_PORT_STATUS`，下游存储/键盘接入与拔出实时生效；根端口拔出会作废整棵子树。
  同一 Hub 可同时带存储 + 键盘；嵌套 Hub 仍只扫一层（`nested-hub-ignored`）。
- **连接器清点**：解析 xHCI Supported Protocol（xECP id=2，兼容规范编码与
  QEMU 的反向编码），把根端口标成 USB2/USB3；`census`/`hotplug` 行增加 `proto=`，
  `USB REPORT` 增加 `usb2=` / `usb3=`。
- **Type-C 边界**：xHCI 只提供 Type-C 连接器的 USB 数据面（USB2/USB3 根端口）。
  CC 极性、Power/Data Role、PD 合约与 Alt Mode 需要 UCSI/PD 控制器/EC；当前没有
  ACPI AML / I2C / EC 栈，QEMU 也无 Type-C 模型，本轮**不伪造 PD 能力**。
- **修复真机 Hub 抖动拖死输入**：Hub 下游端口改为「连续两次确认才动作」的防抖；
  同一端口连续 6 次变化后静默 200 轮（约 20 秒）不再枚举/打日志；根端口连续 8 次
  变化同样静默；只有 PRC 的复位事件不再打印。此前一个接触不良的 Hub 口会让
  `xhci_srv` 陷入重枚举风暴，netstack 卡在向 xhci 的调用上，shell 的 `net` 永远不返回。
- **USB 网络共享（手机 tethering）**：`xhci_srv` 内实现 CDC-ECM 与 RNDIS，
  按配置描述符选 `bConfigurationValue`（QEMU RNDIS 为 2），RNDIS 响应兼容
  `GET_ENCAPSULATED_RESPONSE` 与 notify 中断两条路径；内核 NIC 表新增
  `NIC_KIND_USB`（域 19）。网卡配置完成后由驱动**单向通知** netstack
  (`NET_LINK_UP_TAG`) 拉起 DHCP，协议栈不再周期性同步调用驱动探活。
  QEMU 验证：`xhci: net rndis mac=52:54:0:12:34:57`、`NET-DHCP bound nic=3`、
  `netstack: nic3 up (usb-tether OK)`。

### 修复：真机执行 `net` 后键盘全部失效（驱动域栈溢出）

- **根因**：`xhci_srv` 在真机热插拔枚举时把 8 页（32 KiB）用户栈压穿守护页。
  守护页由分页器补不了，任务陷入「缺页 → 补不上 → 重试」的永久循环，整个 xhci
  驱动域静默消失；netstack 的下一次 `NET_OP_INFO` 调用永远等不到回复，shell 阻塞在
  同步 IPC 上。内核键队列仍在收键（方向键走 `SYS_CONSOLE_SCROLL` 直接翻屏，所以
  「上下键好使」），但 shell 已不再读键 —— 回车 / Ctrl+C 自然全无反应。
- **用户栈 8 页 → 32 页**（128 KiB）：多控制器状态数组 + 枚举/描述符解析 +
  2 KiB 网络帧缓冲的调用链不再压穿守护页。
- **栈溢出不再自我循环**：`#PF` 处理器识别守护页地址后**终止该任务**并打印
  `user stack overflow: domain=...`，由监督者重启或让客户端拿到失败返回；
  分页器对同一域的重复失败只报一次，避免刷屏把 shell 输出挤掉。
- **netstack 去掉阻塞式探活**：USB 链路改由驱动 `NET_LINK_UP_TAG` 通知；
  `link_call` 识别「通知被内核当成回复」的竞态并重发，MAC 不再被通知 tag 覆盖。
- **根端口枚举失败指数退避**：400 → 6400 个轮询周期，设备不拔不再重试；
  冷却期内不更新基线、不打日志（真机照片里 `ccs=1 → result=other → ccs=0` 的风暴消失）。
- **PS/2 键盘显式使能**：`kbd_srv` 启动时发 `0xAE`，修复固件/OVMF 把 i8042
  键盘口关掉时「按什么键都没反应」。
- **USB 键盘的 Ctrl 修饰键**：`xhci_srv` 的 HID 解码此前只读 Shift，Ctrl 被静默丢弃
  —— 在 USB 键盘上 **Ctrl+C 从来产生不了 `0x03`**。现在 Ctrl（左右）与 Ctrl+A..F
  一起映射为行编辑控制字节，与 PS/2 路径一致。
- **Ctrl+C 可以中止卡住的同步 IPC**：新增 `SYS_CALL_CANCELABLE(76)`，shell 域的所有
  调用改走它。等待回复期间按 Ctrl+C，内核立刻把调用按失败返回；服务迟到的回复记入
  「欠账表」，下次调用同一目标前丢弃，请求/回复不会错位。
- **按键队列满不再吞新键**：内核键队列（64 字节）满时由「丢新键」改为「挤掉最老的键」，
  回车 / Ctrl+C 永远能进队列；取消时同时清空队列，卡住期间乱按的字符不会串进下一行
  命令。此前等待期间队列被塞满会把 Ctrl+C 静默丢弃，取消机制形同虚设。
- **构建指纹**：shell 启动打印 `interactive cancel enabled (Ctrl+C aborts a stuck command)`
  —— 真机上验证「刷的是不是带取消的新镜像」就看这一行。
- 验证（QEMU，临时让 netstack 的 NETINFO 卡 20 s）：`net` 阻塞后**先灌 70 个乱键撑爆队列**，
  再按 Ctrl+C —— 立即打印 `net: no link (netstack unavailable?)` → 干净提示符，
  随后 `echo ok` 正常。
- **验证**（QEMU `qemu-xhci` + 14 次热插拔 `usb-audio`）：风暴期间执行
  `net` 立即返回 `nic0 ... / nic1 ...`，随后 `echo during` / `echo after` 均正常；
  日志 0 条 `pager: map_anon FAILED`。`usb-net` 端到端仍为
  `NET-DHCP bound nic=1`、`netstack: nic1 up (usb-tether OK), mac=0x573412005452`。

### 验证

- `make fmt` / `make clippy` 全绿；内核单测 73 passed；libdevmodel 10 passed。
- USB 回归（QEMU `qemu-xhci` + `usb-hub` + `usb-kbd`）：
  `xhci: ctrl#0 usb2 ports=5..8` / `usb3 ports=1..4`，
  `USB REPORT: ctrls=1 ports=8 usb2=4 usb3=4 connected=3 storage=1 hid=1 hub=1 errors=0`，
  Hub 下游键盘 `census ... route=0x1 via=hub root=6 ... result=hid`；全量 `SELFTEST DONE`、0 FAILED。
- 全量 QEMU 回归 `REGRESS_EXIT=0`，`DMA1 alloc/write/read/free OK`，
  `cap-audit: domains=29 caps=129 violations=0`。
- `bash scripts/fuzz-syscall.sh`：`FUZZ OK calls=2000 seed=0x9e3779b97f4a7c15`，无故障行。
- `bash scripts/ci-matrix.sh --build-only`：default / nogui / safe / install 四变体 PASS。
- QEMU 全量回归 `REGRESS_EXIT=0`：FS-13 改为 grant/revoke + GC 持久性；
  FS-34..37 改为 principal 语义（无 grant → `EPERM`、授权可读、非属主授权/撤销 → `EPERM`、
  `ENOENT` 可区分）；SEC-1..10 先测出 `1110011011`（SEC-4/5/8 被突破），加固后
  `1111111111`；`devmgr: enumerated 7 device(s)`。
- **提示**：`make iso` 不构建 `hello.mex`，跑回归前需 `make hello`。

## [Unreleased] — 2026-11-15

**AMD-Vi、通用驱动三件套与原地重启/控制台安全加固。**

### 新增

- **AMD-Vi（AMD 平台 DMA 隔离）**：解析 ACPI IVRS，建 32 B Device Table 与每设备
  4 级 I/O 页表，只映射已授权的 BAR/DMA 范围；使能命令缓冲/事件日志并在授权后失效；
  无 IVRS 或初始化失败时完全回退；DMAR 与 IVRS 同时存在时 VT-d 优先。
- **通用驱动模型 `libdevmodel`**：`Driver` 契约 + `AudioOps`/`InputOps`/`WlanOps` +
  可覆盖注册表，厂商专有驱动可按优先级替换通用实现。
- **通用 HDA 音频**（`hda_srv`，域 27）：CORB/RIRB、通用 codec 发现、BDL 播放，
  26 款 codec / 19 款控制器芯片表。
- **通用输入**：PS/2 鼠标（3/4 字节包 + `GET_ID`）与 I2C-HID 触摸板协议/厂商表，
  并入 `kbd`。
- **通用 WLAN 抽象**：station 状态机、固件契约、24 款芯片 PCI ID 表 + 厂商注册槽。

### 修复

- **原地重启跨域提权**：`SYS_SPAWN_ELF_AT` / `SYS_SPAWN_ELF_MODULE` 仅允许监督者
  `init` 或目标域的分页器调用，阻止持 `Spawn` 的 `shell`/`app` 借壳继承服务能力。
- **控制台/日志门禁**：`SYS_CLEAR` / `SYS_CONSOLE_*` 仅对键盘输入域、终端前端与
  屏幕接管方开放；`SYS_LOG_*` 仅 `Spawn` 持有者可读。

### 验证

- `make check` / clippy 全过；内核单测 72 passed；QEMU 全量回归（`scripts/fs-regress.sh`）。
- **真机待验证**：AMD-Vi、HDA/输入/WLAN 通用驱动、r8169 真机网卡。

## [Unreleased] — 2026-11-09

**USB/exFAT 写入持久化与签名诊断修复。**

### 修复

- **shell 写缓冲**：分配/共享 `SHELL_WRITE_BUF`，`dmesg` 写文件改走它。之前误用
  app 的 `WRITE_BUF`，exFAT 收到全 0 数据（目录项正常、文件内容为空）。
- **exFAT NameHash**：按 UTF-16 低/高字节分两次 rotate + add，对齐 Linux/内核/
  exfatprogs；之前整个 u16 一次累加，宿主会判目录项损坏、看到空分区。
- **exFAT / FAT32**：每个请求处理完也 `block_wb_flush`，避免最后一批写滞留。
- **xHCI**：`WRITE(10)` 成功后发 `SYNCHRONIZE CACHE(10)`，把 U 盘内部缓存刷到闪存。
- **签名诊断**：扇区 0 分类为 `test/gpt/mbr/exfat/fat32/ntfs/none`；真机日志打印
  `sector0=gpt` / `sig=gpt` 和 `write self-test skipped`，不再误报 `sig=BAD`。

### 验证

- 真机 `dmesg usb/usb.log` 后接回 Linux：`PERSIST/usb.log` 存在、13587 字节，
  `head`/`tail` 可读。
- QEMU（AHCI + qemu-xhci + usb-storage exFAT）：`fsck.exfat` 为
  `clean. directories 1, files 1`，宿主可读到 `log.txt`。

## [Unreleased] — 2026-11-08

**真机 USB 3.2 10Gbps 存储 + 持久化分区打通。**

### 新增 / 修复

- **xHCI SuperSpeed 链路**：控制器启动后等待 RxDetect → Polling → U0；已连接未使能的
  USB3 端口用 `WPR`（Warm Reset）重新训练，USB2 端口退回 `PR`。
- **UAS 盘 BOT 兼容**：只解析 `bAlternateSetting = 0` 的端点，修复 UAS 盘把
  alt1 的 EP3/EP4 误当 Bulk 对、导致 `INQUIRY` 超时。
- **exFAT 迟挂载**：`exfat_srv` 改用 `vol_claim_wait`，等 USB/AHCI 卷出现再认领；
  修复真机根 FAT32 挂上、`/usb` 永不出现。
- **持久化数据分区**：新增 `make SAFE=1 usbimg-persist`，在 ESP 后追加 512MiB exFAT
  `PERSIST`，启动后挂到 `/usb`。

### 验证

- 真机 thinkplus 256GB：`port 4 spd=5`、BOT alt0（EP1 OUT / EP2 IN）、INQUIRY
  `SMI USB DISK`、`READ CAPACITY = 500118192` 扇区。
- `USB1 xhci OK` → `block: usb volume attached` → `fat32: volume vol=2` →
  `exfat-dbg: clusters=16320`；`ls /` 可见 `EFI`，`ls /usb` 可打开，
  `touch /usb/ok.txt` 与 `dmesg /usb/usb.log` 均报告成功。

### 已知问题

- PERSIST 写入跨关机/拔盘不持久（guest 报成功，宿主看到空分区）；下一步补
  exFAT flush、BOT `SYNCHRONIZE CACHE(10)` 与关机 sync。
- 单设备/控制器、Hub 下游未扫描、仅 BOT、无 MSI-X。

详见 [docs/milestone-usb-storage.md](docs/milestone-usb-storage.md)。

## [Unreleased] — 2026-11-04

**真机收尾：启动盘限制 / 多 xHCI + USB HID / ACPI 关机 / 诊断。**

### 新增

- **启动盘限制**：引导器从启动卷的 Device Path 取 PCI `device/function`，`BootInfo` 升到 **v5**；
  `SAFE` 变体内核只暴露「启动盘这条链上的块控制器」（class `0x01`），USB 控制器永不裁剪 ——
  真机上不会误碰内建 NVMe/SATA 上的其它磁盘。
- **多 xHCI 控制器 + USB HID 键盘**：内核按 class `0C:03:30` 最多授权 4 台控制器
  （`device::grant_slot` + 多实例窗口），`xhci_srv` 逐台探测；新增 USB HID boot keyboard
  支持（配置 Interrupt IN 端点、解析 8 字节报告、把新按键注入内核键队列）。
- **关机 / 重启**：shell 新增 `poweroff`（含 `halt` / `shutdown` 别名）与 `reboot`，对应
  `SYS_POWEROFF(61)` / `SYS_REBOOT(62)`。ACPI S5 从 FADT 取 `PM1a/PM1b_CNT_BLK`、从 DSDT
  `_S5` 取 `SLP_TYP`；`reboot` 走 i8042 → `0xCF9` → 三重故障三级兜底。
- **稳定性 / 诊断**：`init` 对每个被监督域做连续失败预算（4 次后 `giving up`）；`kbd` 打印
  `waiting for scancodes` / `first scancode received`；`dmesg` 支持 `-d ms` / `-a` / `-g pat`
  与行边界 `Ctrl+C` 中止（`SYS_KEY_TRY_READ(63)`）；PS/2（i8042）缺失时明确告警。

### 验证

- QEMU 双 `qemu-xhci`：USB 存储 `USB1 … sig=ok`、USB 键盘 `USB HID keyboard ready` 并可驱动 shell；
- SAFE + USB 镜像启动：`boot disk pci = 3:0` → `boot-disk restriction … (6 devices; USB controllers always kept)`；
- `poweroff`：`ACPI S5 via PM1a=0x604` 后 QEMU 立即退出（exit 0）；
- `scripts/fs-regress.sh`：`FAILED/PANIC = 0`；`make clippy` 全绿。

## [Unreleased] — 2026-10-02

**文件系统四条并行流 + 驱动 D4 / 安装盘变体 V3 的收口**（承接 `0.4.0-nogui`；版本串仍是 `0.4.0`）。
记账口径：未发版的改动先记在本 `[Unreleased]` 段，发版时再归档为版本段。

### 新增

- **真机存储驱动（D4）**：新增 `ahci_srv`（域 18，SATA/AHCI **只读**）—— 用通用设备授权驱动一台新类型设备，
  内核只加 `pci::find_ahci`（class `01:06:01` → BAR5 = ABAR）与一行 `device::grant`；第一版**全轮询**、
  不申请中断（本仓库只有 MSI-X 一条中断通路，AHCI 常态用 INTx/MSI），`IDENTIFY DEVICE` + LBA48
  `READ DMA EXT` 读扇区 0 校验签名（`AHCI1 ahci OK, … sig=ok`，只读由宿主 `sha256sum` 取证）。
- **安装盘变体（V3）**：`make INSTALL=1 iso` —— release 串带 `-install`（可与 `-nogui` 组合），产物落
  `build/install/`；该变体下 `mkfs.mfs` 对**非空白卷**的护栏默认放开（装机天生要覆盖旧文件系统），
  日常镜像一字不放宽（`--force` 仍是唯一出口）。
- **MFS 健壮性收口（文件系统流 01）**：magic 判定改**三态** —— 空白卷才自动格式化；**MFS 系但修订 ≠ 本构建
  MFS8 → 拒绝挂载 + 打印盘上/期望 magic 与处置建议，且一个字节都不写盘**（宿主 `sha256` 起机前后一致）；
  新增 `mfs.fsck [--repair]`（可达性只从当前目录树走、默认只报不修）与 `mfs.sync`（幂等落盘 + 回复 gen）；
  自测 FS-30/31/32，另加 `scripts/fsck-leak.sh` 的 `--repair` 泄漏回收用例。
- **块层只读缓存 + 顺序预读（文件系统流 02）**：`block_srv` 内 128 行 × 4 KiB 缓存（键 `(卷号, lba)`），
  写穿透 + 整卷失效，四个文件服务**零改动**（纯透明加速）；命中率 ≈80%、NVMe 命令 28672 → 16384、
  全量回归 **324 s → 258 s**。
- **权限与多用户设计稿（文件系统流 04）**：新增 [docs/design-permissions.md](docs/design-permissions.md)
  （uid/gid 放 MFS 元数据 `+32` 保留区、不升 magic、`MFS_E*` 错误码、能力在前权限在后）。
- **权限与多用户实现（04b）**：按设计稿在 `mfs_srv` 内落地 uid/gid + rwx 强制 —— `Cred{uid,gid}` 由
  发起域静态映射（引导期服务域 = `0:0`，运行期新建域 = `1000:1000`）、元数据 `+32 uid / +34 gid` 不改布局、
  `mfs_check_access` + 全部检查点（含新增 `CHOWN`）、`open` 权限快照进 fd；`MFS_E*` 错误码在客户端归一化回
  `u64::MAX`（原始码经 `mfs_last_errno()`）；新增 shell `chown <uid>:<gid>` 与 `ls -l`/`stat` 的 uid/gid；
  `exec::spawn_elf` 给运行期程序授最小文件系统能力面（`SendTo` mount/MFS + `MapInto` MFS）；FS-34..37
  用运行期新建域（uid 1000）端到端验证低权拒绝路径。
- **MFS 目录项索引缓存（02b）**：`mfs_srv` 内按 `(卷号, 目录 ino)` 把目录条目解析进内存表
  （`name -> (块, 块内偏移)`），首次查找一次性遍历、之后纯内存比对 —— 免去每次 `mfs_dir_lookup`
  的多跳 `block_srv` IPC；8 目录槽 × 8 KiB arena、满则 clock 淘汰、装不下回退线性扫描（绝不误判
  "不存在"）；失效钩子覆盖 `mfs_itab_set` / `mfs_itab_reload`（挂载与快照回滚）/ `mfs_gc` / `mfs_format`。
  回归 before 274 s → after 259 s（单次，≈5.5%），`mfs-didx` 命中率 ≈82%。
- **AHCI 盘接进块服务卷层（03b）**：`ahci_srv` 自测后 `BLOCK_OP_ATTACH` 通知 `block_srv`，把 SATA 盘登记成
  `backend=ahci` 的卷；`block_srv` 分配一页传输暂存页同址共享给 ahci，读/写按 8 扇区切分经 IPC 转发
  （`WRITE DMA EXT` + `FLUSH CACHE EXT`），上层文件系统对 AHCI/NVMe 无感；挂载时读扇区 0 校验签名
  （`block: ahci volume attached … sig=ok`）+ 写回读自测（`AHCI2 … rw=ok`）。内核只加 `block ↔ ahci` 三条
  能力授权。分区表重扫后 AHCI 卷仍保留。
- **USB 存储驱动（03c）**：新增 `xhci_srv`（域 19，xHCI/USB 存储**读写**）—— 用同一套通用设备授权驱动**又一台**
  类型迥异的控制器（xHCI），内核只加 `pci::find_xhci`（class `0C:03:30` → BAR0）与一行 `device::grant`，
  另补 `block ↔ xhci` 三条能力授权；第一版**全轮询、不申请中断**（本仓库只有 MSI-X，xHCI 常态用 INTx/MSI）。
  全链路：控制器复位 → 端口复位 → `Enable Slot` → `Address Device` → 取设备/配置描述符 →
  `SET_CONFIGURATION` → `Configure Endpoint`（两条 Bulk）→ **BOT（Bulk-Only Transport）+ SCSI 透明命令集**
  （`INQUIRY` / `READ CAPACITY(10)` / `READ(10)` / `WRITE(10)` / `REQUEST SENSE`，含 UNIT ATTENTION 重试）。
  自测后 `BLOCK_OP_ATTACH` 挂进 `block_srv` 卷层（`backend=usb`，区别于 `backend=ahci` 的 USB 暂存页），
  读/写按 8 扇区经 IPC 转发；端到端 `USB1 … sig=ok` + `block: usb volume attached … sig=ok` +
  `USB2 … rw=ok`，分区表重扫后 USB 卷仍保留，`IOMMU=1` 复跑亦通过。首版排掉三坑：输入上下文位偏移
  （Slot 端口号在 DWORD1 bits 23:16、EP 字段全在 DWORD1）、interrupter 的 `ERSTBA=0x10`/`ERDP=0x18`、
  以及把物理地址 `data_pa` 当虚拟地址用。
- **服务重启重共享 + 引导期能力审计（②）**：两处收口。① `SYS_SHARE_PAGE(7)` 改**幂等 + 异帧重映射** ——
  目标域该地址已映射**同一帧**直接成功（不重复计引用）；已映射**别的**帧（客户端重启后重新共享）先
  `unmap` + 递减引用计数（归零才释放）再映射新帧。此前直接 `map_user_page` 会撞 `PageAlreadyMapped`
  panic，使被监督服务无法重启（缩减磁盘集复现：ext2_srv 挂载失败 → 重启 → 内核 panic；修后同一场景
  反复重启 81 次零 panic）。② 新增 `SYS_CAP_AUDIT(54)`（持 `Capability::Spawn` 的域只读枚举目标域能力槽：
  高 8 位 = 种类 + 1、低 56 位 = 参数，`0` = 空槽、`u64::MAX` = 表尾）+ `init` 监督者引导期按**最小权限
  策略**核对引导授权（`Spawn`/`Mmio`/`Fb`/`IoPort` 持有者白名单 + 正向必需项），启动日志
  `cap-audit: domains=20 caps=91 violations=0` + `cap-audit: OK`；回归新增判据 `cap-audit: OK`。
- **ISO9660 只读文件服务（03c 续 / P11a）**：新增 `iso9660_srv`（域 20，只读 CD/安装介质）——
  把 `.iso` 当**裸块设备**（QEMU 里作 `nvme-ns`）接进卷层，与"CD 硬件 (ATAPI)"解耦；新增
  `VOL_KIND_ISO` 与卷探测（读第 16 个 ISO 逻辑扇区 = 512 字节 LBA 64 校验 `"CD001"`），
  PVD→根目录/目录记录解析（`;N` 剥离、大小写不敏感、跳过 `.`/`..`）→ 按 extent 读文件；
  实现 `OPEN/RDIR/READ/CLOSE/STAT`（写类拒绝），挂 `/cdrom`。测试用 `morion-os.iso` 只读副本接成
  nvme-ns nsid=8，端到端 `ISO1 iso9660 OK, volid=MORION_OS, root_entries=3, read=ok`（读根下
  `EFIBOOT.IMG` 校验 FAT 引导签名）；回归新增判据 `ISO1 … read=ok`。`BOOT_DOMAINS` 20 → 21。
  安装器（P11b，整块裸拷 `efiboot.img` 到目标盘）见 [docs/design-iso9660-installer.md](docs/design-iso9660-installer.md)，未做。
- **块层批量提交 / 等完成（02b-2）**：量化发现耗时主因是**每条 NVMe 命令的完成等待**（16384 条命令
  摊到 258 s ≈ 15.7 ms/条，不是每请求一跳 IPC），故改为「一次下发 K 条命令再统一等完成」。三层：
  ① `block_srv` 的 `nvme_batch_rw` —— 一条 I/O 队列排 k 条 SQE、只敲一次门铃、统一等完成（中断优先、
  回退轮询）；② `common.rs` 新增 `BLOCK_OP_BATCH_READ/WRITE` + `BatchEnt` + `block_batch()`（每子请求
  ≤ 8 扇区 = 一页，非 NVMe 后端自动退回逐块）；③ `mfs_srv` 写回攒批 —— COW 内容块（`mfs_commit`）与
  位图/头块/超级块（`mfs_write_blk`）共用 16 页**写暂存窗**，满窗或 `mfs_bmp_flush` 末尾才一次批写，
  `mfs_read_blk` 命中暂存块先落盘（写后读一致），GC/fsck/换卷/裸读超级块前强制落盘。全量回归
  **258 s → 133 s（-48%）**，NVMe 命令数不变、中断等待 16385 → 6159（`mfs-wb` 平均 9 条一批）。
  另加通用可选写背缓存并把 `fat32_srv`/`exfat_srv` 接上（实测这两服务写的块极少，收益仅数秒）。
- **块层完成路径改轮询 + 时钟 tick 100→500 Hz（02b-2 续）**：继续量化 —— ① 只读缓存 128 → 240 行
  （淘汰 2036 → 1522、未命中 2875 → 2632）但耗时**不变**（118 s），可见**读缓存不是瓶颈**；② NVMe
  完成**默认改轮询**（`NVME_POLL_FIRST`，MSI-X 仍照常写表 + 逐向量注册，中断路径代码与 `irq_cmds`/`irqs`
  证据保留），A/B 同代码：100 Hz 下 118 s vs 中断 133 s；③ `arch/pit::TARGET_FREQ` **100 → 500 Hz** ——
  根因确认是**调度 / IPC 唤醒被时钟 tick 量化**（100 Hz 时一次「阻塞→唤醒」最坏等 10 ms，那轮 QEMU 进程
  CPU 仅 ~9%、91% 在等 tick），同一份代码全量回归 **118 s → 33 s（3.6×）**、逐条命令墙钟 7.2 → 1.4 ms
  （`cmds` 不变 16384）。1000 Hz 更快（→ 23 s）但 ~18% 概率触发内核潜藏竞态（能力负例测试偶发「域 1
  零能力却调通 echo」→ 门禁失败），故停在 500 Hz（**连续 16 次全绿**）；修好该竞态后可再上 1000 Hz。
- **内核调度 1000 Hz + 启动握手修复**：把 `arch::pit::TARGET_FREQ` 由 500 提到 **1000 Hz**（tick 1 ms）。
  1000 Hz 下会以 ~18% 概率让能力负例「意外通过」，本轮定位到根因是**测试时序**（`sender` 委派
  `SendTo(3)` 与 `receiver` 的「启动时零能力」负例赛跑）而**不是内核 bug** —— 修法是 sender/receiver
  **显式握手**（`RECV_HANDSHAKE_TAG/ACK`，顺序由同步而非时间片决定；回 ACK 时 receiver 仍零能力，
  `reply` 走内核记录的回复目标、不需 `SendTo`，故「零能力启动」前提不变）。全量回归 **33 s → 23 s**
  （较 02b-2 前 258 s 约 11×），**连续 5 次全绿**。
- **`net_srv` 最小 IPv4 栈（N3b）**：纯 `net_srv` 内、不加服务 / 不改公共文件 —— IPv4 头构造·解析
  （RFC 1071 校验和 + 拒分片）、ICMP echo（发 request 收 reply + 收 request 回 reply）、UDP 构造·发送
  （slirp 对未监听端口回 ICMP 端口不可达作副证据）；IP 帧走独立 TX 页串行复用，网关 MAC 从 ARP 应答取。
  端到端 `NET2 ipv4/icmp OK, …`；TCP / DHCP / 多网卡 / 分片重组未做。
- **`net_srv` DHCP 客户端（N3c）**：纯 `net_srv` 内（不加服务 / 不改公共文件）—— 以太广播 + IPv4
  (`0.0.0.0`→`255.255.255.255`) + UDP `68→67` 上跑 `DHCPDISCOVER` → `DHCPOFFER` → `DHCPREQUEST`
  （option 50 请求 IP + 54 服务端标识）→ `DHCPACK`，解析 `yiaddr` 与掩码 / 路由器 / DNS；报文补齐到
  BOOTP 最小 300 字节、`flags` 置广播位；DHCP 与随后的 ARP 串行复用同一 TX 页。取到租约后把写死的
  `10.0.2.15`/`10.0.2.2` 换成运行期值（失败回落）。端到端
  `NET3 dhcp OK, ip=10.0.2.15 mask=255.255.255.0 gw=10.0.2.2 dns=10.0.2.3`；`NET1`/`NET2` 不变。
  不做：租约续约 / 过期、静态地址、多网卡、DHCPv6。
- **`net_srv` 最小 TCP + ARP 缓存老化（N4）**：仍只在 `net_srv.rs` 内（不加服务 / 不改公共文件）——
  TCP 头构造/解析（校验和含 12 字节伪首部）+ 三次握手（SYN/SYN-ACK/ACK）+ 单段 PSH/ACK；自证用
  **确定性**路线（合成 SYN-ACK → 解析断言字段/序号/校验和 → 握手 ACK → 数据段 → 篡改载荷确认校验和
  拦截），并另发真实 SYN 到 `10.0.2.2:12345` 取链路副证据（slirp 回 RST）。ARP 缓存老化：网关 MAC
  进 TTL 30s 缓存、过期重发广播 ARP。端到端
  `NET4 tcp OK, handshake+data selftest OK, peer refused(RST)` + `net: arp cache aging OK, hits=3 ttl_ms=30000`；
  `NET1`/`NET2`/`NET3` 不变。不做：重传 / 拥塞控制 / 窗口管理 / 连接状态机 / TCP 选项。
- **ext2 只读 → 有限写**：`ext2_srv`（域 12）新增 `CREAT` / `WRITE`（直接块 + 一级间接）/ `UNLINK` ——
  块与 inode 位图按组分配/释放、目录项插入（复用空槽 / 切分尾项 / 目录块满则追加）、同步超级块 `s_free_*`
  与块组描述符 `bg_free_*`；`app.rs` 把 `WRITE_BUF` 也共享给 ext2 域。实测 `build/ext2.img` 不含
  metadata_csum（`mke2fs -t ext2`）故不做校验和；只维护**主**超级块/主 GDT，不建 htree、不支持二级/三级间接写入。
  FS7 由「创建必须被拒」改为**写往返自证**（creat → write → read 断言内容 → unlink → 再 open 必失败；自清理使
  free counts 复原、可反复跑）：`app: FS7 ext2 write round-trip OK (creat/write/read/unlink)`。
- **图形 G5：surface 合成 / 多窗口**：`gfx_srv` 内新增 `Compositor`（窗口表 `MAX_WINDOWS=4`，**槽 0 = 文本控制台窗口**），
  窗口 = 几何 + z 序 + 一块**同址共享**表面；合成 = 桌面底色 + 按 z 序 blit（与目标矩形取交 → 屏幕边界 + 窗口
  边界双向裁剪），文本终端渲染进控制台窗口的**后备表面**后由合成器上屏 —— 控制台重绘不再擦掉客户端窗口，
  `GFX_OP_TEXT/CLEAR/MOVE/QUERY` 对外语义不变（shell 镜像自证照旧）。客户端新增 `morion::gfx::Window`
  （建窗/移动/置顶/销毁）与多表面槽（`SURFACE_SLOTS=3`）；协议新增 `GFX_OP_WIN_CREATE/MOVE/RAISE/DESTROY/FLUSH`、
  `GFX_OP_PIXEL`、`GFX_OP_COMPOSE`、`GFX_OP_INFO`。自测 GS-3（两个重叠窗口：z 序 / 裁剪 / `raise` 翻转 /
  窗口外=桌面底色，全部靠**服务端回读帧缓冲**断言）：`app: GS3 window compositor OK (z-order + clipping verified on framebuffer)`。
  **坑（关键）**：窗口 id 最初直接用槽号，**槽 2 的 id 撞上 `GFX_REPLY_NO_SESSION(2)`** → 客户端误判「会话失效」、
  对已映射页重发 `SYS_SHARE_PAGE` → 内核 `map_user_page` 撞 `PageAlreadyMapped` panic；改用独立 id 命名空间
  `WIN_ID_BASE(0x100) + 槽号`（避开小整数回复码）后修复。
- **MFS 元数据读批量化评估（02b-3，结论：不实现）**：量化后 GC 遍历读 = 0、可批的「扇形展开」读仅
  234 / 16384 条命令（<1% 收益），其余是数据依赖的串行链（下一块号依赖上一块读回）；故不做批量化，
  计数插桩已回滚，行为零变化。
- **开发工作流文档**：新增 [docs/dev-workflow.md](docs/dev-workflow.md) —— 环境陷阱 / 回归门禁 / 已知坑清单 /
  加一个用户态服务的 9 处接线 / 并行协作三铁律；原先散落在本地临时交接文件里的这部分内容沉淀入库。

### 文档

- `docs/dev-reference.md` §9 阶段进度表补齐 **74–87 行**（D4 / V3 / FS 流 01 / FS 流 02 / 收口补测 / 04b / 02b / 03b / 02b-2 / 02b-2 续 / N3b / 1000 Hz / N3c / N4）；§3 地址表与模块 API 同步（只读缓存 240 行、PIT 1000 Hz、`NVME_POLL_FIRST`）。
- `docs/roadmap-fs.md` 新增「02b-2 续 —— 完成路径改轮询 + 时钟 tick 100→500 Hz」与「02b-3 评估（结论：不实现）」；`docs/roadmap-driver.md` 新增 N3b / N3c / N4 小节并把 hrtimer 注同步到 1000 Hz；`README.md` 状态与勾选同步。
- `docs/dev-reference.md` §9 阶段进度表补齐 **88–89 行**（ext2 有限写 / 图形 G5）；§3 地址表新增「图形表面 / 控制台后备」布局。`docs/roadmap-fs.md` 的 ext2 段标注「已补有限写」；`docs/roadmap-gfx.md` 的 G5 标记完成（含窗口 id 命名空间那个坑）；`docs/roadmap-driver.md` 新增 **03c xHCI/USB 存储（设计，未实现）** 小节；`README.md` 状态与勾选同步。

## [0.4.0-nogui] — 2026-10-01

**驱动 + 性能飞地路线**的首个收口版本；对外发布**无图形**变体（tag `v0.4.0-nogui`）。

### 新增

- **版本串（V1）**：新系统调用 `SYS_UNAME(51)` 报告系统名 / release / 构建号（构建号 = 构建时 git 短哈希，
  由 `Makefile` 注入 `MORION_BUILD`）；shell 新增 `uname` 与 `version` 命令；版本常量单一来源。
- **无图形变体（V2）**：`make NOGUI=1 ...` 注入编译期变体开关 —— release 串带 `-nogui`，shell **不开屏幕
  镜像**（输入/回显走串口），产物落在 `build/nogui/`；其余服务与全量回归口径不变。
- **I/O 端口能力（D0）**：`Capability::IoPort(base, len)`，给既有 `SYS_PORT_*` 加门禁（此前无门禁）。
- **用户态驱动底座（D1 / D2 / D3）**：通用设备授权 `device.rs`（`DeviceGrant` = BAR + 连续 DMA 块 + MSI-X
  参数，内核**无设备专属代码**）；`libdevice` 公共库（`grant`/`mmio`/`msix`/`virtio`）；两个真实驱动
  `net_srv`（virtio-net，域 16）与 `virtio_blk_srv`（virtio-blk，域 17）。
- **网络（N0–N3）**：`net_srv` 走 virtio-modern bring-up + MSI-X 中断收帧 + ARP 端到端自测（`NET1`）。
- **IOMMU / VT-d（E1a / E1b / E1c）**：ACPI DMAR 探测（RSDP → XSDT/RSDT → DRHD）；建根表/上下文表 + 恒等二级
  页表并打开 `GCMD.TE`，每个枚举到的 PCI 功能点都显式建立 `translated + 恒等` 上下文项；**E1c** 把目标设备
  （NVMe）的 DMA 权限收成**显式窗口 `[0, 3 GiB)`**（窗口外不建叶项），设备发起的窗口外 DMA 被 IOMMU 拒绝，
  并由空闲任务读 `FSTS` / `FRCD` 打印取证 —— 其余设备仍是 4 GiB 恒等，行为零变化。
- **运行期设备授权（D1b）**：新增 `SYS_DEVICE_INFO(52)` / `SYS_DEVICE_GRANT(53)` —— 域可在运行期查询本域
  设备并申请 `DeviceGrant`，含 `Mmio` 能力门禁；NVMe / `net_srv` / `virtio_blk_srv` 经统一入口
  `libdevice` 的 `DeviceGrant::load()` 取授权，行为零变化。

### 变更

- 内核终端在 `gfx_srv` 接管帧缓冲后只保留 COM1 输出（headless 回归不受影响）。
- `OUT_DIR` 默认值改为随变体切换（`build` / `build/nogui`）。

### 已知限制

- 无图形变体**仍加载** `gfx_srv`（引导器服务表与 init 监督均为固定 18 项）；本变体只关闭 shell 的
  屏幕镜像这条用户可见图形路径。真正的"不启 `gfx_srv`"留待后续重构。
- 飞地管理器（E2 / E3）**尚未实现**。

[0.4.0-nogui]: https://github.com/sheng-fs/morion-os/releases/tag/v0.4.0-nogui
