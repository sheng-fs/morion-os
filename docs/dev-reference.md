# Morion OS 开发速查手册

> 用途：集中记录各模块的 API、常量、配置与文件位置，作为后续开发/复盘的快速索引。
> 本文档与代码同步维护；若某处签名/常量发生变化，请同步更新本文件。

## 1. 项目结构

| 路径 | 说明 |
| --- | --- |
| `boot/` | UEFI 引导器 (crate: `morion-boot`)，加载内核 ELF 并跳转 |
| `kernel/` | 微内核 (crate: `morion-kernel`)，`x86_64-unknown-none` |
| `user/srv/` | 用户态系统服务 (crate: `morion-srv`)：28 个服务各一个 `[[bin]]` → 各一份**独立 ELF**，内核引导期逐个载入各自固定域 (E2b)。含监督者 `init` (E3c)、图形服务 `gfx_srv` (G1) 与设备驱动服务 `net_srv` (N0–N3) / `virtio_blk_srv` (D3) / `ahci_srv` (D4/03b, SATA/AHCI 读写) / `xhci_srv` (03c, USB/xHCI 存储读写) / `iso9660_srv` (03c 续, ISO9660 只读文件服务, 挂 `/cdrom`) / `netstack_srv` (N6, 用户态 TCP/IP 协议栈 + socket 服务 + 端口能力门禁) / `e1000e_srv` (N9, 第二台真网卡 Intel 82574L) / `e1000_srv` (DRV-B, 第三台网卡 Intel 82540EM, 与 e1000e 共用 `intel_nic` 核心) / `httpd_srv` (N8.2, 客户机内建 HTTP 服务, 监听 `:80`) / `wifi_srv` (W1, 无线 station 服务 + 无线抽象层, 关联后暴露为普通以太链路) / `r8169_srv` (真机 Realtek RTL8168 有线网卡) / `hda_srv` (通用 Intel/AMD HDA 音频, 域 27) |
| `user/libmorion/` | 用户态运行库 (crate: `morion`)：syscall / 打印 / libvfs / 入口样板 |
| `user/libdevice/` | 用户态**设备驱动公共库** (crate: `libdevice`，D2/D2b)：通用设备授权描述 (`grant`) / MMIO 原语 (`mmio`) / MSI-X 表项 (`msix`) / virtio-modern 传输层与 vring (`virtio`) —— `block_srv` / `net_srv` / `virtio_blk_srv` / `ahci_srv` / `xhci_srv` 共用；只放"与我是服务还是飞地应用无关"的东西 |
| `user/libdevmodel/` | 通用驱动模型 (crate: `libdevmodel`，零依赖)：设备归一化描述 (`device`) / `Driver` 契约 (`driver`) / 音频·输入·无线能力接口 `AudioOps`·`InputOps`·`WlanOps` (`ops`) / 可覆盖注册表 `Registry::register_override` (`registry`) —— 通用驱动与厂商专有驱动的共同底座 |
| `user/drivers/` | 三个**可被厂商驱动覆盖**的通用驱动：`hda`（通用 Intel/AMD HDA 控制器 + codec 发现 + PCM + 芯片表）/ `input`（PS/2 鼠标 + I2C-HID 触摸板 + 厂商表）/ `wlan`（station 状态机 + 固件契约 + 24 款芯片表） |
| `user/hello/` | 可执行文件加载的演示程序 (独立 ELF，运行时经 `SYS_SPAWN_ELF` 载入) |
| `kernel_test/` | 早期引导测试用的小内核 (已弃用，保留) |
| `docs/architecture.md` | 技术架构文档 |
| `docs/dev-reference.md` | 本速查手册 |
| `resources/system/` | 全局系统资源 (图标/Logo) |
| `Makefile` | 构建入口 |

## 2. 启动流程

```
UEFI 固件
  → boot/src/main.rs (efi_main)
      读取 loader.conf / entries，选中 Morion 内核
      加载 kernel ELF 到 0x100000
      ExitBootServices()，保留 UEFI 内存图 + GOP 帧缓冲
      写入 BootInfo @ 0x7000
      跳转到内核入口 (_start)
  → kernel/src/main.rs (_start)
      bootinfo::get() 校验 BootInfo
      依次初始化 video / gdt / idt / 内存 / 中断 / syscall / 调度器
      scheduler::run() 切到第一个任务
```

## 3. 关键地址与常量

### 引导 / BootInfo（[kernel/src/bootinfo.rs](../../kernel/src/bootinfo.rs)）

| 名称 | 值 | 说明 |
| --- | --- | --- |
| `BOOT_INFO_ADDR` | `0x7000` | BootInfo 物理地址 |
| `BOOT_MAGIC` | `0x4D4F5249` | "MORI" 魔数 |
| `BOOT_VERSION` | `5` | BootInfo 布局版本（3 = 加服务模块表，4 = 加 RSDP，5 = 加启动盘 PCI 位置） |
| 内核加载地址 | `0x100000` | linker.ld `ENTRY(_start)` |

`BootInfo` 字段：`magic, version, fb_addr, fb_width, fb_height, fb_stride, fb_bpp, mmap_addr, mmap_entry_count, mmap_entry_size, svc_addr, svc_count, svc_entry_size, rsdp_addr, boot_disk_valid, boot_disk_dev, boot_disk_func`。

**服务模块表（E3b）**：`svc_addr` 指向一张 `ServiceModule { domain, addr, len }` 数组（引导器放在 `LOADER_DATA` 页里），内核经 `BootInfo::service_modules()` 取用 —— `svc_entry_size` 是布局校验（两个独立编译的产物，字段不一致就判为不可用）。这是 28 个引导期服务的镜像来源（不再是内核 `include_bytes!`）。

**启动盘定位（真机收尾，version 5）**：引导器从**启动卷**的 Device Path 里取 `Pci` 节点的 `device/function`（`boot_disk_dev` / `boot_disk_func`，`boot_disk_valid` 表示是否识别成功），内核 `BootInfo::boot_disk()` 返回 `Option<(u8, u8)>`。`SAFE` 变体据此只保留「启动盘这条链上的块控制器」（class `0x01`），USB 控制器（class `0x0C`）永不裁剪 —— 真机上因此不会去碰内建 NVMe/SATA 上的其它磁盘。

**布局版本（E1a）**：`version` 与 `BOOT_VERSION` 配套 —— 新增字段后按旧布局读会读到垃圾，故 `BootInfo::rsdp_addr()` / `boot_disk()` 在 `version < BOOT_VERSION` 时一律返回 "该字段不可用"，调用方据此降级。历史：3 = 加服务模块表，4 = 加 RSDP，5 = 加启动盘 PCI 位置。

### 分页 / 地址空间（[kernel/src/memory/paging.rs](../../kernel/src/memory/paging.rs)）

| 名称 | 值 | 说明 |
| --- | --- | --- |
| `PHYS_OFFSET` | `0xFFFF_8000_0000_0000` | 物理内存 offset 映射（P4[256]） |
| `USER_SPACE_BASE` | `0x0000_0080_0000_0000` | 用户空间基址（P4[1]） |
| `USER_SPACE_END` | `USER_SPACE_BASE + 512 GiB` | 用户空间上界（**开区间**，P4[1] 之外就是内核/未映射；ELF 段与入口都要落在里面） |
| `USER_STACK_TOP` / `USER_STACK_PAGES` | `USER_BASE + 0x40_1000` / 8 | 用户栈顶与页数（32 KiB）。**唯一来源**：引导期 `exec::spawn_elf_at` 与运行时 `exec::spawn_elf` 必须给出同一布局 —— 所有程序共用一套链接地址 |
| `HEAP_START` | `0x4444_4444_0000` | 内核堆起始虚拟地址 |
| `HEAP_SIZE` | `4 MiB` | 内核堆大小（每任务 32 KiB 内核栈 × `MAX_TASKS = 32` ≈ 1 MiB，故留 4 MiB） |
| `MANAGED_MEMORY` | `4 GiB` | 管理的物理内存上限 |

> **启动页表放在 `.bss`**（`BOOT_PML4` / `BOOT_PDPT` / `BOOT_PDS`，共 24 KiB，4 KiB 对齐），
> 不再向帧分配器申请。历史上启动页表取自「镜像尾部相邻帧」，一旦镜像变大使该帧与内核栈顶或仍在
> 使用的引导器页表重合，就会在 `paging::init` 处 triple fault（且随镜像大小变化时有时无）。

> **ELF 入口必须是纯汇编桩**：`_start` 由 `global_asm!` 定义（`lea rsp, [rip + _stack_end]` + `cli` +
> `jmp kernel_main`），而不是普通 Rust 函数。若把「设置 rsp」写进 `extern "C" fn _start`，LLVM 会在
> 函数入口处先按**引导器**的 rsp 分配栈帧，随后该 asm 把 rsp 重置到 `_stack_end`，整个栈帧就被平移
> 到 `[_stack_end, _stack_end + frame_size)` —— 恰好落在镜像之外、帧分配器最先交出的帧（内核堆第 0 页）
> 上，随机破坏堆的链表元数据，表现为 `alloc` 失败或 `Bad free`（且随代码体积变化时有时无）。

### 用户空间固定布局（内核与用户程序约定，见 [kernel/src/main.rs](../../kernel/src/main.rs) / [user/srv/src/common.rs](../../user/srv/src/common.rs)）

| 区域 | 地址 | 说明 |
| --- | --- | --- |
| 程序镜像 | `USER_BASE` 起 | 每个程序自己的 ELF 镜像，**随代码增长**；硬上限是 `+0x10_0000` 之前那段 = 1 MiB |
| 文件服务缓冲页 | `USER_BASE + 0x10_0000` 起 | fat32 的 BPB/目录/FAT/文件缓冲（`..+0x10_4000`）、app 的 `RESULT_BUF`/`WRITE_BUF` 与 shell 的 `SHELL_RESULT_BUF`/`SHELL_WRITE_BUF`（`..+0x10_8000`）、mfs 的 4 个块缓冲（`..+0x10_C000`）、ext2 块缓冲（`..+0x10_10000`） |
| mfs 元数据缓冲 | `USER_BASE + 0x11_0000` 起 | GC 遍历 / inode 表块缓存 / 索引块 scratch / GC 表块（`..+0x11_4000`，M5b 新增后三页） |
| exFAT 缓冲 | `USER_BASE + 0x11_4000` 起 | 集群缓冲（按簇大小最多 64 页，`..+0x15_4000`）+ 位图窗口 `+0x15_4000` + upcase 窗口 `+0x15_5000` + 单页暂存 `+0x15_6000`（M6c 起集群缓冲动态分配） |
| block_srv 私有页 | `USER_BASE + 0x16_0000` 起 / `+0x30_0000` 起 | 卷扫描页 `+0x16_0000` + PRP 表页 `+0x16_1000`（M6c）；**只读缓存数据页 `+0x30_0000..+0x3F_0000`**（240 页 = 960 KiB，块层性能；避开用户栈底 `+0x3F_9000`；均不共享给任何域） |
| AHCI 传输暂存页 | `USER_BASE + 0x16_3000` | 1 页（03b）；**block_srv 同址共享给 ahci_srv** —— 卷层转发的 AHCI 读/写数据经它互拷 |
| USB 传输暂存页 | `USER_BASE + 0x16_4000` | 1 页（03c）；**block_srv 同址共享给 xhci_srv** —— 卷层转发的 USB 读/写数据经它互拷（紧接 AHCI 页） |
| mfs 位图头块缓冲 | `USER_BASE + 0x16_2000` | 1 页；**mfs_srv 同址共享给 block_srv** 作整卷读写 DMA 目标 —— block_srv 选缓存地址时必须避开它 |
| fat32 整簇缓冲 | `USER_BASE + 0x20_0000` 起 | 16 页 = 64 KiB（`FAT32_CLU_VADDR`/`FAT32_CLU_PAGES`，M1b 大簇支持），`dir_buf`/`file_buf` 都别名到它 |
| MFS 批 I/O 缓冲 | `USER_BASE + 0x18_0000` 起 | 02b-2：读批窗口 16 页 `+0x18_0000` + 读描述符 1 页 `+0x19_0000` + 写暂存窗 16 页 `+0x1A_0000` + 写描述符 1 页 `+0x1B_0000` —— 全部**mfs_srv 同址共享给 block_srv** 供其 DMA 读写 |
| 网络帧 / 负载页 / NIC 表 | `USER_BASE + 0x1A_0000 + nic*0x1000` / `+0x1B_0000 + domain_id*0x1000` / `+0x85_0000` | N5–N9 / DRV-A/B：第 i 条网卡的帧页 = `+0x1A_0000 + i*4 KiB`（NIC0↔`net_srv`、NIC1↔`e1000e_srv`、NIC2↔`e1000_srv`），均同址共享；**客户端负载页按域派生** `+0x1B_0000 + domain_id * 4 KiB`（app / shell / `httpd_srv` 各自一页，同址共享给 `netstack_srv`）；**只读 NIC 表页** `+0x85_0000`（内核写完映射进 `netstack_srv`，DRV-A）；**无线控制面共享页** `+0xA0_0000 + domain_id * 4 KiB`（app / shell 各自一页，同址共享给 `wifi_srv`，W1）。各域地址空间独立，故与 mfs 的 `+0x1A_0000/+0x1B_0000` 不冲突，但**同一服务的多个客户端必须错开**，撞址会被后共享者覆盖 |
| fat32 / exfat 写背缓存 | `USER_BASE + 0x22_0000` 起 | 02b-2：fat32 窗 16 页 `+0x22_0000` + 描述符 `+0x23_0000`；exfat 窗 16 页 `+0x24_0000` + 描述符 `+0x25_0000` —— 各自同址共享给 block_srv（地址必须**独家**，撞址会 `PageAlreadyMapped`） |
| 图形表面 / 控制台后备 | `USER_BASE + 0x40_0000` 起（按域错开）/ `+0x2000_0000`（`gfx_srv` 私有） | G2/G5：客户端表面窗口 = `SURFACE_BASE = USER_BASE + 64 MiB`，再按 `domain_id * 4 MiB` 错开；窗口内含 `SURFACE_SLOTS = 3` 个 1 MiB 表面槽（`+slot*1 MiB`，多窗口用）与 `+3 MiB` 的文本页，均**同址共享**给 `gfx_srv`；`gfx_srv` 的控制台**后备表面**是其私有页（`CONSOLE_VADDR = USER_BASE + 512 MiB`，不共享）；帧缓冲映射在 `USER_BASE + 1 GiB` |
| ELF 加载中转页 + 暂存区 | `USER_BASE + 0x1F_F000`（中转 1 页）/ `+0x20_0000` 起（暂存，最多 256 页 = 1 MiB） | 运行时可执行文件加载（E1/E2，`morion::exec`）：中转页要**共享给读取的文件服务**（同地址），暂存区只在本域内、**不共享**。⚠️ `+0x20_0000` 与 fat32 的整簇缓冲同址但**不同域**（一个是 fat32 自己的、一个是 shell/app 的），不冲突；也正因如此 `spawn_file` 的调用方不能是文件服务 |
| 用户栈 | `USER_BASE + 0x3F_9000 .. +0x40_1000` | **8 页（32 KiB），栈顶 `+0x40_1000` 向下增长**。单页不够：VFS 请求/回复在栈上构造 `Message`（96 B payload）并层层调用，app 在最早的几次 VFS 调用就会越过一页栈底，过去靠按需分页静默补页（不可靠） |
| 固定数据区 | `USER_BASE + 0x80_0000` 起 | +0x00 共享页（sender/receiver）、+0x1_0000 **设备授权描述页**（D1 起通用，原为 NVMe 专属配置结构）、+0x2_0000 BAR 窗口、+0x3_0000 DMA 块（NVMe 驱动自行排 7 页：admin 的 ASQ/ACQ + 两条 I/O 队列的 SQ/CQ + data 页 —— **布局由驱动决定**，内核只给一个连续 DMA 块） |
| 按需分页测试地址 | `USER_BASE + 0x1_0000_0000` | sender 触发的缺页演示 |

> ⚠️ 每个程序自己的镜像都会随代码增长。所有固定映射地址必须留在**所有**镜像的增长范围
> 之上（当前 ≥ 1 MiB），否则会在 `exec::spawn_elf_at` / `sys_alloc_page` 触发
> `map_user_page: PageAlreadyMapped` 内核 panic。

## 4. GDT 选择子（[kernel/src/arch/gdt.rs](../../kernel/src/arch/gdt.rs)）

| 名称 | 值 | 说明 |
| --- | --- | --- |
| `KERNEL_CODE_SEL` | `0x08` | 内核代码段 |
| `KERNEL_DATA_SEL` | `0x10` | 内核数据段 |
| `USER_DATA_SEL` | `0x18` | 用户数据段 (index 3) |
| `USER_CODE_SEL` | `0x20` | 用户代码段 (index 4) |
| `USER_DATA_SEL_RPL3` | `0x1B` | 用户数据段 RPL3 |
| `USER_CODE_SEL_RPL3` | `0x23` | 用户代码段 RPL3 |
| `DOUBLE_FAULT_IST_INDEX` | `0` | 双重异常 IST 索引 |

## 5. 系统调用 ABI（[kernel/src/syscall.rs](../../kernel/src/syscall.rs)）

编号在 `rax`，参数在 `rdi/rsi/rdx`，返回值在 `rax`。

| 编号 | 名称 | 参数 | 说明 |
| --- | --- | --- | --- |
| 0 | `SYS_YIELD` | — | 主动让出 CPU |
| 1 | `SYS_SLEEP` | `rdi=ms` | 睡眠毫秒 |
| 2 | `SYS_SEND` | `rdi=to, rsi=tag` | 发送 IPC 消息；需 `Capability::SendTo(to)`，返回 1 成功 / 0 失败 |
| 3 | `SYS_RECV` | `rdi=ptr`（可空） | 接收 IPC 消息（阻塞）；`ptr` 非空时把完整 `Message` 写回用户缓冲区，返回 `tag` |
| 4 | `SYS_PUTS` | `rdi=ptr, rsi=len` | 打印用户字符串 |
| 5 | `SYS_EXIT` | — | 终止当前用户任务（标记 `Terminated`）；若它是所属域的**最后一个**任务且该域非引导域，则登记该域由内核**退出即回收**（见域小节 `request_destroy`） |
| 6 | `SYS_ALLOC_PAGE` | `rdi=vaddr` | 分配一物理帧映射到本域 `vaddr`，返回 1 成功 / 0 失败 |
| 7 | `SYS_SHARE_PAGE` | `rdi=vaddr, rsi=to` | 把本域 `vaddr` 的页映射进 `to` 域同地址；需 `Capability::MapInto(to)`，返回 1/0。**② 起幂等**：若 `to` 域该地址**已映射同一物理帧**（重复共享）直接成功、不重复计引用；若已映射**别的**帧（客户端重启后重新共享）先摘除旧映射并递减其引用计数（归零才释放）再映射新帧 —— 不再撞 `PageAlreadyMapped` panic |
| 8 | `SYS_UNMAP` | `rdi=vaddr` | 解除本域 `vaddr` 映射并递减引用计数，归零时释放物理帧，返回 1/0 |
| 9 | `SYS_MAP_ANON` | `rdi=domain, rsi=vaddr` | 分页器：给 `domain` 的 `vaddr` 映射匿名零帧；需 `Capability::MapInto(domain)`，返回 1/0 |
| 10 | `SYS_PAGE_FAULT_REPLY` | — | 分页器：唤醒最近一次 `SYS_RECV` 到的缺页域（回复目标由内核记录），返回 1/0 |
| 12 | `SYS_CALL` | `rdi=to, rsi=tag` | 同步调用：发送请求并阻塞等回复，返回回复 `tag`；需 `Capability::SendTo(to)`，失败返回 `u64::MAX`。**G6 起**：目标域若**无存活任务**（服务崩了/正被监督者重启）立即失败返回；等待期间目标域死掉也会在超时轮询（`CALL_POLL_MS = 200`）后失败返回 —— 不再永久挂起 |
| 13 | `SYS_REPLY` | `rdi=tag` | 回复当前任务最近一次 `SYS_RECV` 到的调用者（回复目标由内核在 `receive` 时记录），返回 1/0 |
| 14 | `SYS_REGISTER_IRQ` | `rdi=irq` | 注册当前域接收 `irq`；需 `Capability::Irq(irq)`，返回 1/0 |
| 15..20 | ~~`SYS_SCROLL_UP/DOWN`、`SYS_BACKSPACE`、`SYS_TERM_PUT`、`SYS_TERM_LEFT/RIGHT`~~ | — | **已随 G4 退役**：这六个号曾用于「内核终端输入行」（历史滚动 / 退格 / 逐键编辑 / 回车提交）。输入搬进用户态后**不再分配**，键字节改走 48 / 49 |
| 21 | `SYS_MAP_MMIO` | `rdi=bar, rsi=vaddr` | 把物理 MMIO 页（`bar`，页对齐）映射到本域 `vaddr`（非缓存）；需 `Capability::Mmio(bar)`，返回 1/0 |
| 22 | `SYS_PORT_IN8` | `rdi=port` | 从 I/O 端口读 1 字节（用户态设备驱动用）。**D0 门禁**：需持有覆盖该端口的 `Capability::IoPort(base, len)`，被拒返回 `u64::MAX`（端口读只可能是 `0..=0xFF`，故该哨兵不与真实值混淆） |
| 23 | `SYS_PORT_IN16` | `rdi=port` | 从 I/O 端口读 2 字节；同样需 `IoPort`，被拒 `u64::MAX` |
| 24 | `SYS_PORT_OUT8` | `rdi=port, rsi=val` | 向 I/O 端口写 1 字节；需 `IoPort`，成功 0 / 被拒 `u64::MAX` |
| 25 | `SYS_PORT_OUT16` | `rdi=port, rsi=val` | 向 I/O 端口写 2 字节；需 `IoPort`，成功 0 / 被拒 `u64::MAX` |
| 26 | `SYS_VIRT_TO_PHYS` | `rdi=vaddr` | 本域用户虚拟地址反查物理地址（供 NVMe PRP），失败返回 0 |
| 27 | ~~`SYS_READLINE`~~ | — | **已随 G4 退役**：内核不再提供「读一行」—— 行编辑在用户态 [`morion::console::readline`](../../user/libmorion/src/console.rs)（键字节走 48 / 49） |
| 28 | `SYS_CLEAR` | — | 清屏并复位内核终端状态（历史 / 当前行），返回 1 |
| 29 | `SYS_CAP_ISSUE` | `rdi=obj` | 「能力即句柄」：为调用方域的不透明对象 `obj` 签发句柄，返回句柄索引（0 起），槽满返回 `u64::MAX` |
| 30 | `SYS_CAP_LOOKUP` | `rdi=handle` | 校验句柄是否有效，有效返回其对象标识，被撤销 / 非法返回 `u64::MAX` |
| 31 | `SYS_CAP_DROP` | `rdi=handle` | 撤销句柄（关闭打开对象时调用），返回 1/0 |
| 32 | `SYS_HANDLE_SEND` | `rdi=to, rsi=handle` | **能力随 IPC 传递（句柄移交）**：把本域 `handle` 槽里的不透明对象**移入** `to` 域，返回 `to` 域里的新句柄索引；**移动语义**（成功后本域该句柄立即失效）。需 `Capability::SendTo(to)`；源槽空 / 目标槽满返回 `u64::MAX` 且不改变任何状态 |
| 33 | `SYS_CAP_SEND` | `rdi=to, rsi=kind, rdx=arg` | **能力随 IPC 传递（能力委派）**：把本域**持有**的能力**复制**给 `to` 域，返回 1/0。需 `Capability::SendTo(to)`，且**不允许放大**（自己没持有的能力给不出去）；`to` 已持有该项时幂等成功、不占新槽。`kind` 取 `cap::CAP_KIND_*`：`0=SendTo / 1=MapInto / 2=Irq / 3=Mmio / 4=Spawn / 5=Fb`，`arg` 为该能力的参数（目标域 id / IRQ 号 / 页对齐 MMIO 基址；`Spawn`/`Fb` 无参、`arg` 忽略） |
| 34 | `SYS_IRQ_POLL` | `rdi=mask` | 非阻塞取走**掩码 `mask` 覆盖的 MSI/MSI-X 向量**中任意一个的「待处理」标志，命中返回**该向量号**，无 / 非法返回 0。位 `i` ↔ 向量 `idt::MSI_VECTOR_BASE + i`；掩码里每个位都须满足 `Capability::Irq(vector)` 且是该向量的注册者，否则整体非法。中断不投 IPC（见「IRQ 转发」），驱动用它走「中断已到」的快路径，未命中再 `SYS_IRQ_WAIT` 阻塞 |
| 35 | `SYS_MSIX_ENABLE` | — | 打开**被授权设备**的 MSI-X（置 Enable、清 Function Mask）；由该设备的驱动域调用且只成功一次，**PCI 配置空间写因此留在内核**。D1 起转调 `device::enable_msix()`（原为 `nvme::enable_msix`）。返回 1/0 |
| 36 | `SYS_IRQ_WAIT` | `rdi=mask, rsi=timeout_ms` | **阻塞等待掩码里任意一条向量**的中断（`wait_any`）：命中返回该向量号，超时返回 0（调用方据此回退轮询）。阻塞期间本域让出 CPU（不空转），由中断处理器唤醒；超时由 `tick()` 兜底。校验同 `SYS_IRQ_POLL`。syscall 入口已用 SFMASK 清 IF，故「查标志 → 登记掩码 → 阻塞」之间不会插进中断处理，不丢唤醒 |
| 37 | `SYS_SPAWN_ELF` | `rdi=ptr, rsi=len` | **加载可执行文件并启动**（E1）：把本域内存里的 ELF64 `ET_EXEC` 镜像校验后载入**新域**并起一个 Ring 3 任务，成功返回**新域 id**，失败 `u64::MAX`。需 `Capability::Spawn`。解析与映射全在核内（`elf::parse` 全量校验 + `exec::spawn_elf`），新域**零能力**、其分页器登记为调用者。**失败时会把半成品域销毁掉**（地址空间与各全局表行都不留） |
| 38 | `SYS_DOMAIN_DESTROY` | `rdi=domain` | **销毁一个域并回收它的全部资源**（E2b 地基）：地址空间（逐页按引用计数归还 + 页表帧 + PML4）、能力与句柄、邮箱、分页器登记、中断注册、任务与内核栈；域 id 槽位归还以便复用。返回 1/0。门禁是**两条一起**：`Capability::Spawn` **且** `pager::of(domain) == 调用者`（"谁加载谁负责"）—— 因此**自我销毁不可达**（拆自己正在用的页表/内核栈会当场崩） |
| 39 | `SYS_DOMAIN_COUNT` | — | 当前**存活域数**（`domain::alive_count`），自测取证用：销毁之后应回到基线 |
| 40 | `SYS_FRAME_FREE` | — | 当前**空闲物理帧数**（`frame_allocator::free_frames`），自测取证用：反复加载/销毁后不应下降 |
| 41 | `SYS_SPAWN_ELF_AT` | `rdi=域 id, rsi=ptr, rdx=len` | **在指定域里加载并启动**（E3c，监督者重启服务）：不建新域，目标域须已存在且**无存活任务**；内核先清空它的用户地址空间（`domain::reset`）、**丢弃它邮箱里未处理的请求**（`ipc::remove_domain`，G6：这些请求常引用客户端共享过来的页，而 `reset` 已把映射清掉）、摘掉已终止任务（`scheduler::reap_terminated`），再映射新镜像 → **域号不变**。需 `Capability::Spawn` |
| 42 | `SYS_DOMAIN_ALIVE` | `rdi=域 id` | 该域**是否还有存活任务**（1/0）—— 监督者巡检原语。问的是"任务在不在"而不是"域槽位在不在"（引导域的任务退出后槽位仍在）。无能力门禁 |
| 43 | `SYS_SPAWN_ELF_MODULE` | `rdi=域 id` | **用引导模块内存镜像在指定域原地重启**（E3c 后续）：与 41 共用同一套「验镜像 → 目标域无存活任务 → `domain::reset` → `reap_terminated` → 起任务」流程，区别只在镜像来源 —— 内核按域号去 `bootinfo::get().service_modules()`（E3b 交来的 `LOADER_DATA` 镜像）里取，过 `is_identity_mapped` 后映射，**不依赖磁盘**。返回域 id / `u64::MAX`。需 `Capability::Spawn` |
| 44 | `SYS_FB_INFO` | `rdi=用户缓冲指针` | **取帧缓冲几何**（G1）：把 `FbInfo { addr, width, height, stride, bpp }`（24 字节）写回用户缓冲，成功 1 / 失败 0。需 `Capability::Fb` |
| 45 | `SYS_FB_MAP` | `rdi=页对齐用户虚拟地址` | **把整块帧缓冲映射进本域**（G1）：按 4 KiB 页逐页映射（非缓存，与 `SYS_MAP_MMIO` 同口径）；若目标区间**已有映射**则整体拒绝（不半途映射，也不撞 `PageAlreadyMapped`）。成功 1 / 失败 0。需 `Capability::Fb` |
| 46 | `SYS_FB_TAKEOVER` | — | **宣告本域接管显示**（G1）：置内核 `video::FB_TAKEN_OVER`，此后内核终端跳过帧缓冲（`print` 仍写 COM1），屏幕归用户态。成功 1。需 `Capability::Fb`，幂等 |
| 47 | `SYS_CONSOLE_READY` | — | 显示**是否已交用户态**（`FB_TAKEN_OVER` 曾置位，1/0）。无能力门禁。给「要把输出镜像到屏幕控制台的客户端」用 —— 接管前镜像只会白等一次 `SYS_CALL`（G3b） |
| 48 | `SYS_KEY_PUSH` | `rdi=字节` | **推进一个按键字节**（G4）：用户态键盘域（`kbd_srv`）调用，内核只搬运、**不解释**（可打印字符 / 退格 / 回车一视同仁）。队列（64 字节环形）满则丢弃该字节，返回 1 |
| 49 | `SYS_KEY_READ` | — | **阻塞取一个按键字节**（G4）：队列空则睡眠，由 `SYS_KEY_PUSH` 唤醒（`wake_one(KEY_WAIT)`）；返回字节值。行编辑 / 回显 / 行历史全在用户态（[`morion::console`](../../user/libmorion/src/console.rs)） |
| 50 | `SYS_DEVICE_CONFIG_READ` | `rdi=offset` | **读本域被授权设备的 PCI 配置空间 dword**（N2）：只放行"读**自己那台**设备"（内核按 `domain → bus/dev/func` 绑定表校验），没有绑定设备返回 `u64::MAX`。驱动靠它**自行解析**能力链表（PCI 通用能力 / 厂商能力，如 virtio 各 BAR 区域偏移），内核因此不必懂设备协议 |
| 51 | `SYS_UNAME` | `rdi=缓冲指针, rsi=缓冲长度, rdx=选择` | **报告系统名 / 版本 / 构建号**（V1）：`选择` `0` = 整行 `MorionOS <release> <machine>`、`1` = release（含变体后缀）、`2` = 构建号。拷贝前按 `is_user_address` 校验用户区间并核对长度（同 `SYS_FB_INFO` 口径），返回写入字节数（不含结尾 NUL），失败 `0`。版本常量**唯一来源** = [`kernel/src/version.rs`](../../kernel/src/version.rs) |
| 52 | `SYS_DEVICE_INFO` | `rdi=设备选择` | **查询本域可用设备**（D1b）：`rdi = u64::MAX` 表示"本域已绑定设备"（`DEVICE_SELF`），否则按 `pci_addr`（bus / dev / func 打包）**精确匹配**；返回打包的 `vendor` / `device` / `class`（一个 `u64`），无设备或不属于本域返回 `0`。实现在 [`device::syscall_info`](../../kernel/src/device.rs) |
| 53 | `SYS_DEVICE_GRANT` | `rdi=设备选择` | **申请本域设备授权**（D1b）：定位本域设备 → **能力门禁**（须持有该设备 BAR 的 `Mmio` 凭证，否则打印 `dev: device grant denied (no Mmio capability)` 并返回 `0`）→ 幂等确认描述页 `magic` → 返回描述页在本域的虚拟地址（`DEVICE_CFG_VADDR`）。设备资源仍在 boot 期由声明式 `device::grant` 备好。实现在 [`device::syscall_grant`](../../kernel/src/device.rs) |
| 54 | `SYS_CAP_AUDIT` | `rdi=目标域, rsi=槽号` | **能力审计**（②）：只读地取出 `目标域` 第 `槽号` 个能力槽，供监督者按最小权限策略核对引导期授权。**门禁 `Capability::Spawn`**（只有监督者该调，非持有者返回 `0`）。返回编码：高 8 位 = `种类 + 1`、低 56 位 = 参数（`IoPort` 为 `(base << 16) | len`）；`0` = 空槽，`u64::MAX` = 域/槽越界（**表尾哨兵**，勿与空槽混淆）。编码/打包见 [`cap::pack_audit`](../../kernel/src/cap.rs)，使用方 = `init` 监督者的引导期审计（marker `cap-audit:`） |
| 58 | `SYS_LOG_TOTAL` | — | **控制台日志累计字节数**（Phase 0 / P0.1）：返回 [`klog`](../../kernel/src/klog.rs) 环形缓冲的绝对写入总量。真机（笔记本）没有串口，日志靠这条路带出机器 |
| 59 | `SYS_LOG_READ` | `rdi=缓冲指针, rsi=长度, rdx=起始绝对偏移` | **读控制台日志**（Phase 0 / P0.1）：把环形缓冲里从 `起始绝对偏移` 起的字节写入用户缓冲，返回实际字节数（`0` = 读到头 / 越界）。缓冲满时挤掉最老字节，故 `起始偏移` 早于 `total - 64 KiB` 会被夹到最老处。使用方 = shell `dmesg` |
| 60 | `SYS_PCI_INFO` | `rdi=索引, rsi=用户缓冲(3 个 u64)` | **读一台 PCI 设备记录**（Phase 0 / P0.3）：`[0]=vendor\|device<<16`、`[1]=class\|subclass<<8\|progif<<16\|bus<<24\|dev<<32\|func<<40`、`[2]=BAR0`。启动期枚举快照（[`pci::publish`](../../kernel/src/arch/pci.rs)），返回 `1` / 越界 `0`。使用方 = shell `lspci` |
| 61 | `SYS_POWEROFF` | — | **ACPI S5 软关机**（真机收尾）：解析 FADT `PM1a/PM1b_CNT_BLK` 与 DSDT `_S5` 的 `SLP_TYP`，读-改-写 PM1 控制块（保留 `SCI_EN`，置 `SLP_EN`）；无 FADT 时回退 QEMU 经典口 `0x604`。门禁 `Capability::Spawn`（关机不可逆，只给可信域）。使用方 = shell `poweroff` |
| 62 | `SYS_REBOOT` | — | **硬重启**（真机收尾）：i8042 `0xFE` → PCI 复位控制 `0xCF9`（`0x02`/`0x06`）→ 空 IDT + `int3` 三重故障兜底。门禁 `Capability::Spawn`。使用方 = shell `reboot` |
| 63 | `SYS_KEY_TRY_READ` | — | **非阻塞取按键**（真机收尾）：键队列有字节则返回该字节，空队列返回 `u64::MAX`。供 `dmesg` 等长输出命令在行边界检查 `Ctrl+C` 中止。使用方 = shell `dmesg` |
| 64 | `SYS_CONSOLE_SCROLL` | `rdi=带符号行数` | **内核终端日志回滚**（真机）：正数向上回看、负数向下。真机没有串口时内核终端是唯一日志窗口，USB HID 方向键由 `xhci_srv` 经此翻页；`gfx_srv` 接管屏幕后为空操作 |
| 65 | `SYS_LOG_OLDEST` | — | **日志环形缓冲里还能读到的最老绝对偏移**（真机）：`dmesg` 必须从这里起步，否则偏移会被内核夹到最老处、导致日志被反复打印 |
| 66 | `SYS_CONSOLE_LINE_EDIT` | `rdi!=0 开始 / 0 结束` | **控制台行编辑开关**（真机 SAFE 变体）：`rdi != 0` 让调用者成为编辑者，`0` 结束并补显编辑期间暂存的驱动日志，避免异步日志冲掉用户半打的命令 |
| 67 | `SYS_CRED`（**已退役**） | `rdi=操作, rsi=参数, rdx=参数` | 04b 的临时 uid/gid 接口。**不再使用**：身份改由 `SYS_PRINCIPAL_INFO/BIND/OF(70–72)` 承担，号段保留不分配 |
| 68 | `SYS_ENCLAVE_MAP` | `rdi=设备选择, rsi=期望 IOVA, rdx=窗口字节数` | **性能飞地运行期设备窗口映射**（§6.2 最小切片）：`rdi = u64::MAX` 表示本域设备（或 `bus<<16\|dev<<8\|func`）；`rsi = 0` 由内核自动分配（每域 64 MiB、4 KiB 粒度）。返回实际生效的 IOVA，失败返回 `u64::MAX - n`。须持有该设备 BAR 的 `Capability::Mmio`；同一 BAR 已被占用返回 `ENCLAVE_ERR_ALREADY_OWNED` |
| 69 | `SYS_ENCLAVE_DETACH` | `rdi=设备选择` | **解除飞地设备独占**（§6.2）：恢复启动时的恒等窗口、撤销 IOVA 叶项、归还自动分配的 IOVA，并清空描述页 `dma_iova`；返回 `1`（幂等路径同样返回 `1`）或 `ENCLAVE_ERR_*` |
| 70 | `SYS_PRINCIPAL_INFO` | `rdi=缓冲(4×u64)` | **读本域主体集合**（Principal + Grant）：写回 `[primary, role0, role1, role2]`，未用槽为 0。无能力门禁，每个域只能查自己 |
| 71 | `SYS_PRINCIPAL_BIND` | `rdi=目标域, rsi=缓冲(4×u64)` | **绑定目标域主体集合**：门禁 `Capability::IdentityBind`（init 绑定信任根、shell 过渡登录代理；`auth` 落地后只留 init/auth）。只读的 `Identity` 不能绑定；返回 1/0 |
| 72 | `SYS_PRINCIPAL_OF` | `rdi=目标域, rsi=缓冲(4×u64)` | **查询指定域主体集合**：门禁 `Capability::Identity`（只读；mfs_srv / mount_srv / fat32_srv）。按 IPC `msg.from` 取发起者，请求里自报身份不可信；未绑定域回退为 `guest`，域不存在返回 0 |
| 73 | `SYS_DEVICE_ENUM` | `rdi=索引, rsi=缓冲(40 B)` | **枚举一台已授权设备**（设备管理器 1B）：门禁 `Capability::DeviceAdmin`（只授予 `devmgr_srv`(28)）。成功写回固定 40 B `DeviceRec`（owner/BDF/VID:PID/class/BAR/DMA/MSI-X）并返回 1；越界/无权限/坏缓冲返回 0 |

### MSR 配置（`syscall::init()`）

| MSR | 配置 | 说明 |
| --- | --- | --- |
| `EFER` | 置位 `SYSTEM_CALL_EXTENSIONS` | 启用 syscall/sysret |
| `EFER.NXE` | 置位 `NO_EXECUTE_ENABLE` —— 在 **`paging::init`** 里，不在这里 | 让页表项 NX（不可执行）位生效，用户页 **W^X** 的前提；CPU 无 NX（`CPUID.8000_0001H:EDX[20]=0`）时打印告警并跳过 |
| `STAR` | sysret CS=4 / SS=3 (RPL3)，syscall CS=1 / SS=2 (RPL0) | 段基址 |
| `LSTAR` | `syscall_entry` | syscall 入口 |
| `SFMASK` | `INTERRUPT_FLAG` | 进入时清 IF |

### Ring3 切入与上下文（`syscall.rs`）

- `switch_to_user(entry: u64, stack_top: u64, arg: u64) -> !`：构造 iret 帧首次切入 Ring 3；`arg` 经 `rdi` 传入用户 `_start(domain_id)`（传递所属域 id）。
- `syscall_entry` 用 `r10` 暂存用户 `rsp` 并保留 `rbx`（`r10` 为 caller-saved 且不在 syscall ABI 中；`rbx` 为 callee-saved，用户态跨 syscall 复用）。
- 用户态 syscall 封装（[user/libmorion/src/syscall.rs](../../user/libmorion/src/syscall.rs)）声明 `rcx/r11/r8/r9/r10` clobber，且参数寄存器 `rdi/rsi/rdx` 用 `inout(..) => _`（内核 `syscall_entry` 会改写它们，仅 `in` 会让编译器误以为跨 syscall 不变）。

## 6. 模块 API 索引

### 视频（[kernel/src/video/mod.rs](../../kernel/src/video/mod.rs)）

- `init(info: &BootInfo)` / `ready() -> bool`
- `print(s: &str)` / `println(s: &str)`
- `print_hex(v: u64)` / `print_u64(v: u64)`
- `clear(color: u32)` / `clear_screen()`
- `width() -> u32` / `height() -> u32`
- `print_logo()`（打印启动 LOGO，整体水平居中；内容见 `logo.rs`，纯 ASCII）
- **内核终端只管输出**（G4）：输入行编辑 / 行历史导航 / 光标**都不在内核**了 —— 键盘字节经
  [`crate::key`](../../kernel/src/key.rs) 交给用户态（`SYS_KEY_PUSH` / `SYS_KEY_READ`），
  行编辑与回显在 [`morion::console`](../../user/libmorion/src/console.rs)。内核终端因此只服务
  **引导期日志**（`gfx_srv` 接管前）与 **panic 屏**；接管后 `print` 只写 COM1。
- 屏幕模型：`HISTORY`（512 行环形缓冲）+ 一行「当前未提交行」`LINE`。`redraw()` 先铺背景渐变，
  再画历史里最后 `hist_visible()` 行与当前行；`\n` 提交当前行，行满（按**显示列**）自动提交。
  原先「历史区 + 底部固定输入行 + 光标下划线」两区布局、以及配套的输入/输出隔离
  （`input_detach`/`input_reattach`、`INPUT_BASE`、`IN_ACCUM` 跨行累积）**已随 G4 一并删除**。
- **文本绘制**（[kernel/src/video/unicode.rs](../../kernel/src/video/unicode.rs)，G3c 后只剩最小 ASCII）：
  - ASCII（0x20..=0x7E）用 `font.rs` 的 **8x16** 字模；**其余字符一律画空心豆腐块**。
    汉字/全角点阵（`cjk.bin`，≈276 KB）与「按字形宽度排版」的能力已随 G3a/G3c 搬到用户态
    [`user/srv/src/gfx/`](../../user/srv/src/gfx/)（`glyphs.rs` + `cjk.bin` + `term.rs`），
    内核不再携带任何汉字点阵 —— 内核 ELF `347376 → 70504` 字节。
  - 宽度改由 `east_asian_wide()` 粗判：ASCII 1 格、汉字/全角类 2 格、控制字符 0 格 ——
    与用户态 `gfx_srv` 的口径一致，接管前后同一段文字的列数不会突变。
  - `decode(bytes, i) -> (码点, 字节数)`（非法序列按 U+FFFD 且只前进 1 字节，不能让一个坏字节卡住整行）
    / `next_index` / `prev_index`（按字符移动光标与退格，绝不切进多字节字符中间）**保持原样** ——
    内核仍要认 UTF-8 的**边界**，只是不再有字形。
  - **串口不受影响**：`print` 把 UTF-8 字节直接写 COM1，不经过本模块，故 headless 回归与判据不变；
    屏上的中文只在 `gfx_srv` 接管**之前**那几秒（以及 panic 屏）退化成豆腐块。
  - `cjk.bin` 由 [scripts/gen-cjk-font.py](../../scripts/gen-cjk-font.py) 生成：GNU Unifont（OFL-1.1），
    字符集 = **GB2312 全集** ∪ 仓库源码/文档里出现过的所有非 ASCII 字符（约 7500 字 / 276 KB，
    定长 37 字节记录按码点升序）。产物**随仓库提交**，构建不依赖网络与 Python，`--out` 默认就指向
    `user/srv/src/gfx/cjk.bin`。
  - 单测：`video/unicode.rs` 里 4 条 host 测试锁住宽度口径、混排列数、字符边界与截断序列处理。
- **终端行模型（显示列而非字节）**：行缓冲存的是 **UTF-8 字节**，`CUR_POS` / `CUR_COL` 是字节下标，
  但排版与换行按 `unicode::str_width` 折算的**显示列**（`append_cp` 用列数判满行、渲染时逐字符推进
  `8/16 px`、光标下划线宽度取该字符宽度）。退格 / ←/→ 都走 `prev_index` / `next_index`，
  所以行里有汉字时编辑不会把它的 UTF-8 字节切开。
- 背景：清屏/重绘不再填纯色，而是调用 `bg_fill_rect` / `bg_fill_all`，按 `bg::color_for_row` 的**竖直渐变**
  逐行取色填充。颜色表 `bg.rs` 由 `resources/system/terminal/终端背景_1024x768.raw` 采样得到（64 级 ≈ 256 字节），
  已压暗偏蓝以保证白色文字可读；分辨率无关，重绘开销与原先纯色填充同量级。
- 帧缓冲格式：BGRA8888，颜色 `0x00RRGGBB`（[framebuffer.rs](../../kernel/src/video/framebuffer.rs)）；实际分辨率 1280x800（q35 + virtio + OVMF）。

### 物理帧分配（[kernel/src/memory/frame_allocator.rs](../../kernel/src/memory/frame_allocator.rs)）

- `init(info: &BootInfo)` / `print_stats()`
- `allocate_frame() -> Option<u64>`（返回物理地址）
- `free_frame(addr: u64)`
- `inc_ref(addr: u64)` / `dec_ref(addr: u64) -> bool`（共享帧引用计数；`dec_ref` 归零返回 `true`）
- `is_tracked(addr: u64) -> bool` / `release_user_frame(addr: u64)`（**域销毁时的逐页归还规则**：登记过引用计数的帧按计数递减、归零才 `free_frame`；**未登记**的帧 —— 镜像页 / 用户栈帧 / 页表帧 —— 视为该域独占，直接 `free_frame`。引用计数表只有 64 槽，故只有「用户显式申请/共享」的帧登记在内）
- `total_frames() / free_frames() / total_memory_bytes() / free_memory_bytes()`
- `FRAME_SIZE = 4096`
- 初始化末尾调用 `reserve_active_page_tables()`：把当前 `CR3` 页表层级引用的物理帧标记为占用。
  这些「引导器遗留页表」在 UEFI 内存图中可能为 CONVENTIONAL，若被当作空闲帧分配并清零，会摧毁
  正在生效的地址翻译，导致启动到 `paging::init` 即 #PF → #DF → triple fault（且随镜像大小变化时有时无）。
- 内核保留上界取 `_kernel_end` **向上对齐到 64 KiB**：链接符号与镜像实际占用末尾可能有少量出入，
  留余量可确保内核栈顶所在的帧不会被当作空闲帧分配（栈顶就在镜像末尾附近，被复用为页表会立刻被栈写坏）。
- **内核保留区间 `pin_range(start, end)`**（G6）：登记「任何路径都不得释放」的物理区间，`free_frame` 对其**空操作**。目前只登记**帧缓冲** —— 它是被 `SYS_FB_MAP`（`map_mmio`，**不走引用计数**）映射进 `gfx_srv` 的，若不挡，「同域重启」清地址空间时 `free_user_space` 会把它当本域独占帧 `free_frame`，大内存配置下等于把显存交回分配器。与 `reserve_frame`（初始化时占位）互补：那个管分配，这个管释放。

### 分页（[kernel/src/memory/paging.rs](../../kernel/src/memory/paging.rs)）

- `init()`（先 `enable_nx()` 开 `EFER.NXE`，再建页表并载入 CR3）
- `UserPagePerm { ReadOnly, ReadWrite, ReadExecute }`（**W^X 的唯一落点**：只有 `ReadExecute` 可执行，它必然不可写；另两种一律 `NO_EXECUTE`。`ReadWrite` 是数据/栈/共享缓冲/匿名页的默认权限）
- `map_user_page(domain_id: u64, vaddr: u64, paddr: u64, perm: UserPagePerm)`（USER 权限映射，权限由调用方给出）
- `resolve_user_page(domain_id: u64, vaddr: u64) -> Option<u64>`（遍历页表把 vaddr 反查为物理地址）
- `unmap_user_page(domain_id: u64, vaddr: u64) -> Option<u64>`（解除映射并返回原物理地址）
- `free_user_space(pml4_phys: u64)`（**域销毁 / 同域重启时调用**：只遍历 P4[1]——其余 PML4 条目是所有域共享的内核映射，不能动——逐页 `release_user_frame` 归还物理帧，再回收 PT/PD/PDPT 页表帧，最后清掉 P4[1] 条目。兼容 2 MiB 大页。调用者必须是**别的域**，不能拆自己正在用的页表。**G6**：内核保留区间（帧缓冲）由 `free_frame` 内部挡下，不会被归还）
- `heap_start() / heap_size()`

### 域（[kernel/src/domain.rs](../../kernel/src/domain.rs)）

- `create() -> u64`（返回域 id；域表是 `Vec<Option<Domain>>`，**运行时也能建**）
- `destroy(id: u64) -> bool`（**销毁域**：摘除域表槽位 → 释放用户地址空间 → 清能力/句柄、邮箱、分页器、中断注册 → 摘除并终止它的任务、唤醒等它的任务。槽位归还以便复用；**不允许自我销毁**，门禁在 `SYS_DOMAIN_DESTROY`）
- `request_destroy(id)` / `reclaim_pending()`（**退出即回收**的延迟机制：`SYS_EXIT` 时任务仍跑在自己的内核栈与页表上，不能就地销毁，故 `request_destroy` 只登记，由 `reclaim_pending` 在**别的任务**上下文（时钟 `tick`）真正销毁）
- `is_boot(id)` / `BOOT_DOMAINS = 26`（**白名单**：引导期服务域 `0..25` 退出时不自动销毁；它们的槽位始终被占用，故「id < 26 即引导域」是稳定不变量。**N0** 由 16 扩到 17 给 `net_srv`(16) 腾号，**D3** 由 17 扩到 18 给 `virtio_blk_srv`(17) 腾号，**D4** 由 18 扩到 19 给 `ahci_srv`(18) 腾号，**03c** 由 19 扩到 20 给 `xhci_srv`(19) 腾号，**03c 续** 由 20 扩到 21 给 `iso9660_srv`(20) 腾号，**N6** 由 21 扩到 22 给 `netstack_srv`(21) 腾号，**N9** 由 22 扩到 23 给 `e1000e_srv`(22) 腾号，**N8.2 拆分** 由 23 扩到 24 给 `httpd_srv`(23) 腾号，**DRV-B** 由 24 扩到 25 给 `e1000_srv`(24) 腾号，**W1** 由 25 扩到 26 给 `wifi_srv`(25) 腾号）
- `pml4_of(id: u64) -> u64`（返回该域 PML4 物理地址）
- `is_alive(id: u64) -> bool` / `alive_count() -> usize`（自测取证用）
- **域 id 必须复用**（`slot_for` 优先取第一个空槽）：域 id 是各全局表的下标（`cap`/`ipc`/`pager` 是 `Vec`，`irq::ANY_MASK` 是 `[u64; 64]`），单调增长会让反复"加载→销毁"迟早越界
- 建域时复制当前 PML4 的**内核空间**条目（代码 / 恒等 / offset / 内核堆），**显式跳过 P4[1]（用户空间）**：引导期它是空的所以看不出来，但 `SYS_SPAWN_ELF` 是在调用者的 syscall 里建域（CR3 = 调用者的 PML4），照抄过去会让新域与调用者**共用同一棵用户空间页表** —— 既没有隔离，映射新程序还会撞上调用者自己的镜像（`PageAlreadyMapped`）。新域的用户空间必须从零由加载器建立。

### 可执行文件加载（[kernel/src/elf.rs](../../kernel/src/elf.rs) + [kernel/src/exec.rs](../../kernel/src/exec.rs)）

- `elf::parse(bytes) -> Option<Image>`（**信任边界**：镜像字节完全由用户态提供，故每个字段先校验再用 —— magic / `ELFCLASS64` / `ELFDATA2LSB` / `ET_EXEC` / `EM_X86_64` / `e_phentsize == 56` / `e_phnum ≤ 32`；每段 `p_filesz ≤ p_memsz`、文件内容不越界、段整体落在 `[USER_SPACE_BASE, USER_SPACE_END)`；**入口必须落在某个已载入段内**。全程不分配资源、不 panic，非法即 `None`）
- `exec::spawn_elf(image, loader) -> Option<u64>`（**运行时**：解析 → `domain::create()` + `cap/ipc/pager::add_domain(domain[, loader])` → 逐段映射 → 映射用户栈 → `try_spawn_user`；返回新域 id）
- `exec::spawn_elf_at(domain, image) -> bool`（**引导期**：不建域、不登记全局表 —— 28 个服务域由内核按固定域号先建好并授权，这里只"解析 → 映射镜像与栈 → 起任务"。镜像由**引导器**从 ESP 的 `EFI/morion/services/<name>.elf` 读入 `LOADER_DATA` 页，经 `BootInfo` 的模块表交来（见 `bootinfo::ServiceModule`；E3b 起内核不再 `include_bytes!`），见 [kernel/src/main.rs](../../kernel/src/main.rs)。镜像以**物理地址**给出，内核靠恒等映射读它 —— 故载入前用 `paging::is_identity_mapped(addr, len)` 判可达性）
- 失败清理（E2b 地基）：`spawn_elf` 映射或起任务任一步失败 → `domain::destroy(domain)` 把半成品域拆干净（地址空间 + 各全局表行）后返回 `None`，不再漏域漏页。
- `elf::parse` 解析 `p_flags`（`PF_X`/`PF_W`）并**拒绝 `PF_W|PF_X` 的段**（W^X 的镜像侧前提）。
- 映射要点：**分两遍** —— 先按「**页权限并集**」逐页建映射，再拷内容。这样相邻段共享边界页时，页权限在第一次映射时就已经是并集，不需要事后改页表项（`Mapper` 没有改标志的入口）。一页只映射一次，重复 map 会 panic；新页先**清零**再拷入文件内容（分配器不保证零，`.bss` 与段尾填充都依赖这一点）；物理地址 < 4 GiB 在恒等映射内，故可直接当指针写。
- **W^X（E3a）**：段权限 → 页权限（`PF_X` → `ReadExecute`，`PF_W` → `ReadWrite`，其余 `ReadOnly`）；并集同时含 W 与 X 的页**拒绝加载**（不静默降级成 RWX）。用户栈与所有 syscall 映射的页（`SYS_ALLOC_PAGE`/`SYS_SHARE_PAGE`/`SYS_MAP_ANON`、NVMe 配置页与 DMA 页）一律 `ReadWrite`（RW + NX），MMIO 映射为 RW + NOCACHE + NX。
- **链接脚本要求**：`user/linker.ld` 在 `.data` 前 `ALIGN(4096)` —— 否则 `.text/.rodata`(RX) 与 `.data/.bss`(RW) 会落在**同一页**（小镜像很常见），页级 W^X 无法满足、加载直接失败。
- **保护违例不转发分页器**：用户态缺页带 `P=1`（页已映射、但这次访问的类型不被允许：写只读页 / 执行 NX 页）时按需分页补不了 —— 转给分页器只会让它去映射一个**已映射**的页，撞内核 `PageAlreadyMapped` panic。故 `#PF` 处理器对 `PROTECTION_VIOLATION` 直接**终止该任务**（走 E2b 的退出即回收），内核继续跑。
- 不做的事（见 roadmap「E1 未完成」）：**不登记共享帧引用计数**（镜像页/栈帧都是该域独占，销毁时按「未登记即独占」直接归还，见物理帧分配小节）、**动态链接 / 重定位**（只吃 `ET_EXEC`）。域与帧的回收已在 E2b 地基落地（`SYS_DOMAIN_DESTROY` / 退出即回收）。

### 调度器（[kernel/src/scheduler/mod.rs](../../kernel/src/scheduler/mod.rs)）

- `init()`
- `spawn(entry: extern "C" fn(), domain: u64)`（内核任务）
- `spawn_user(entry: u64, user_stack: u64, domain: u64)`（Ring 3 用户任务；引导期用，吃满任务表即 panic）
- `try_spawn_user(entry: u64, user_stack: u64, domain: u64) -> bool`（**运行时**用，供 `SYS_SPAWN_ELF`；任务表满返回 false 而**不 panic** —— 那是用户可触发的路径）
- `run() -> !`
- `tick()` / `yield_now()` / `sleep(ms: u64)`（`tick` 开头还会 `domain::reclaim_pending()` 执行**退出即回收**的挂起销毁 —— 此刻跑在被中断任务的上下文里，与挂起域必不相同）
- `block_current(on_domain: u64)` / `wake_one(domain: u64)`
- `block_current_timeout_ms(on: u64, ms: u64)`（**带超时的阻塞**：TCB 记 `wake_deadline`，由 `tick()` 在到期时置回 `Ready`；`SYS_IRQ_WAIT` 用它等设备中断，超时即返回让调用方回退。`tick()` 的到期唤醒因此覆盖 `Sleeping` 与**带超时 `Blocked`** 两态）
- `current_domain() -> u64`
- `set_current_reply_target(target: u64)` / `current_reply_target() -> u64`（`reply` 回复目标追踪；`u64::MAX` 表示无）
- `exit_current() -> !`（`SYS_EXIT` 调用的任务退出入口；若这是所属域的**最后一个**任务，会 `domain::request_destroy` 登记该域 —— **延迟**到 `tick` 真正销毁，因为此刻仍跑在本域的栈与页表上，见域小节）
- `remove_domain(domain: u64)`（**域销毁时调用**：把该域的任务槽位置 `None`（drop 归还内核栈），并唤醒所有 `wait_on == domain` 的阻塞任务 —— 否则等它的域会永远睡下去。`SCHEDULER` 尚未初始化时直接返回）
- `KEY_WAIT`（伪域 id `u64::MAX-1`：表示等待**一个按键字节**；`SYS_KEY_READ` 用 `block_current(KEY_WAIT)`，`key::push` 推键后 `wake_one(KEY_WAIT)`。G4 前这名号叫 `INPUT_WAIT`，语义是「等一行输入」）
- `IRQ_WAIT_MARK` / `irq_wait_token(domain: u64)`（伪等待键 `u64::MAX-0x300-domain`，落点 `[u64::MAX-0x3FF, u64::MAX-0x300]`：`SYS_IRQ_WAIT` 以它阻塞、`irq::set_pending` 按掩码命中后以它唤醒。**按域取键**而非按向量 —— 一个域同时只可能有一个任务在等中断，掩码等待天然属于「域」；与真实域 id、`KEY_WAIT` 都不重叠，故中断唤醒不会误撞 IPC 的唤醒）
- **空闲任务** `task_idle`（[kernel/src/main.rs](../../kernel/src/main.rs)）循环 `hlt(); yield_now();` —— `hlt` 交出 CPU（KVM 里 vCPU 因此退出客户机，宿主设备模型才有机会 post 完成并投中断），返回后立即让出，使**刚被中断唤醒的域马上接手**而不必再等一个时钟 tick。

任务表常量：`MAX_TASKS = 32`（含运行时 `SYS_SPAWN_ELF` 建的域，故留足余量），内核栈 `STACK_SIZE = 4096 * 8`（32 KiB）。**每任务 32 KiB 内核栈来自内核堆**，所以任务表上限与 `paging::HEAP_SIZE` 是绑在一起的（32 × 32 KiB ≈ 1 MiB，堆因此为 4 MiB）。

### IPC（[kernel/src/ipc.rs](../../kernel/src/ipc.rs)）

- `init(domain_count: usize)` / `add_domain(id: u64)`（运行时建新域时按 id 补一个空邮箱）/ `remove_domain(id: u64)`（域销毁时清掉它的邮箱行，槽位随域 id 复用）
- `send(to: u64, tag: u64, payload: &[u8]) -> bool`（非阻塞）
- `deliver(from: u64, to: u64, tag: u64, payload: &[u8]) -> bool`（内核内部投递，绕过能力检查，用于缺页等异常转发）
- `receive() -> Message`（阻塞，记录回复目标供 `reply` 使用）
- `call(to: u64, tag: u64, payload: &[u8]) -> Message`（同步调用：发送请求 + 阻塞等回复）
- `wake_one(key: u64)`（把第一个 `wait_on == key` 的阻塞任务置回就绪；**域销毁**与**按键到达**都靠它）
- `reply(tag: u64, payload: &[u8]) -> bool`（回复最近一次 `receive` 到的调用者）
- `PAYLOAD_LEN = 96`（VFS 请求要把绝对路径整条装进 payload），邮箱容量 `MAILBOX_CAP = 16`
- `Message { from, to, tag, payload }`（`#[repr(C)]`，与用户态同布局）

### 能力系统（[kernel/src/cap.rs](../../kernel/src/cap.rs)）

- `init(domain_count: usize)`
- `has(domain: u64, cap: Capability) -> bool`
- `grant(domain: u64, cap: Capability) -> bool`
- `revoke(domain: u64, cap: Capability) -> bool`
- `grant` / `revoke` 保存并恢复中断使能状态，避免 boot 期（IF=0）被提前开中断。
- `Capability::SendTo(u64)` / `Capability::MapInto(u64)` / `Capability::Irq(u8)` / `Capability::Mmio(u64)` / `Capability::IoPort(u16, u16)` / `Capability::Spawn` / `Capability::Fb` / `Capability::Identity`，每域 `CAP_SLOTS = 32`（自测域 app 要把 fat32/mount/tmpfs/mfs/ext2/exfat/block/echo/gfx 的 `SendTo`+`MapInto` 全授一遍，16 个槽不够 —— 槽满时 `grant` 会打印 `[WARN] capability table full: grant dropped`）
- `Spawn`（E1）无参数 —— 它就是「可以造进程」这张凭证：`SYS_SPAWN_ELF` 建新域 + 载入镜像 + 起任务全靠它。默认不授予，引导期只给自测域（将来给 shell / init）。`SYS_CAP_SEND` 的 `kind` 相应加 `4=CAP_KIND_SPAWN`（`arg` 忽略）。
- `Fb`（G1 图形子系统）无参数 —— 「可访问帧缓冲」这张凭证：`SYS_FB_INFO` / `SYS_FB_MAP` / `SYS_FB_TAKEOVER` 全靠它。`Mmio` 按页对齐基址**逐页**匹配（设备 BAR 一页一条），而帧缓冲是整块（可达上千页），逐页授权塞不下有限的能力槽（`CAP_SLOTS`），故单列一类。引导期只给 `gfx_srv`（域 15）；`kind` 加 `5=CAP_KIND_FB`（`arg` 忽略）。
- `IoPort(u16, u16)`（**D0**）—— 端口区间 `[base, base + len)` 的访问凭证（`SYS_PORT_IN8/IN16/OUT8/OUT16`）。端口是**纯平坦地址空间**（没有 MMIO 那种页基址），故按**半开区间**授权而不是逐页：引导期给 `block_srv` `0x1F0..0x1F8`（IDE PIO 回退路径）、`mfs_srv` / `exfat_srv` `0x70..0x72`（CMOS RTC 时间戳）。匹配走 [`has_port(domain, port)`](../../kernel/src/cap.rs)（区间匹配，与 `has` 的精确匹配不同）。**D0 之前端口 syscall 无门禁**，任何域都能读写任意端口。`kind` 加 `6=CAP_KIND_IO_PORT`，`arg = (base << 16) | len`。
- `init(domain_count)` / **`add_domain(id: u64)`**（运行时经 `SYS_SPAWN_ELF` 建新域时按 id 补一行空槽；新域**零能力**，与 `init` 同理按域 id 索引，故必须在 `domain::create()` 之后调用）/ **`remove_domain(id: u64)`**（域销毁时清掉该域的能力行与句柄行，槽位随域 id 复用）
- **「能力即句柄」句柄表**：`handle_issue(domain, obj) -> u64` / `handle_lookup(domain, handle) -> Option<u64>` / `handle_drop(domain, handle) -> bool`，每域 `HANDLE_SLOTS = 32`。槽内存放**不透明**对象标识（微内核不解释其含义，libvfs 传 `(服务域 << 32) | 服务内 fd`），由 `SYS_CAP_ISSUE`/`SYS_CAP_LOOKUP`/`SYS_CAP_DROP` 暴露给用户态。
- **能力随 IPC 传递**（`SYS_HANDLE_SEND`/`SYS_CAP_SEND`）两条路径，语义刻意不同：
  - `handle_move(from, to, handle) -> u64`：**移动**。先取出源槽对象、再在目标域找空槽；目标槽满则**回滚**（对象放回原槽），故失败时不会出现「两边都没有」。移走后源域该句柄立即失效 —— 「能力是唯一凭证」，同一份能力同一时刻只属于一个域。这是 fd 传递要的语义（交出 fd 后自己不再持有）。
  - `delegate(from, to, cap) -> bool`：**复制**。`from` 必须自己持有 `cap`（**不允许放大** —— 没有的能力给不出去，这是能力模型的根）；检查与写入在同一把锁内完成，避免「检查后被抢先」。`to` 已持有该能力时幂等返回成功且不占新槽（否则重复委派会把 16 个槽位耗光）。
  - 两者都要求调用方持有 `SendTo(to)`：`delegate` 上是双层校验（外层管「能不能给对方」，内层管「东西是不是我的」）；`handle_move` 上是防 DoS（否则任何域都能把对象灌进别的域的 32 个句柄槽）。
  - `decode(kind, arg) -> Option<Capability>`：把 syscall 的两个整数还原成 `Capability`，并对 `arg` 做与该能力使用点一致的校验（`Irq` 是 u8、`Mmio` 必须页对齐、`IoPort` 用 `(base << 16) | len` 且要求 `len != 0` 与区间不越界），否则可以造出永远匹配不上的能力，白占对方槽位。

### 分页器（[kernel/src/pager.rs](../../kernel/src/pager.rs)）

- `init(domain_count: usize, pager_domain: u64)`（每域统一登记 `pager_domain` 为其分页器；**运行时**建的新域用 `add_domain(id, pager_domain)` 按 id 补一行 —— 新域的分页器 = 加载它的那个域，loader 自然是该程序的缺页后端）
- `add_domain(id, pager_domain)` / `remove_domain(id)`（域销毁时摘掉登记，`PAGERS` 表项置 `None`）
- `of(domain: u64) -> Option<u64>`（查询某域的分页器域 id；该域不存在 / 已销毁 / 无分页器时为 `None` —— 缺页处理器据此**停下来**而不能无限重试）
- `deliver_fault(pager: u64, info: PageFaultInfo)`（把缺页信息序列化进 IPC 消息 payload，经 `ipc::deliver` 投递并 `wake_one` 分页器）
- `PageFaultInfo { fault_domain, fault_addr, error_code }`（`#[repr(C)]`，24 字节，与用户态同布局）
- `FAULT_TAG`（缺页消息 tag 标记，区分普通 IPC）

缺页流程：`page_fault_handler` 读 CR2 → `deliver_fault`（投递 IPC 消息到分页器邮箱）→ `block_current(fault_domain)`；分页器经 `SYS_RECV` 取消息、从 payload 解出 `PageFaultInfo` → `SYS_MAP_ANON` 映射零帧 → `SYS_PAGE_FAULT_REPLY` 唤醒缺页域（回复目标由 `receive` 记录）。

### IRQ 转发（[kernel/src/irq.rs](../../kernel/src/irq.rs)）

- `register(irq: u8, domain: u64)`（登记某域为 PIC `irq` 的驱动域；调用者须先通过 `SYS_REGISTER_IRQ` 校验 `Capability::Irq(irq)`）
- `dispatch(irq: u8, data: u64)`（把中断数据作为 IPC 消息 tag 转发给注册域；从 IRQ 处理器 IF=0 调用，非阻塞、不改变中断位）
- 最多支持 16 个 PIC IRQ（master 8 + slave 8）；`HANDLERS` 为 `[Option<u64>; 16]`。
- `remove_domain(domain)`（**域销毁时调用**：把「PIC IRQ 注册 + MSI 向量注册 + 等待掩码」三处一起摘干净，槽位随域 id 复用，新域不会顶着旧注册）
- **MSI/MSI-X 向量**（阶段 39/40/41）走另一条路：`register_vector(vector, domain)` / `is_registered_by(vector, domain)` / `set_pending(vector)` / `set_any_mask(domain, mask)` / `clear_any_mask(domain)` / `take_pending_any(mask, domain) -> Option<u8>`。
  - 向量处理器置一个「待处理位」并**唤醒**等在**掩码**上的域，**不投 IPC**：那个邮箱同时也是驱动收请求的邮箱，拉取即消费，还会改写内核记录的回复目标，`reply` 会投错域。驱动改用 `SYS_IRQ_POLL` 取位 / `SYS_IRQ_WAIT` 阻塞等。
  - `VECTORS`/`PENDING` 均为 `[…; 256]`，以向量号为下标；`take_pending_any` 遍历掩码里的位、**只取自己注册的那个**并同时校验注册者，别的域读不到别人的中断。`ANY_MASK` 是 `[u64; ANY_MAX_DOMAINS]`（`ANY_MAX_DOMAINS = 64`），按**域**存「正在等的向量掩码」—— 一个域同时只有一个等待者，故域即等待身份。
  - `set_pending` 置位后在短持 `ANY_MASK` 内算出「掩码含该向量」的域，**放锁后再**逐个 `wake_one(irq_wait_token(domain))`（先 `VECTORS`、再 `PENDING`、再 `ANY_MASK`、最后调度器）：调度器的锁在关中断下被多处持有，不能与 IRQ 的锁形成嵌套。

「中断即 IPC」模型：硬件 IRQ 处理器读设备数据（如键盘 scancode）→ `irq::dispatch` 投递到驱动域邮箱 → 驱动域循环 `SYS_RECV` 接收并处理，再 `send_eoi`。

### LAPIC 最小支撑（[kernel/src/arch/apic.rs](../../kernel/src/arch/apic.rs)）

MSI/MSI-X 的物理形式是**设备向 LAPIC 的「中断消息」地址写一条消息**（`0xFEE0_0000 | (apic_id << 12)`，数据里带向量），没有 LAPIC 就永远收不到。`apic::init()` 只做必需的最小集：

- `IA32_APIC_BASE`(MSR `0x1B`)：取基址并确保 bit11（EN）置位；`SVR`(base+0xF0) 置软使能 + 伪中断向量 `0xFF`；`TPR`(base+0x80) 置 0。
- `LVT0`(base+0x350) 必须是「投递模式 ExtINT + 不屏蔽」：LAPIC 一旦使能，8259A 的 PIC 中断改由 LINT0 以 ExtINT 透传，KVM 正是据此判断「PIC 中断还要不要投」（`kvm_apic_accept_pic_intr`），LVT0 被屏蔽则时钟/键盘立刻失效。故只在它不满足时改写，从不覆盖固件已设好的值。
- `eoi()`：MSI 向量处理器结束时写 `base+0xB0`；ExtINT 透传来的中断不经 LAPIC 的 ISR，仍由 `pic::send_eoi()` 收尾。

### ACPI / DMAR 探测（[kernel/src/arch/acpi.rs](../../kernel/src/arch/acpi.rs)，E1a）

内核此前**完全不碰 ACPI**（LAPIC / PCI 都走固定的经典地址与配置端口）。E1a 引入第一条 ACPI 路径：**RSDP → XSDT/RSDT → DMAR**（Intel VT-d 能力表），为 E1b/E1c 建 DMA 重映射域取证。

- **RSDP 来源**：引导器在 `exit_boot_services` **之前**从 UEFI 配置表取（优先 `ACPI2_GUID` —— 带 XSDT 指针，退 `ACPI_GUID`），经 `BootInfo.rsdp_addr`（version ≥ 4）交给内核 —— 之后配置表就失效了。启动盘位置（`boot_disk_*`）同理由引导器在退出前取好，布局版本为 5。
- **解析**：`probe_dmar() -> DmarSummary`。RSDP 前 20 字节自校验和；`revision >= 2` 走 XSDT（每项 8 字节），否则 RSDT（每项 4 字节）；逐项比签名找 `DMAR`。
- **DMAR 体**：固定部分 **48 字节**（ACPI 表头 36 + `Host Address Width` 1 + `Flags` 1 + `Reserved` 10），之后是重映射结构（`type u16 / length u16 / …`）：0=DRHD、1=RMRR、2=ATSR、3=SATC。DRHD 专属头 16 字节（`flags` bit0 = `INCLUDE_PCI_ALL` / `segment` / `reg_base`），其后每 8 字节一个设备范围条目。⚠️ 结构从 **48** 起而非 36 —— 漏掉那 12 字节会把 `Host Address Width` 当成 `type`，表现为"表找到了但 DRHD/RMRR 全 0"。
- **安全**：所有物理访问前过 `paging::is_identity_mapped`（RSDP/XSDT/DMAR 都在低 4 GiB）；ACPI 页是 `ACPI_RECLAIM`，不在帧分配器空闲池 → 读到的切片可当 `'static`（与 `service_modules` 同理）。畸形表只降级、不 panic；纯函数 `parse_dmar` / `checksum_ok` 有单测（合成表 + 畸形表）。
- **取证**：固件无 `intel-iommu` → `[OK] no ACPI DMAR (no IOMMU), VT-d disabled`；`-device intel-iommu` → `[OK] ACPI DMAR found: len=128 aw=47 drhd=1 rmrr=0 checksum=ok` + `[OK]   DRHD[0] base=0x00000000FED90000 segment=0 include_pci_all=no scopes=8`。

### 真机收尾（2026-11-04）

第一轮真机（笔记本 + USB 启动盘）跑通后补的一组地面能力，全部有 QEMU 取证：

- **启动盘限制**：见 BootInfo version 5。`SAFE` 变体在 Stage 4.5 只保留启动盘链上的块控制器；普通构建不裁剪（否则 QEMU 回归里并列的 NVMe / virtio-blk / AHCI 会被一起隐藏）。
- **多 xHCI 控制器 + USB HID 键盘**：内核按 class `0C:03:30` 逐个 `device::grant_slot()`（最多 `DEVICE_MULTI_SLOTS = 16` 台），`xhci_srv` 逐台探测、每台控制器最多保留 2 个 slot（存储 + HID）；HID boot keyboard 配置 Interrupt IN 端点（EP Type 7）、`SET_PROTOCOL(boot)`，按 8 字节报告的新按键注入内核键队列（`SYS_KEY_PUSH`）。
- **PS/2 探测**：`keyboard::init()` 先读 `0x64` 状态端口，`0xFF` 判定 i8042 不存在并打印 `[!!] PS/2 (i8042) not present …`，不再在初始化等待循环里死等（真机只有 USB 键盘时必需）。
- **ACPI 关机 / 重启**：`arch::acpi::poweroff()` 从 FADT 取 `PM1a/PM1b_CNT_BLK`、从 DSDT `_S5` 包取 `SLP_TYP`（QEMU 为 0、多数真机为 5），读-改-写 PM1 控制块；`reboot()` 走 i8042 `0xFE` → `0xCF9` → 三重故障。对应 `SYS_POWEROFF(61)` / `SYS_REBOOT(62)`，只授给持 `Capability::Spawn` 的可信域（shell）。
- **诊断**：`init` 对每个被监督域做连续失败预算（4 次后 `giving up`）；`kbd` 打印 `waiting for scancodes` / `first scancode received`；`dmesg` 支持 `-d/-a/-g/path` 与行边界 `Ctrl+C` 中止（`SYS_KEY_TRY_READ(63)`）。

### 用户态运行库 libmorion（[user/libmorion](../../user/libmorion)）

所有用户程序共用的"运行时"（crate 名 `morion`），相当于 crt0 + libc 的最小子集：

- `syscall`：syscall 封装（`sys_*`）+ 终端打印（`print` / `println` / `print_u64` / `print_hex` / `flush`）
  + `domain_id()`（`_start` 记下的本域 id）。
- `vfs`：libvfs（fd / 挂载路由 / 能力句柄守卫）—— 原 `user/src/vfs.rs`，除路径外无改动。
- `exec`：`spawn_file(path) -> Option<u64>`（见下）。
- `net`：libnetv（UDP/TCP socket + DNS 最小解析 + 端口能力登记，经 IPC 调 `netstack_srv`；负载走**按域派生**的共享页）—— 见「网络（用户态协议栈 + 网卡驱动）」段。
- **入口与 panic**：`_start(domain_id)`（放 `.text._start`，链接脚本排在镜像最前端，`ENTRY(_start)`）
  调程序定义的 `morion_main(domain_id)`，返回即 `sys_exit()`；`#[panic_handler]` 打印一行后退出。
  程序**不要再自己定义**这两个（重复定义会链接冲突）。
- 库**不传链接参数**：`-T user/linker.ld` 与 `-nostdlib` 由每个程序的 `build.rs` 声明。

`exec::spawn_file(path)` 的链路：`vfs::open` → 分块读进本域内存 → `SYS_SPAWN_ELF`。

两个实现细节值得记：

1. **经一页"中转页"而不是直接读进暂存区**：文件服务是把数据写进调用方指定的那一页（同地址共享），
   若让每个暂存页都共享出去，一个几百 KB 的程序就要占几十个内核共享帧槽位（`frame_allocator`
   只有 64 个）；这里只用一页反复中转 + 本域内 `memcpy`，共享帧表只占 1 个槽位。
2. **对同一 (页, 域) 只能 `share_page` 一次**（重复映射会撞内核 `map_user_page` 的
   `PageAlreadyMapped` panic），故用一张按域 id 置位的位图记住已共享过谁；`sys_alloc_page`
   同理要用 `sys_virt_to_phys != 0` 先判断"已映射"，否则第二次 `run` 会 panic。

### 用户态设备驱动公共库 libdevice（[user/libdevice](../../user/libdevice)，D2 / D2b）

驱动**不感知自己被谁包裹**的那部分底座：服务形态（`block_srv` 对外暴露 IPC）与直通形态
（飞地应用直接 MMIO/DMA）都链接它。当前四个模块：

- `grant`：`DeviceGrant`（与内核 `device.rs` 逐字段对齐的 `#[repr(C)]` 结构）+ `DEVICE_CFG_VADDR`
  / `DEVICE_GRANT_MAGIC` + `DeviceGrant::load()` / `is_valid()` / `page()` —— 各驱动不再各抄一份。
- `mmio`：`rd8/16/32/64`、`wr8/16/32/64`（易失 MMIO/DMA 读写）+ `fence()`（写序栅栏）。
- `msix`：`write_table_entry(grant, entry, vector)` —— 写 MSI-X 表项（表所在 BAR 由内核非缓存映射；
  配置空间写仍留在内核，写完后调 `SYS_MSIX_ENABLE`）。
- `virtio`（**D2b**）：virtio **modern（PCI transport）传输层 + vring 原语** —— `discover_caps`
  （遍历能力链表解出 common/notify/ISR/device 四个区域）、`Caps`（common cfg 寄存器读写 + `reset`/
  `negotiate`/`failed`/`driver_ok`/`notify`/`read_isr`/`set_config_msix`）、`zero_page`、`setup_queue`、
  `Vq`（`set_desc`/`avail_push`/`kick`/`used_idx`/`used_elem`）。`net_srv` 与 `virtio_blk_srv` 共用。
  `discover_caps` 把「读 PCI 配置空间」做成**参数**（`Fn(u32) -> u32`）而非依赖 `morion`，本库因此
  仍是**零依赖** —— 飞地直通形态（E3）原样复用。

> 只抽「**所有 virtio 设备都一样**」的那层；**设备语义**（网卡的包头/ARP、块设备的请求链）仍在
> 各自驱动里。NVMe 的队列/协议状态机也仍未抽（等 E3 飞地这个第二消费者，避免过早设计接口）。

### 通用驱动模型 libdevmodel 与三个可覆盖驱动（[user/libdevmodel](../../user/libdevmodel)、[user/drivers](../../user/drivers)）

`libdevmodel` 是「通用驱动 ↔ 厂商专有驱动」的契约层，**零依赖**（不依赖 `libdevice` / `morion`）：

- `device`：归一化设备描述（PCI 地址 / 厂商型号 / 类别）；
- `driver`：`Driver` trait（probe / init / shutdown）与 `DriverError`；
- `ops`：能力接口 `AudioOps`（`AudioFormat` / 播放 / drain）、`InputOps`（事件队列）、`WlanOps`
  （`LinkState` / `Ssid` / `BssEntry` / 扫描 / 关联）；
- `registry`：`Registry::register_override()` —— 厂商驱动按优先级注册后，服务层只认能力接口，
  **不需要改服务或 IPC 契约**。

三个通用驱动：

| 驱动 | 覆盖内容 | 服务接入 |
| --- | --- | --- |
| [`hda`](../../user/drivers/hda) | 通用 Intel/AMD HDA 控制器（CORB/RIRB + 立即命令回退）、通用 codec 发现、BDL 播放；26 款 codec / 19 款控制器芯片表 | `hda_srv`（域 27），QEMU `intel-hda` 实测 `drain=ok` |
| [`input`](../../user/drivers/input) | PS/2 鼠标（3/4 字节包、`GET_ID` 设备类型）、I2C-HID 触摸板协议与厂商表 | 并入 `kbd`（i8042 单一所有者） |
| [`wlan`](../../user/drivers/wlan) | station 状态机、固件下载契约、扫描缓存、24 款无线芯片 PCI ID 表 + 厂商注册槽 | `wifi_srv`（域 25，当前 `NoRadioHw` 空后端） |

### 文件服务与挂载层（用户态）

文件系统全部位于用户态，经 libvfs 统一接入（见 [user/libmorion/src/vfs.rs](../../user/libmorion/src/vfs.rs)）。

- 域布局（[kernel/src/main.rs](../../kernel/src/main.rs)）：`5 block_srv / 6 fat32_srv / 7 app / 8 shell / 9 mount_srv / 10 tmpfs_srv / 11 mfs_srv / 12 ext2_srv / 13 exfat_srv / 14 init / 15 gfx_srv / 16 net_srv / 17 virtio_blk_srv / 18 ahci_srv / 19 xhci_srv / 20 iso9660_srv / 21 netstack_srv / 22 e1000e_srv / 23 httpd_srv / 24 e1000_srv / 25 wifi_srv / 26 r8169_srv / 27 hda_srv`（共 28 个域；`ipc::init`/`cap::init`/`pager::init` 一律按 `domain::BOOT_DOMAINS` 取数，避免"建域数 ≠ 表长度"导致按下标访问越界）。

### 网络（用户态协议栈 + 网卡驱动，N5–N9 / DRV-A/B）

三层分离：**应用 → libnetv → `netstack_srv`（域 21，协议栈 + socket 服务）→ 帧级 IPC → 网卡驱动**（`net_srv` 域 16 = virtio-net / `e1000e_srv` 域 22 = e1000e / `e1000_srv` 域 24 = e1000-82540EM）。协议栈**不认识具体网卡**（按内核写入的只读 **NIC 表**条目索引收发裸以太帧，DRV-A），驱动**不含 IP/TCP 语义**。

- 客户端库 [`morion::net`](../../user/libmorion/src/net.rs)（libnetv）：`socket`/`socket_on(nic)`/`bind`/`sendto`/`recvfrom`/`close`（UDP）；`sendto6`/`v4_mapped`（V6.4：双栈 UDP，目的 IPv6 走共享页前 16 字节）；`tcp_socket`/`tcp_bind`/`tcp_connect`/`tcp_send`/`tcp_recv`/`tcp_close`（TCP 客户端）；`tcp_listen(port)`/`tcp_accept(listener)`（TCP 服务端）；`getaddrinfo`（最小 A 记录解析，走 UDP 53 到 slirp DNS `10.0.2.3`）；`getaddrinfo6`/`resolve`/`IpAddr`（V6.3：DNS AAAA 解析 + 双栈解析，先 A 后 AAAA）；`link_infos`/`LinkInfo`（链路状态快照）；`ping4`/`ping6`（ICMP/ICMPv6 echo）；`parse_ipv4`/`parse_ipv6`（地址字面量解析）；`ip4(a,b,c,d)`。
- **端口能力门禁（方案 A）**：`Capability::Net(lo,hi)`（闭区间）。`bind`/`tcp_bind`/`tcp_listen` 先经内核 `SYS_NET_BIND(port)` 登记端口归属（内核按该域的 `Net` 能力校验），协议栈再用 `SYS_NET_OWNER(port)` 比对请求来源域 —— 端口归属**不可伪造**。
- **连接归属域**：`TcpConn.owner` 记连接属主（`TSOCKET`/`TLISTEN` 的发起域）；`TBIND/TCONNECT/TSEND/TRECV/TCLOSE` 只能操作**本域**连接，`TACCEPT` 要求监听者属主相符并把被接受的连接归属转给该域。
- socket 服务协议（[common.rs](../../user/srv/src/common.rs) 的 `NETS_REQ_TAG = "NSTK"` + `NETS_OP_*`）：`SOCKET=0 / BIND=1 / SENDTO=2 / RECVFROM=3 / CLOSE=4 / TSOCKET=5 / TBIND=6 / TCONNECT=7 / TSEND=8 / TRECV=9 / TCLOSE=10 / TLISTEN=11 / TACCEPT=12 / SENDTO6=13 / NETINFO=14 / PING4=15 / PING6=16`；请求结构 `NetSReq{op,sock,port,addr,len,buf}`，负载经共享页 `buf` 同址传递。`NETINFO` 把 `NetLinkInfo{nic,kind,up,v4,gw4,mac,v6_up,v6,v6_gw}` 数组写进共享页（`sock=u64::MAX` 取全部）；`PING4` 用 `addr` 传目的 IPv4、`PING6` 用 `buf[0..16]` 传目的 IPv6（协议栈内同步构造 ICMP/ICMPv6 echo 并有界等应答）。
- **NIC 表（DRV-A）**：内核探测完网卡后把 `NicTable{magic,count,entries[NicEntry{domain,io_vaddr,kind}]}` 写进只读页 `NIC_TABLE_VADDR = USER_SPACE_BASE + 0x85_0000`（`kernel/src/net.rs`）；kind = 1 virtio-net / 2 e1000e / 3 e1000。`netstack_srv` 启动读表建 `Link[]`（`nics` 运行期值），加网卡只需内核往表里追加一条（DRV-B 的 e1000 即如此接入，协议栈未改一字）。
- 帧级 IPC（[common.rs](../../user/srv/src/common.rs) 的 `NET_REQ_TAG = "NETW"`）：`NET_OP_TX=0 / NET_OP_RX=1 / NET_OP_INFO=2`，帧在共享页里（`NET_FRAME_MAX = 2048`）；`net_srv` 面向 **virtio-net modern** 时每帧前置 **12 字节 virtio-net 头**（协议栈交来的是裸以太帧）。
- **`httpd_srv`（域 23，N8.2 拆分）**：客户机内建 HTTP 服务从 `netstack_srv` 的**内建实现**拆成**独立服务域** —— 内核授 `SendTo/MapInto(netstack_srv)` + `Net(80,80)`；`tcp_listen(80)` + `tcp_accept` 循环回固定响应（`hello from morion-guest-httpd`）。app 的 `NET13` 与 shell 的 `wget` 仍连 `10.0.2.15:80`，行为不变。
- 应用面自测标记（[app.rs](../../user/srv/src/app.rs)）：`NET5 udp socket` / `NET11 udp via e1000e (nic1)` / `NET21 udp via e1000 (nic2)` / `NET12 tcp client` / `NET8 dns` / `NET19 dns AAAA` / `NET13 http` / `NET20 udp6 socket` / `NET22 net status`（链路状态）/ `NET23 ping`（ICMP echo 网关）/ `NET24 ping6`（ICMPv6 echo 路由器）/ `NET25 wifi abstraction`（无线抽象层），汇总行 `NET7 app socket OK (udp + nic1 + tcp + dns + dns6 + http + udp6 + netinfo + ping + wifi)`；驱动/栈侧：`NET1 virtio-net` / `NET2 ipv4/icmp` / `NET3 dhcp` / `NET4 tcp` / `NET6 tcp conn` / `NET9 e1000e` / `NET15 e1000(82540EM)` / `NET16 ipv6 slaac+ndp` / `NET17 icmpv6/udp6` / `NET18 tcp6`。
- **无线抽象层（W1，plan-net-v6 §3.4）**：QEMU 无 802.11 设备，真机需 vfio 直通 + 固件（`.ucode`）加载 + 完整 802.11/WPA 栈（体量≈一个子系统），故本轮**只备抽象**：① [common.rs](../../user/srv/src/common.rs) 固化 **L2 链路接口**契约（就是 `NET_REQ_TX/RX/INFO`，上层只见「一条以太链路」、**不知 L2 种类**）；② 新增 `wifi_srv`（域 25，**无设备**）定义「无线 station **关联成功后**以 `NIC_KIND_WIFI` 注册为 NIC 表里一条普通 `Link`」的模型（抽象层不注册）；③ 控制面 IPC 契约 `WIFI_REQ_TAG="WIFI"` + `WIFI_OP_STATUS=0/SCAN=1/ASSOC=2/DISCONNECT=3`（`WifiReq/WifiStatus/WifiBss`），本轮**空实现**（无 radio：status 报 `radio=0`、scan 返 0 条、assoc 返 0）。客户端库 `morion::wifi`（`status/scan/assoc/disconnect`，控制面共享页 `USER_BASE + 0xA0_0000 + domain_id*4 KiB`）；shell 加 `wifi [status|scan|connect <ssid> [psk]]`。取证 `WIFI0 wifi_srv up (abstraction only: no radio, no firmware)` + `app: NET25 wifi abstraction OK`。真机接入时**只换 radio 后端**，L2 / 控制面契约不变。

### 服务监督者 init（E3c）

`user/srv/src/init.rs`（域 14）补上"服务实例退出后没人管"这一环：

- **巡检**：每 40 ms 对一批长期驻留的服务域问一次 `SYS_DOMAIN_ALIVE`（不设内核回调 —— 内核只需要机制，不需要认识"服务"这个用户态概念）。
- **重启（两个镜像来源）**：发现某个域没有存活任务，**先试引导模块内存镜像**（`SYS_SPAWN_ELF_MODULE(43)`，内核按域号从 E3b 的模块表取，**不依赖磁盘**）；不可用时再回退到 FAT32 根卷的 `/system/services/<name>.elf`（`SYS_SPAWN_ELF_AT(41)`）。两条路都**原地**拉起 —— 域号不变，故 libvfs 里写死的 `FAT32_DOMAIN=6` 那类 ABI 全部照旧；日志会打印来源（`, from memory)` / `, from disk)`）。
- **监督范围**：`pager / echo / kbd / fat32_srv / mount_srv / tmpfs_srv / mfs_srv / ext2_srv / exfat_srv / gfx_srv / net_srv / netstack_srv / e1000e_srv / httpd_srv / e1000_srv / wifi_srv`（16 个；`netstack_srv`(21) / `e1000e_srv`(22) 于 N6/N9 纳入，`httpd_srv`(23) 于 N8.2 拆分时纳入，`e1000_srv`(24) 于 DRV-B 纳入，`wifi_srv`(25) 于 W1 纳入）。内存镜像这条路让**文件服务本身**（fat32/mfs）也可被重启，解掉"读盘要靠文件服务、文件服务死了没法自救"的鸡生蛋问题。**gfx_srv(15) 于 G6 纳入**（原与 block_srv 同理被排除）：前提是 ① 帧缓冲已登记为内核保留区间（`frame_allocator::pin_range`），`domain::reset` 不再误放显存；② 客户端在服务重启后**重建共享会话**（`morion::gfx` 重发 `SYS_SHARE_PAGE`）且 `ipc::call` 不再永久挂起 —— 见本文件「图形服务 gfx_srv」的 G6 段与 [roadmap-gfx.md](roadmap-gfx.md)。仍刻意不含：**block_srv(5)**（内核为它映射了 NVMe 配置页与 DMA 帧，`domain::reset` 会把这些物理帧还给帧分配器 —— 帧缓冲那类保留帧现在挡住了，但 NVMe 的**内核侧映射**还未登记，纳入前仍要先做这件事）、**virtio_blk_srv(17)**（与 block_srv 同理：内核经 `device::grant` 为它映射了 BAR 窗口 + 连续 DMA 帧，这些映射/帧未登记为保留，`reset` 会误回收；驱动本身长驻不退出，无需监督）与**按设计会正常退出**的 sender / receiver / app / shell（监督它们等于无休止重启）。
- **自测 FS-29**（[user/srv/src/app.rs](../../user/srv/src/app.rs)）：app 用 `sys_send(3, ECHO_QUIT_TAG)` 让 echo 自己 `SYS_EXIT` → 断言域 3 一度"没有存活任务" → 等 init 拉起来 → 断言**域号仍是 3**、能正常回显（`call` 得 `tag+1`）、存活域数不变。
- **注意**：`SYS_SPAWN_ELF_AT` / `SYS_SPAWN_ELF_MODULE` 只允许"重启"（目标无存活任务），不允许"抢占"；重启用的是 `domain::reset`（清用户地址空间、保留域与它的分页器/能力注册），不是 `domain::destroy`（那会把域号一起交还）。
- **libvfs 路由**：每个路径操作先经 `mount_lookup(path)` 向 `mount_srv` 查询，回复打包为 `[63:40] 卷编码 | [39:32] 服务域 | [31:0] 挂载点前缀长度`（**M1b** 起含卷编码：0 = 该服务的默认卷，否则 = 卷号 + 1）；`route()` 去掉挂载前缀得到子路径，并把**卷编码写进请求 tag 的高 32 位**（tag 正文仍是 4 字节 ASCII，服务端用 `vfs::tag_body` 剥掉高位 —— 路径类请求因此天然带上目标卷，不必给每个请求结构体加字段）。
- **对外 fd 编码**：`[63:48] 能力句柄 | [47:32] 服务域 | [31:0] 服务内 fd`。`open`/`creat` 成功后向内核申请句柄（`SYS_CAP_ISSUE`）并编进高位；`read`/`write`/`readdir` 先经 `cap_guard`（`SYS_CAP_LOOKUP` 校验句柄有效且对象标识与 fd 一致）再下发；`close` 撤销句柄（`SYS_CAP_DROP`）。句柄被撤销后该 fd 上的任何 I/O 都失败——这就是「能力即句柄」的执行点。
- **mount_srv**：维护「挂载点前缀 → 服务域 + 卷编码」表，组件边界敏感的最长前缀匹配（`/tmpfoo` 不匹配 `/tmp`）。表是**运行时可变的**：`mount_main` 启动时写入引导默认项 `/ → fat32_srv(6)`、`/tmp → tmpfs_srv(10)`、`/mfs → mfs_srv(11)`、`/ext2 → ext2_srv(12)`、`/usb → exfat_srv(13)`（卷编码 0 = 各服务的默认卷），此后任何服务都可经 `MNTA`/`MNTD` 在运行时挂载/卸载。表容量 `MOUNT_MAX = 16`（**M1b 起**由 8 提到 16：引导默认项 5 个 + 每个文件服务上报的额外卷各占一个，插一块两分区的 U 盘就会把 8 个槽用满，届时连 `MNTA` 自动分配的 `/mnt<N>` 都拿不到槽位）。`MNTA` payload 为 `MountReq { domain u64, prefix [u8; 24] }`：前缀为空则 mount_srv 自动分配最小的空闲 `/mnt<N>`，回复挂载槽位号（1 起）；`MNTD` payload 为前缀，回复 1/`u64::MAX`，根 `/` 不可卸载。**M1b 额外卷**：新增 tag `MNTV`（`MountVolReq { domain u64, vol u64 }`）—— 文件服务把它**自己那类**的额外卷上报给 mount_srv，后者自动挂到 `/usb<卷号>`（卷号 = block_srv 卷表里的 id），并把 `enc_of_vol(vol) = vol + 1` 记进该项；重复上报是幂等的（同域同卷返回既有槽位号）。启动期会打印 `mount-dbg: /usb4 domain=12 slot=6` 这类诊断行。
- **fat32_srv**：NVMe（回退 IDE PIO）块设备之上的 FAT32 服务，挂载于 `/`。支持**VFAT 长名（LFN）**：`readdir` 拼接 LFN 项（32 字节/项、逻辑逆序、校验和存于 LFN 项偏移 13）并转成 UTF-8 存入 `DirEntry.long`；`open` 先按 8.3 短名精确匹配，失败再按长名（ASCII 大小写不敏感）回退。**只读长名，不生成 LFN 项**（写入仍只写 8.3 短名）。**M1b 大簇 + 多卷**：簇缓冲由「2 页（4 KiB 簇上限）」改为**固定 16 页整簇缓冲**（`FAT32_CLU_VADDR = USER_BASE + 0x20_0000`，目录缓冲与文件缓冲都别名到它），故 `SecPerClus` 最大 128 扇区 = 64 KiB 簇可挂载（`fat_load_bpb` 在挂载期校验 `bytes_per_sector == 512 && 0 < cluster_bytes <= 64 KiB`，不符即拒绝）；服务循环从 tag 高位取卷编码 → 若与 `FAT_BPB_VOL` 不同则**重新载入该卷的 BPB** 并切 `FAT_CUR_VOL`，之后所有 `block_read/write` 都带上当前卷号 —— 即「一个 fd 绑定一个卷，切卷时重解析几何」。**簇分配游标**：`find_free_cluster` 从 `FAT_ALLOC_HINT` 起向后扫描（找到后推进、扫到表尾回绕、换卷时复位到 2），避免每次分配都从簇 2 线性扫整张 FAT —— 否则写大文件是 O(n²) 次 FAT 读。**写路径**支持 `CREAT/WRITE/MKDIR/UNLINK/RMDIR`（**无 truncate**），大文件跨簇写入由 `write_file_range` 逐簇读-改-写 + 扩展时分配新簇挂链（单文件簇链上限 `MAX_CHAIN = 256`）。FS-18 自测覆盖「写 100000 字节跨簇 → 逐簇读回 → UNLINK 释放」。
- **tmpfs_srv**：纯内存文件系统，挂载于 `/tmp`；平铺节点表（绝对路径 → 节点）+ 32 KiB 字节区，名称限定 8.3 短名并转大写。与 fat32 共存，经挂载层拼成统一目录树。
- **mfs_srv**：原创文件系统 MorionFS（**MFS9 格式**，身份模型 Principal + Grant），挂载于 `/mfs`，后端为卷层认领的 MFS 卷（默认 `build/mfs.img`）。4 KiB 块 + 8 字节块头（magic + CRC32）；超级块 A/B 双副本；payload `+256` 起是保留区，其中头 8 字节为**主卷序号**（`MFS_SB_PRIMARY`，u64，0 = 非主卷 —— 见下方「主卷切换」）。**S3a 起空闲位图移出超级块**：块 2/3 是**位图头块**（magic `MFBH`：`gen u64` + `total_blocks u32` + `data_blocks u32` = bb + 各数据块 CRC32 数组），块 `4..4+bb` / `4+bb..4+2bb` 是两份**裸 4096 字节位图数据副本**（无块头），`bb = ceil(total/32768)`，`MFS_DATA_START = 4+2*bb` 之前的块一律强制占用；容量上限因此从内联位图的 30656 块（≈119 MiB）提到 `MFS_MAX_BLOCKS = 1018 × 32768 ≈ 127.25 GiB`。提交出口统一为 **`mfs_bmp_flush()`**（取代 `mfs_write_super`）：gen+1 → 重算全部数据块 CRC → 对两份副本各写**脏区间**位图数据块 + 头块 + 超级块；脏位由 `mfs_bmp_set/clear` 按 `blk/32768` 置位，故只写变动过的区间。**挂载时逐块读位图数据块算 CRC32 与头块数组比对**（要求头块 `gen/total/data_blocks` 与超级块一致；两份都不可用但 SB+itab 有效则 `mfs_rebuild_bitmap()` 全置占用后交给 `mfs_gc` 重建，**不格式化**）。**MFS6 起引入 inode 号间接层**：目录项的 4 字节子字段存 **inode 号**（不再是对象块号），号到块的映射由一棵独立的 COW 树给出 —— 索引块（`MFIX`，1022 槽 → 表块）+ 表块（`MFIT`，1022 槽 → 对象块号）；`ino 0` 为无效/空闲，**根目录恒为 `ino 1`**（根永不改名/删除，故超级块只存 `itab_root`、`ino_count`、`ino_hint`）。索引块内容在内存留一份镜像（查表不读索引块），表块走单条目缓存。**写路径统一走 `mfs_commit_object(ino, buf, magic)`**：COW 对象块 → 更新表槽（COW 表块）→ COW 索引块 → 写超级块。因为父目录条目存的是 ino 且在对象更新时**不变**，MFS5 的「沿祖先链逐级回写」被整体删除 —— **写代价与目录深度无关**。**硬链接**（`LINK`）因此成立：多个目录项指向同一 ino，改文件只动它那一个表槽，所有名字自动看到新内容；`unlink` 是「摘名字」，`nlink` 减到 0 才释放 ino。**内建快照**因此记录 `{gen, itab_root, ino_hint, alloc_next}`（24 字节/条，上限 8，**环形**：满时淘汰最旧一条再写入）—— 必须连**它自己那版 inode 表**一起记，否则回滚后 ino 会翻译到回滚后的对象上；**空间回收**为 mark & sweep：`mfs_gc` 对「当前 + 每个快照」各自用**它自己的表**把 ino 翻成块号并遍历，同时**标记索引块与全部已用表块**（元数据漏标会被回收后重新分配出去），故快照引用的历史块不会被回收（见 `MFS_GC_TAG`）；回收只在请求分派前（低水位 `total/16`）或显式调用时执行，分配失败路径不做回收（避免误判同一次 COW 中已在建、尚未挂到根上的块）。**文件节点**（`MFFL`）：`size`(u64，**MFS8 起**) / `nblocks` + **1005 个直接块指针** + 一级/二级/**三级**间接指针（间接块 magic `MFIN`/`MFI2`/**`MFI3`**，各 1022 个槽位；直接区由 1008 缩到 1005 是为 u64 `size` 与 `ind3` 腾位，`MFS_FILE_RESERVED_OFF` 仍为 4056），单文件上限 = 整卷可用块数（MFS7 起 ≈127.25 GiB；MFS8 起四段映射，块上限 ≈1.07e9，故 4 GiB 不再是天花板），小文件不产生额外 I/O；写路径对「活动间接块」做单次调用内的读-改-COW 缓存（**三级只服务 >4 GiB 文件，走无缓存链路 `mfs_ind_peek3`/`mfs_ind_link3`**）；**空洞按 0 读**（稀疏区段不会读成短读）。**目录**（`MFDI`）用 **ext2 风格变长目录项**：`block(u32)/type(u8)/name_len(u8)/rec_len(u16)/name`，4 字节对齐、按 `rec_len` 串联、删除时把空出长度并给前一条目；名字 ≤255 字节、大小写敏感按字节精确匹配（`mfs_normalize` 只做 `.`/`..`/重复 `/` 规整，不做 8.3 大写化）；节点块（payload +0 为 `ext` 指针、+8 起 40 字节元数据、+48 起为条目区）放不下时挂一个 **`MFXI` 扩展索引块**（1022 个槽位全指向扩展目录块），目录最多 = 1 + 1022 个块。**节点元数据（MFS9）**：40 字节，`rights`(u16，低 8 位属主权利位 / 高 4 位节点类型) / reserved(u16) / `nlink`(u32) / `mtime` / `ctime` / `atime`(u64，Unix 秒 UTC) / **`+32 owner_principal`(u64)**；文件节点放在 inode 尾部保留区，目录节点紧跟 `ext` 之后（`MFS_DIR_HDR` 8 → 48）。时间由用户态直接读 **CMOS RTC**（端口 0x70/0x71，经 `SYS_PORT_IN8/OUT8`）得到；`atime` 不随读更新（否则读路径退化成写路径）。**访问判定**：属主快路径（主体 == `owner_principal` → 用属主权利位）→ 否则查卷级 **GRANT_TABLE**（`MFGT` 块链，24 B 条目 `{ino, principal, rights, flags}`，按 `(ino,principal)` 排序，COW + 随快照回滚，GC 视为可达根）取权利并集；`ADMIN` 覆盖读写删授权；目录穿越逐级要求 `TRAVERSE`，创建要求父目录 `CREATE|WRITE`，删除要求节点 `DELETE` 或父目录 `ADMIN`；`open` 时把有效权利快照进 `MfsFd`。`mode` 高 4 位仍是节点类型（与 ext2 `i_mode` 的 `S_IFMT` 同构，`ls -l` 靠它显示 `d`/`l`/`-`）；**不再有 uid/gid、setuid、sticky，也没有 `chmod/chown`** —— 授权是 `GRNT`/`RVKE`/`GRTS` 三条显式 tag。另有 `TRNC`（truncate：截短释放尾部块、扩展为稀疏）、`RENM`（rename：跨目录，两条路径走调用方共享页，拒绝目录移入自身子孙）、`LINK`（硬链接：同 ino 加一个名字，仅限文件与同一文件服务）、`SYML`（**软链接，M5c**：新节点类型 `MFSL` + 目录项 type 3；目标**内联**在节点 payload 里（`+0 size` = 目标串长度、`+8 起` = 目标字节，元数据仍落在文件布局的尾部保留区）—— 沿用文件布局就是为了让所有元数据函数按 `is_dir = false` 直接复用，不必再加一种类型分支；解析走 `mfs_resolve_ex(canon, follow_leaf)`，**跟随**时把链接分量就地展开成「目标 + 剩余分量」、重新规范化、整条重走（不接着展开点走，因为目标里的 `..` 可能吃掉展开点之前的目录），限深 `MFS_SYMLINK_MAX_DEPTH = 16` 防环、展开超长直接失败；`unlink`/`rmdir`/`rename` 用 `follow_leaf = false`（作用于链接自身），而**中间分量**上的链接两种模式都跟随。**绝对目标是服务命名空间内的路径**：服务只看得见自己那棵子树，客户端 `vfs::symlink_into` 会剥掉同挂载点前缀（`/mfs/a` -> `/a`），**目标不在同一挂载点则直接拒绝创建**（原样存下只会得到一条用户无从分辨的悬空链接）。配套 `RDLK`（`readlink`：不跟随解析到链接自身，把内联的目标串写回调用方共享页，客户端 `vfs::readlink_into` 按挂载前缀**加回**去，故界面看到的是用户输入的原始路径）与 `LSTA`（`lstat`：同 `stat`，但不跟随末段）。GC 里 `MFSL` 按**叶子**处理（目标内联、不引用其它块）—— 漏了这一支会让「只要卷上有软链接，整次回收就放弃」）。空白卷（无 MFS magic）首次挂载自动格式化；**MFS 系但修订 ≠ `MFS9` 一律拒绝挂载**（不自动重格），MFS8 可经 `mfs.migrate [vol]` 显式迁移（旧卷挂载失败时服务进入只处理迁移的降级循环）。**M6c 安全护栏**：自动格式化**仅**允许「卷类型为 `UNKNOWN`（空白待格式化）或 `MFS`」—— 若该卷已被识别为 FAT/ext2/exFAT（非 MFS），mfs_srv 直接放弃挂载并打印 `mfs: refuse to format non-MFS volume`，避免接真机盘时误格式化既有分区。**M7 按卷几何格式化**：首次格式化的总块数由 `mfs_format_total_blocks()` 给出 = `认领到的卷容量 / 8 扇区每块`，夹在 `[MFS_MIN_TOTAL_BLOCKS = 64, MFS_MAX_BLOCKS]` 之间（下限保证放得下两份超级块 + 根目录 + inode 表），卷容量未知（`MFS_VOL_SECTORS == 0`，如 IDE PIO 回退）时退回 `MFS_DEFAULT_TOTAL_BLOCKS` —— **此前无论卷多大都写死 4096 块 = 16 MiB**，整块新盘也只会格出 16 MiB。挂载时另有一条校验：超级块记的总块数若超过该卷实际容量（换镜像 / 卷号认领错 / 卷被缩小过），该副本判为不可用 → 两份都不可用就走格式化（此前只有「不超过 `MFS_MAX_BLOCKS`」这条上界，盘上记着比卷更大的尺寸时会一路读到盘外）。上界由 `MFS_MAX_BLOCKS`（MFS7 起 ≈127.25 GiB = 1018 个位图数据块 × 32768 块）给出；位图已外置到独立数据块，不再受超级块 payload 大小限制。卷表查询收敛为 `vol_find_desc(scratch, vol) -> Option<VolumeDesc>`，`vol_kind_of` / `vol_sectors` 均基于它。**S2 多卷与显式格式化**：mfs_srv 参与额外卷挂载 —— 真盘上可有多块 MFS 卷，`mount_extra_volumes(…, VOL_KIND_MFS, …)` 把非主卷挂到 `/usb<卷号>`。与别的服务不同，MFS 的**内存态只有一份**（位图**页窗口** / `MFS_ITAB_MEM` / 快照表 / 各游标对应**一个**卷），故它按请求切卷：请求 tag 高位的卷编码（fd 类请求则由 `MfsFd.vol` 决定）与 `MFS_CUR_VOL` 不同时先 `mfs_switch_vol` —— 设 `MFS_CUR_VOL`/`MFS_CUR_SECTORS` 后 `mfs_load_state()` 把新卷的超级块（含位图）载回内存。**能这样切的前提是每次改动都随即落盘**（`mfs_itab_set` → `mfs_itab_flush` → `mfs_bmp_flush`），故请求边界上盘上状态总是自洽的。`mfs_load_state` 由 `mfs_mount_or_format` 拆出，**只载入、不格式化**（切卷时若格式化，会把一块暂时读不出的盘直接抹掉，那可能是用户唯一的副本）；`mfs_mount_or_format` = 载得动就载、载不动才格式化。新增 VFS tag `MKFS`（`vfs::mfs_mkfs(vol)`，payload = 卷号，**按卷号而非路径寻址**故不经挂载路由直接发给 mfs_srv）：`mfs_mkfs_volume(vol)` 的护栏是**只接受 `VOL_KIND_MFS` 或 `VOL_KIND_UNKNOWN`**，FAT/exFAT/ext2 分区与不存在的卷号一律拒绝；格式化时临时把 `MFS_CUR_VOL`/`MFS_CUR_SECTORS` 指向目标卷（尺寸按它的真实容量算，复用 M7 的几何路径），结束后切回原卷并 `mfs_load_state()` 重建内存态，成功则把非主卷经 `MNTV` 挂到 `/usb<卷号>`。**主卷切换（S2 补齐）**：`MKFS` 成功时还把该卷标记为**主卷** —— 超级块 payload `+256` 的 `MFS_SB_PRIMARY`（u64，0 = 非主卷）记「现有所有 MFS 卷与它自身的最大序号 + 1」（`mfs_next_primary_serial`，按卷号直读超级块、与已冻结的卷表无关），并随这次格式化提交落盘。认领端由 `mfs_vol_claim` 取代通用 `vol_claim`：**序号最大且 > 0** 的 MFS 卷优先 → 否则卷表里第一个 MFS 卷（老卷/序号全为 0，保持旧行为）→ 都没有则回退约定卷号 1。序号只增、不回写别的卷，单主卷由「最大者胜出」保证，于是「最近一次显式格式化过的卷」稳定地就是**下次启动**的 `/mfs`（本次运行不换挂载点）。标记只由显式的 `mkfs.mfs` / `mfs.primary` 设置 —— 首次挂载的自动格式化**不**认领主卷。`MKFS` 的成功回复由裸 `1` 改为**从盘上回读**的序号（>0；失败仍 `u64::MAX`），回读即标记已落盘的证据（FS-24 据此判定，另断言「重复格式化序号严格变大」与「普通写提交后标记不丢」）。**只改标记入口（`MFS_SETPRIMARY_TAG` / `vfs::mfs_set_primary(vol)`）**：`mkfs.mfs` 换主卷会**擦除**目标卷的文件，故另给一条**不动数据**的路 —— `mfs_set_primary_volume(vol)` 先用 `mfs_sb_probe` 确认目标卷**确实是 MFS**（把 `mfs_primary_of_vol` 拆出 `Option<u64>` 以区分「不是 MFS」与「是 MFS 但序号为 0」；「没有格式化兜底」），再走同一个 `mfs_next_primary_serial` 取号，临时切卷 → `mfs_load_state` → 置 `MFS_PRIMARY_SERIAL` → `mfs_bmp_flush` 提交（位图无脏块，实际只写头块 + 两份超级块）→ 切回原卷并重载。shell 命令 `mfs.primary <卷号>`；新增 FS-25（序号严格大于 mkfs 基线 + 文件逐字节一致 + 非 MFS 卷被拒）。`mfs_build_super` 每次提交都会回写该字段，`mfs_load_state` 每次载入都会读回内存态 —— 少任一处，一次普通写盘就会把标记抹成 0。详情见 [roadmap-fs.md](roadmap-fs.md) 阶段 D「M7」「M8」「S3a」「S3b」与「S2 补齐」。
- **ext2_srv（只读）**：ext2 只读兼容，挂载于 `/ext2`，后端为 NVMe 第三 namespace（`build/ext2.img`，宿主 `mke2fs` 预格式化）。**不写盘、也不自动格式化**——超级块无效即挂载失败（定位是「读既有 Linux 分区」）。解析超级块（@1024，magic `0xEF53`）→ 块大小 / 每组块数与 inode 数 / inode 大小；块组描述符表缓存每组 inode 表起始块；inode `block[15]` 的直接 / 一级 / 二级间接块映射（三级不实现）；目录项 `inode/rec_len/name_len/file_type/name` 顺序遍历。只服务 `OPEN/READ/READDIR/STAT/CLOSE`，写类 tag 一律回 `u64::MAX`。名字按 ext2 语义大小写敏感，精确匹配失败后再做一次 ASCII 大小写不敏感回退。**M1b 多卷**：`Ext2Fd` 记 `vol`；服务循环按 tag 高位卷编码切 `EXT2_CUR_VOL`，与 `EXT2_GEO_VOL` 不同则**重新挂载该卷**（重跑 `ext2_mount`：超级块 → 块组描述符 → inode 表缓存）；同时 `EXT2_MAX_GROUPS` 由 16 提到 **4096**（原值只够 16 MiB 镜像，4096 组 × 8192 块 × 4 KiB 覆盖约 32 GiB 卷），故真机 Linux 分区可挂。详情见 [roadmap-fs.md](roadmap-fs.md) 阶段 C3。
- **exfat_srv**：exFAT 兼容（**M6a 只读 + M6b 读写 + M6c 大容量**），挂载于 `/usb`，后端为 NVMe 第五 namespace（`build/exfat.img`，宿主 `mkfs.exfat` 预格式化）。**不自动格式化**，签名 / boot checksum 不符即挂载失败（`exfat: mount FAILED vol=… stage=…`）。解析主引导区（sector 0，备份在 sector 12，各 12 扇区；`EXFAT   ` 签名 + `0x55AA`）→ `SectorsPerClusterShift`/`FatOffset`/`FatLength`/`ClusterHeapOffset`/`ClusterCount`/`FirstClusterOfRootDirectory` → **boot checksum**（sector 11 低 4 字节，逐字节 `sum = rot(sum) + (sum>>1) + byte`，跳过偏移 106/107/112）→ 系统项 `0x81` 分配位图（1 = 占用，位 `cluster-2`）与 `0x82` upcase 表（`exfat_scan_system_entries` 只校验位图**覆盖面** `bitmap_len*8 >= ClusterCount`，内容**按需读扇区**，不整体载入） → 根目录所在簇必须被位图标为占用（兼作位图解析校验）。FAT 链每簇一个 u32（`0` 空闲 / `>= 0xFFFFFFF8` 链尾），`NoFatChain` 置位时按 `first + i` 连续取簇。目录 `entry set` = `0x85` File + `0xC0` Stream Extension + N×`0xC1` File Name（每条 32 字节、每 `0xC1` 承载 15 个 UTF-16 码元，`0x00` = 本簇余下未使用），set checksum 校验完整性（跳过首项字节 2/3），名字 UTF-16 → UTF-8，时间戳换算为 Unix 秒。**写路径（M6b）**：`CREAT/WRITE/MKDIR/UNLINK/RMDIR/TRUNCATE`；位图分配/释放（**按需 512 B 扇区窗口**：定位 `cluster-2` 所在扇区，切窗时先回写脏窗）、FAT 表项读-改-写（双 FAT 时镜像）、簇链扩展（连续文件先补齐 FAT 链接转成链式）、entry set 构造含 **NameHash**（用 upcase 表：`hash = hash.rotate_right(1) + upcase(c)`，末尾再转一次）与 SetChecksum；名字 UTF-8 → UTF-16（仅 BMP）。**顺序保证无悬空引用**：创建 = 先备簇与数据、最后写目录项；删除 = 先摘目录项、再释放簇。exFAT 无稀疏文件，`TRUNCATE` 扩展会真实分配并清零。⚠️ **扩容时须把链尾簇的 `0x00` 空位填成非 0**（`0x20`）—— exFAT 要求非 0 项不得出现在 `0x00` 之后，否则宿主 `fsck.exfat` 判卷损坏。**M6c 去上限**：集群缓冲依簇大小动态分配（`exfat_bufs_init(spc_pages)`，簇 ≤ 256 KiB = 64 页，占 `+0x11_4000..0x15_3FFF`）；分配位图与 upcase 表改为**按需 512 B 扇区窗口**（不再整体载入内存）；boot checksum 改为逐扇区累加（不依赖连续两页）。由此 32 KiB/128 KiB 大簇、位图 > 4 KiB 的大容量卷（真机 U 盘）均可挂载。**M6c 边界**：只支持 512 B 扇区（`BytesPerSectorShift == 9`）、簇 ≤ 256 KiB（`SectorsPerClusterShift ≤ 9`）；`rename`/`chmod`/`link` 不支持。**M1b 多卷**：`ExfatFd` 记 `vol`；服务循环按 tag 高位卷编码切 `EXFAT_CUR_VOL`，与 `EXFAT_GEO_VOL` 不同则**重新挂载**（重跑 `exfat_mount`，并把 `EXFAT_ALLOC_HINT` 复位为 2）；集群缓冲经 `exfat_bufs_init(spc_pages)` **只补足差额页**（已分配页数记在 `EXFAT_BUFS_PAGES`，换到簇更小的卷时不必回收也不会重复 `sys_alloc_page`）。详情见 [roadmap-fs.md](roadmap-fs.md) 阶段 D「M6a / M6b / M6c」。
- **block_srv 卷层（分区解析）**：`BlockReq.op = (volume << 8) | opcode`（payload 恰好 32 字节、无空位，故把卷号并进 `op`）。opcode：`0` 读 / `1` 写 / `2` **查询卷表** / `8` **后端盘挂载**（ATTACH，见 03b）/ `9`/`10` **散聚批读 / 批写**（02b-2：一次 IPC 带 K 个子请求，`BlockReq.lba` = 子请求数 K、`buf` = 调用方共享页里的 `BatchEnt{lba,sectors,buf}` 数组，每子请求 ≤ 8 扇区 = 一页；块服务 `nvme_batch_rw` 在一条 I/O 队列排 K 条 SQE、只敲一次门铃、统一等完成 —— 非 NVMe 后端退回逐块）。启动时扫描各 namespace：有 MBR/GPT 分区表则每个非空分区各成一个卷，否则**整个 namespace 视为一个卷**（向后兼容三张整盘镜像）；再按卷首签名探测类型（`EXFAT   ` / MFS magic `MFS0..MFS9`（低字节为版本号） / ext2 `0xEF53` / FAT `0x55AA`）。**卷容量（M7）**：初始化阶段对每个 namespace 发一次 `Identify Namespace`(CNS=0) 取 **NSZE**（返回数据偏移 0 的 u64 = 扇区数），缓存在 `NVME_NS_SECTORS`（走 Admin 队列，只在 init 发一次）。整盘卷因此能填出**真实 `sectors`** —— 此前该栏恒为 0（「整盘其余部分，未知」），MFS 首次格式化只能退回写死的默认尺寸。`sectors == 0` 仍表示**容量未知**（仅当连盘也问不出容量时），需要容量的上层必须按默认值兜底，**不能把 0 当成零长度卷**。**⚠️ VBR 与 MBR 的区分（接真机盘后补）**：本函数也用于**本身就是分区**的卷（`-drive file=/dev/sdXN`），此时扇区 0 是该分区的 VBR；真实 FAT32 的引导代码正好落在 446..509（MBR 分区表的位置），只判「type != 0 且 count != 0」会把它误读成 4 条主分区项 —— 结果是**真正的文件系统卷永远登记不上**，只登记出 4 个指向非法 LBA 的假卷（读它们直接 `LBA Out of Range`）。故主分区项额外要求 `boot ∈ {0x00, 0x80}` 且 `lba_start != 0`（合法项才可能如此，扇区 0 永远是 MBR 自己）；不满足即当作「无分区表」走整盘卷路径。`mkfs.fat` 造的小镜像该区域恰好全 0，因此模拟镜像测不出这个问题。实际 I/O 用 `(vol.nsid, vol.start_lba + lba)`。**M6c 块层多页 DMA**：单条 NVMe 命令最多 256 扇区（128 KiB）；1 页只用 PRP1、2 页 PRP2 直指第 2 页、> 2 页 PRP2 指向 block_srv 私有 **PRP 表页**（表项为第 2..N 页物理地址，逐页 `SYS_VIRT_TO_PHYS` 反查）；更大的请求由 block_srv 按 256 扇区切段（切段落在页边界，段缓冲天然页对齐）。namespace 列表由 **Identify Controller 的 `NN`（偏移 516）** 推导为 `1..=NN`（不用 Identify CNS=2：实测部分 QEMU 版本返回不完整）。IDE PIO 路径仅登记「整盘一个卷」，其容量由 **ATA IDENTIFY DEVICE**（命令 `0xEC`）现问现取：优先 LBA48（word 100-103，需 word 83 bit10 支持位），否则 LBA28（word 60-61），两者都夹在 **28 位 LBA 上限**（`0x0FFF_FFFF` 扇区 = 128 GiB）内 —— 本驱动的读写命令只发 28 位 LBA，报出更大容量会让上层往读不到的区域写；`IDENTIFY` 失败（无盘 / ABRT / 超时）才算容量未知。此前该栏恒为 0。**卷表打印（S2）**：扫描完（以及 IDE 回退路径）立刻逐卷打印 `vol: <卷号> nsid=… lba=… sectors=… kind=…`（`vol_kind_name` 给 kind 可读名，`unknown` = 无文件系统）—— 卷号由扫描顺序决定，不打出来 `mkfs.mfs <卷号>` 就只能靠猜。**分区表写入（S2 卷管理收口）**：`opcode` 增 `3` 建分区 / `4` 删分区 / `5` 清空分区表 / `6` 重读分区表 / `7` 裸读一扇区，这五个一律**按 `nsid` 寻址**（分区表属于整块盘，卷号只是它的产物），请求复用 `BlockReq` 的 32 字节 payload —— 新增 `PartReq { op, nsid, arg0, arg1 }`，与 `BlockReq` 同为 4 × u64 且字段一一对应，接收端按 opcode 决定读成哪个结构。**表风格自适应**：`part_probe_style` 读 LBA 0 判定「无表 / MBR / GPT」（判据与卷层解析一致：要 `0x55AA` **且**有合法主分区项；保护性 MBR `0xEE` 即 GPT），已有表就沿用其风格，**空白盘默认 GPT**；`flags` bit0 可强制 MBR，但仅限空白盘（已有 GPT 时强制转换会毁表，直接拒绝）。**GPT 写全两份**：保护性 MBR(LBA 0) + 主头(LBA 1) + 主项数组(LBA 2..33) + 备份项数组(盘尾 32 扇区) + 备份头(最后一扇区)；`first_usable = 34`、`last_usable = 容量 - 34`；头写好后**先清零 `header_crc32` 字段再对前 92 字节算 CRC32**（IEEE 多项式，复用 `crc32_update`）；项数组 16 KiB 超过一个共享页，故**按页(8 扇区 = 32 项)流式读-改-写**并边读边累加项数组 CRC32（`mfs_crc32` 已重构成 `!crc32_update(0xFFFF_FFFF, data)`，行为不变）。**分区起点对齐 1 MiB**(2048 扇区)；GPT 类型 GUID 取通用的「Linux 文件系统数据」、MBR 类型字节 `0x83`（建分区时还不知道要 format 成什么，卷层探测靠卷首签名）。**GUID 确定性派生**（`part_mix` 混淆「盘, 角色」）而非随机，回归才可复现。**只动表、不动数据**：删分区只清条目，删到最后一个时整张表清零（盘回到「无分区表」；`part.wipe` 同理清 GPT 头与两份项数组），一块盘因此能在 GPT / 空白 / MBR 之间来回折腾。**改动后立即重扫全部 namespace 重建卷表**并打印（`create` 还会把新分区翻成卷号回给调用方）；⚠️ 卷号由扫描顺序决定，动靠前的盘会让后面卷号整体后移，而已挂载服务仍记着启动时的旧卷号 —— 分区操作应限于最后一类盘，或改完重启。`BLOCK_OP_DISK_READ` 按 nsid 裸读一扇区是**诊断/自测**用的旁路（建完分区后 LBA 0/1 已不属于任何卷，自测得靠它独立校验写进去的字节，而不是只信同一份代码扫出来的卷表）。⚠️ **IDE 回退路径未实现分区写入**（它只有一块整盘、也没有 nsid 概念），这些 opcode 在那边一律回 0。shell 侧是 `part.create` / `part.del` / `part.wipe` / `part.reload`（需 `Capability::SendTo(block_srv)`，不需要共享页）。**完成路径策略（02b-2 续）**：NVMe 完成**默认轮询**（`NVME_POLL_FIRST`）—— MSI-X 仍照常写表 + 逐向量注册（中断路径代码与 `irq_cmds`/`irqs` 证据保留，改 `false` 即复现），但默认直接读 CQE 不等中断，因为 A/B 实测轮询恒快（100 Hz 118 s vs 133 s、1 kHz 23 s vs 28 s）。
- **卷「认领」与额外卷上报（M1b）**：文件服务启动时查卷表认领自己的卷号 —— fat32 → 第一个 FAT 卷；ext2 → 第一个 ext2 卷；exfat → 第一个 `EXFAT   ` 卷；mfs → **主卷序号最大的 MFS 卷**（`mfs_vol_claim`，序号 = 超级块 `MFS_SB_PRIMARY`；都没有则第一个 MFS 卷，再没有则回退约定卷号 1 —— 空白盘无 magic）。因此现有 `nvme.img`/`mfs.img`/`ext2.img` 的卷号恒为 0/1/2，行为与引入卷层前一致。认领完默认卷后调 `mount_extra_volumes(scratch, kind, primary, domain)`：遍历卷表，把**同类且非默认**的卷经 `MNTV` 上报给 mount_srv（自动挂 `/usb<卷号>`），于是「插入第二块 FAT32/ext2/exFAT 盘」无需改任何代码即可访问。**MFS 自 S2 起也参与**（真盘上可有多块 MFS 卷），但**不做自动格式化**：只挂卷层已探测为 MFS 的额外卷，空白卷必须显式 `mkfs.mfs`。⚠️ 四个服务（fat32 / ext2 / exFAT / **mfs**）都需要 `Capability::SendTo(mount_srv)` —— 缺这条授权时 `ipc::call` 被内核**静默拒绝**（返回 `u64::MAX`，不报错），额外卷会挂不上且无任何日志。
- **readdir 条目协议 `DirEntry`**（[user/libmorion/src/vfs.rs](../../user/libmorion/src/vfs.rs)，168 字节）：`name [u8;11]`（8.3 短名，无短名概念的文件系统也填截断等价形式供回退）+ `long_len u8` + `long [u8;128]`（长名，0 = 无长名）+ `size u32` + `is_dir u32` + `mode u16` / `owner u16` / `nlink u32` / `mtime u64`（**MFS5 起的节点元数据**，MFS6 的 `readdir` 会对每个条目先把它存的 ino 经 inode 表翻成块号再读元数据；非 MFS 服务填默认值：权限 0755/0644、属主 0、链接数 1、时间 0）。`ls -l` 因此只需一次 `readdir`。结果页只有一页，故按 `RESULT_MAX_ENTRIES`（页大小 / 条目大小 = 24）截断，避免越界写。
- **stat 协议 `Stat`**（[user/libmorion/src/vfs.rs](../../user/libmorion/src/vfs.rs)，40 字节）：`size u32` / `is_dir u32` / `mode u16` / `owner u16` / `nlink u32` / `mtime u64` / `ctime u64` / `atime u64`。`mode` 的高 4 位是**节点类型**（`vfs::MODE_FTYPE_*`，与 ext2 `i_mode` 的 `S_IFMT` 同构，`ls -l`/`stat` 靠它显示 `d`/`l`/`-`），低 12 位是权限位；非 MFS 服务不填类型位，客户端按 `is_dir` 回退。请求用 `PathReq { aux, buf }`：**路径写在调用方共享页**里（payload 装不下"路径 + 结果页地址"），结果也写入同一页 —— 这样 shell 与 app 各自的结果页都能用（此前 `STAT` 硬编码写 `RESULT_BUF`，只有 app 能用）。`RENM` 用 `TwoPathReq { a_len, b_len, buf }`，页内布局 `src\0dst`；`SYML` 也用 `TwoPathReq`，页内布局 `目标\0链接自身`。**`LSTA`（lstat）** 与 `STAT` 共用同一个 `PathReq` 与结果结构，唯一区别是用不跟随式解析 —— 因此悬空链接的 `lstat` 仍能返回 `mode = 0xA000`（链接）与 `size` = 目标串长度。**`RDLK`（readlink）** 同样用 `PathReq`，但结果不是 `Stat` 而是一段**目标字节串**（无 NUL、写回 `PathReq.buf`），回复值为字节数；作用在非链接上时返回 `u64::MAX`。
- 每个客户端把结果/写缓冲页用 `SYS_SHARE_PAGE` 共享给**所有**它可能访问的文件服务域：app 的 `RESULT_BUF`/`WRITE_BUF`、shell 的 `SHELL_RESULT_BUF` 均共享给域 6 / 域 10 / 域 11 / 域 12 / 域 13。
- **共享缓冲地址约定**：共享页必须位于程序镜像之外的固定虚拟地址（同地址共享，目标域自身的镜像会占住同地址）。已用区间：fat32 `+0x10_0000..0x10_4000`、app/shell 共享缓冲 `+0x10_4000..0x10_8000`、mfs 块缓冲 `+0x10_8000..0x10_C000`、ext2 块缓冲 `+0x10_C000..0x10_10000`、**mfs 的 GC 遍历 / inode 表块缓存 / 索引块 scratch / GC 表块缓冲 `+0x11_0000..0x11_4000`**（M5b 新增后三页）、**exfat 集群缓冲 `+0x11_4000..0x15_3FFF`（按簇大小最多 64 页）+ 位图窗口 `+0x15_4000` + upcase 窗口 `+0x15_5000` + 单页暂存 `+0x15_6000`**、**block_srv 自有卷扫描页 `+0x16_0000` + PRP 表页 `+0x16_1000`**（不共享给任何域）、**fat32 整簇缓冲 `+0x20_0000..+0x21_0000`（M1b：16 页 = 64 KiB，`dir_buf`/`file_buf` 都别名到它）**。**易错点**：新增块缓冲页时必须同时 `sys_alloc_page` + `sys_share_page(.., BLOCK_DOMAIN)` —— 漏了共享，block_srv 拿到的是目标域里未映射的地址，NVMe 会直接回「非法字段」而写入静默失败。**另一个易错点**：固定地址分区不可重叠 —— 同一地址对同一域重复 `sys_share_page`（或撞上别人已占的区间）会触发内核 `KERNEL PANIC: map_user_page: PageAlreadyMapped`，故新缓冲区必须从上述空闲区间里挑、并确认没有第二个域声明同址。

### 图形服务 gfx_srv（G1）

`user/srv/src/gfx_srv.rs`（域 15）把**屏幕**从内核搬到用户态：

- **内核侧交出屏幕**：新增无参能力 `Fb` + 三个 syscall —— `SYS_FB_INFO`（取几何）、`SYS_FB_MAP`（把整块帧缓冲映射进本域）、`SYS_FB_TAKEOVER`（宣告接管）。内核 `video` 加 `FB_TAKEN_OVER` 标志；置位后内核**不再画帧缓冲** —— `print` / `print_logo` / `clear_screen` 直接跳过，`redraw` 变成空操作，`print` 仍写 COM1。于是 headless 回归的串口日志不受影响，屏幕也不再被内核改写。（G4 前这里还提过「输入编辑照旧」，那一整套输入机件现已删除，见 G4。）
- **映射**：`SYS_FB_MAP` 复用 `paging::map_mmio` 的 4 KiB 非缓存页（D2：先用 `NO_CACHE` 跑通），映射前**先整段查重**（目标区间已映射则整体拒绝，不半途映射、也不撞 `PageAlreadyMapped`）。
- **gfx_srv 启动序**：`SYS_FB_INFO` → `SYS_FB_MAP`（映射到 `USER_SPACE_BASE + 1 GiB`，远离镜像/共享缓冲/用户栈）→ **`probe` 探测映射可写**（只写 `y = 0` 那一行并回读）→ `SYS_FB_TAKEOVER` → 独占后 `paint` 整屏（底色 + 居中色块）+ `verify` 回读校验 → `Term::clear` + 写横幅，打印 `gfx: 1280x800 text console ready (kernel console detached)`。
  ⚠️ **顺序不能倒**：接管前内核还在整幅重绘日志（它的文本区自 `y = MARGIN` 起），若先整屏绘制再校验，内核一次重绘就把被校验的像素擦成背景渐变 → **假失败**（实测踩到过：`gfx: framebuffer readback FAILED`，随后 shell 拿不到控制台）。故探测点只取内核不碰的顶部带，整屏校验放到接管之后（那时屏幕只有一个写者）。
- **后续**：绘制原语 / 共享面 / 文本渲染 / 输入外移见 [roadmap-gfx.md](roadmap-gfx.md) 的 G2 / G3 / G4；surface 合成见 G5。

**G2 — 绘制原语 + 共享表面**：

- 协议在客户端库 [`user/libmorion/src/gfx.rs`](../../user/libmorion/src/gfx.rs)：`GfxReq { op, x, y, w, h, color, buf, stride }`（8×u64，塞进 96 字节 payload）+ `GFX_TAG` + `GFX_OP_FILL / RECT / BLIT / PING`。服务端 [gfx_srv.rs](../../user/srv/src/gfx_srv.rs) 用 `sys_recv_msg` 收、`sys_reply` 回。
- 客户端表面：`SYS_ALLOC_PAGE` + `SYS_SHARE_PAGE` **同址**共享给 `gfx_srv`（域 15）。地址按域 id 错开 —— `SURFACE_BASE = USER_BASE + 64 MiB`、步长 `0x40_0000`（4 MiB）、单面上限 256 页（1 MiB）；否则多客户端会把表面共享到服务域同一个 VA 而撞 `PageAlreadyMapped`。
- **`GFX_OP_BLIT` 端到端校验**：服务拷完后**回读帧缓冲**抽 5 个点与表面比对，全等才回 `1`。这是无显示器环境下"真的画上去了"的判据。服务读表面前用 `SYS_VIRT_TO_PHYS` 确认首尾像素在本域已映射（客户端得先共享过来）。
- 能力：客户端需 `SendTo(gfx_srv)`（发请求）+ `MapInto(gfx_srv)`（共享表面）；引导期为 app / shell 各授予这两张。
- 自测 **GS-1**（app）：`fill_screen` + `screen_rect` → 160×120 表面画四条竖直色带 → 客户端回读 → `blit` 到 (16,16) → `app: GS1 gfx primitives + shared surface OK (blit verified on framebuffer)`。

**G3a — 服务内终端 + 文本渲染**：

- **字库归用户态**：`gfx/` 模块（[mod.rs](../../user/srv/src/gfx/mod.rs) 里的 `Fb` 帧缓冲视图、[font.rs](../../user/srv/src/gfx/font.rs) ASCII 8×16 字模表、[glyphs.rs](../../user/srv/src/gfx/glyphs.rs) UTF-8 解码 + 字形二分查找 + 显示宽度、[term.rs](../../user/srv/src/gfx/term.rs) 终端状态）加上 `cjk.bin`（≈276 KB，`git mv` 进服务）。内核 `unicode.rs` 暂时保留但 `include_bytes!` 已改指用户态那份（一份数据，无副本漂移），G3c 删除。
- **分工**：`glyphs::bit(cp, row, col)` 只回答「亮不亮」，`term` 按**显示列**排版（宽度来自字库记录；ASCII 1 格、汉字/全角 2 格）、管自动换行/滚动/清屏/`\r`/`\t`。
- **落笔即校验**：每画一个字符，整格逐像素「算颜色 → 写入 → 读回比对」，不一致即回 0。
- **协议**：`GFX_OP_TEXT`（4，`buf` 文本页 + `w` 字节数，上限 4096）、`GFX_OP_CLEAR`（5）、`GFX_OP_MOVE`（6，`x`=列 `y`=行，越界拒）、`GFX_OP_QUERY`（7，回 `行<<32 | 列`）。**文本走共享页**（本域窗口 +1 MiB 处一页；窗口 = `USER_BASE + 64 MiB` 起、按域 id 每域 4 MiB），不塞 IPC payload。
- 客户端 API：`morion::gfx::{print, clear_screen, move_cursor, cursor}`。
- 自测 **GT-1**（app）：`clear_screen` → `TEXT("GT-1 ")` 断言列 = 5 → `TEXT("汉字宽字符")` 断言列 = 15（5 汉字 × 2 列）→ `move_cursor(0,20)` 再写 → 越界 `move_cursor(9999,9999)` 必被拒 → `app: GT1 text console OK (layout cols verified, framebuffer pixel readback matched)`。

**G3b — shell 输出上屏**：

- 内核加 `SYS_CONSOLE_READY(47)`（无能力门禁，读 `video::FB_TAKEN_OVER`）：客户端不必用一次 `SYS_CALL` 去白等图形服务。
- `libmorion::syscall` 把打印出口收成 `sink()`（`SYS_PUTS` → 内核终端 + COM1，**可选**再镜像一份给 `gfx::print`），开关是 `screen_mirror_on()`（`static`，按进程 opt-in）。shell 打开它；app/其它服务不打开 —— 自测里成千上万条打印不该每条多一次 IPC 往返。
- shell 启动：有界等待屏幕控制台（`CONSOLE_WAIT_MS = 1000`，每 1 ms 查一次 `SYS_CONSOLE_READY`；到点就退回只写串口）→ 确认 `SYS_CONSOLE_READY` 且 `sys_domain_alive(15)`（镜像走 `SYS_CALL`，目标没有活任务会一直等回复）→ `screen_mirror_on()`。
- 盲测自证：开镜像后用 `GFX_OP_QUERY` 问光标，`row > 0` 打 `shell: screen console mirror OK (gfx_srv cursor advanced)`（走 `sys_puts`，只进串口，不占屏幕）。

**G4 — 输入搬出内核（行编辑外移）**：

- **内核只剩搬运**：新增 `SYS_KEY_PUSH(48)` / `SYS_KEY_READ(49)` 与 [`kernel/src/key.rs`](../../kernel/src/key.rs)（64 字节环形队列；满则丢新键，绝不阻塞内核）。`kbd_srv` 只把 scancode 译成字节推进去（可打印字符 / 退格 `0x08` / 回车 `'\n'`，方向键丢弃），**不再有任何编辑语义**。队列非空时 `key::push` 会 `wake_one(KEY_WAIT)`（原名 `INPUT_WAIT`）。
- **删除的输入机件**：`term_put` / `term_backspace` / `term_left` / `term_right` / `scroll_view_up/down` / `input_read` / 输入行队列 / `INPUT_BASE`（行内提示符）/ 输入输出隔离（`input_detach`/`input_reattach`/`IN_SAVE_*`）/ 跨行累积 `IN_ACCUM` / 光标 `CURSOR_X/Y` 与 `set_cursor` / 历史区光标导航（`CUR_ROW`/`CUR_COL`/`SCROLL_OFFSET`）—— 连带 15..20 与 27 号 syscall 一起退役。`video` 从此只有「历史 + 一行当前输出」。
- **行编辑在客户端库**：[`user/libmorion/src/console.rs`](../../user/libmorion/src/console.rs) 的 `readline(buf)` —— 阻塞取键、可打印字符追加并**立刻回显**（走 `print` ⇒ 串口 + 可选屏幕镜像，所以打字看得见了）、退格发 `\b`、回车成行。
  ⚠️ **为什么不做成服务端功能**：`gfx_srv` 是单线程服务，一旦阻塞在「等按键」就出不了请求循环，别的客户端（app 自测的 `GFX_OP_FILL`/`GFX_OP_TEXT`）会被饿到有人按键为止。`SYS_KEY_READ` 在**客户端**阻塞则完全免费（内核把任务睡下，有键再唤醒）。
- **屏幕侧配合**：`Term::write` 支持 `\b`（光标左移一列 + 把该格涂成背景色，走同一条逐像素回读路径），行编辑器的退格因此能擦屏。键盘输入目前全是 ASCII，故一次退格 = 一列。
- shell：`morion::console::readline` 取代 `sys_readline`；`clear` 命令改清**屏幕控制台**（`gfx::clear_screen`）。控制台不可用时 shell 如实报错退出（没有回显通道 = 没有输入源）。
- **运行期证据**（QEMU monitor `sendkey` 无头实测）：注入 `h e l p ⏎` → 串口出现 `help` 回显 + 完整命令列表；注入 `echo hiz` + 退格 + `⏎` → 串口出现 `echo hiz\x08` + `hi`，证明「取键 → 回显 → 退格删缓冲并擦屏 → 回车提交」整条链路。

**G6 — 图形服务自愈（监督重启 + 客户端会话重建）**：

- **问题**：`gfx_srv` 原不在 init 监督集里 —— 它一崩，屏幕永久死掉；更糟的是 `ipc::call` 的调用方把请求塞进它邮箱后就**无限等回复**，服务没了就**永久挂死**（shell 的打印镜像首当其冲）。
- **内核侧两处**：① `ipc::call` 改为**带超时轮询**（`CALL_POLL_MS = 200`）并在目标域**无存活任务**时立即失败返回（`u64::MAX`）—— 客户端不再永久挂起；② 帧缓冲登记为**内核保留区间**（`frame_allocator::pin_range`），`domain::reset` 清地址空间时不会把它当普通帧释放。另外「同域重启」现在会**丢弃目标域邮箱里未处理的请求**（`restart_in_place` 里加 `ipc::remove_domain`），否则新实例会去处理那些引用已失效共享页的旧请求而再次崩。
- **客户端会话重建**（[`user/libmorion/src/gfx.rs`](../../user/libmorion/src/gfx.rs)）：服务重启会清空它域内的页表，之前 `SYS_SHARE_PAGE` 共享过去的文本页/表面**随之消失**。客户端库因此：`call` 收到 `u64::MAX` 时把会话标记失效；`ensure_shared` 重建时**只重发 `share`、不再 `alloc`**（页仍在本域，用 `SYS_VIRT_TO_PHYS` 判断），并在重发前**有界等待服务活过来**（必须等 `reset` 之后重发才安全，否则撞 `map_user_page` panic）；若服务端对悬空共享页回 `GFX_REPLY_NO_SESSION(2)`（发生在"重启落在两次调用之间、本域还没察觉"时，即 shell 的常态），`print`/`blit` 会**重建共享再试一次**。
- **gfx_srv 侧**：`GFX_OP_EXIT(8)` 自测钩子（**先回复再退出**，否则请求方等不到回复）；`text`/`blit` 在发现共享页不在本域映射时回 `GFX_REPLY_NO_SESSION`。
- **init**：把 `gfx_srv(15)` 纳入 `SUPERVISED`（见上）。
- **自测 GS-2**（app，跑在 GS-1/GT-1 之后）：杀 `gfx_srv` 两轮 —— ① 空窗期不调用：靠 `NO_SESSION` + 重建共享恢复；② 空窗期调用：`ipc::call` 必须快速失败（不挂起），重启后又能用 → `app: GS2 gfx_srv restart + client session rebuild OK (screen recovered)`。
- **GT-1 的并发修正**：屏幕是**多客户端共享**的（shell 也镜像打印、共用一条光标），GT-1 的"清屏 → 写 → 问光标"可能被 shell 的启动输出插队，测得列数偏大。改为**重试到干净窗口**（shell 打完启动输出就阻塞等输入），不引入新协议。

### 架构（[kernel/src/arch/](../../kernel/src/arch/)）

- `gdt::init()` / `gdt::set_rsp0(stack_top: u64)`
- `idt::init()`（异常 0..31 + PIC 时钟 32 / 键盘 33 + **MSI 向量段 0x50..0x5F**）
- `pic::init()` / `pic::send_eoi()`
- `pit::init()`（周期时钟，频率 `pit::TARGET_FREQ` = 500 Hz；调度 tick + `ms_to_ticks` 的唯一来源）
- `keyboard::read_scancode()`
- `apic::init() -> Option<u32>` / `apic::msi_address() -> u32` / `apic::eoi()`（LAPIC 最小支撑，见下）
- `pci::enumerate()` / `pci::find_nvme()` / `pci::find_net()` / `pci::find_virtio_blk()` / `pci::find_ahci()` / `pci::find_xhci()` / `pci::read_bar(index)` / `pci::read_bar0()` / `pci::find_msix()` / `pci::disable_intx()` / `pci::enable_msix()`（多 xHCI：`main.rs` 直接遍历枚举结果里的 class `0C:03:30`，对每台调 `grant_slot`，不再只取第一台）
- `device::grant(GrantRequest) -> bool` / `device::grant_slot(req, slot)` / `device::grant_empty(domain)` / `device::grant_empty_multi_from(domain, first)` / `device::enable_msix()` / `device::config_read(offset) -> Option<u32>`（**D1 通用设备授权**：BAR 映射 + DMA 块分配 + MSI-X 向量段分配 + `Mmio`/`Irq` 能力签发 + 写 `DeviceGrant` 描述；内核**不含**任何设备专属逻辑 —— 原 `nvme::setup` 已并入。`config_read` 是 N2 加的窄接口：把"域→设备"绑定后只放行读自己那台设备的配置空间。**N2b** 起：MSI-X 表若不在设备 BAR 上（如 virtio-net 在 BAR1），内核把那根 BAR 映射到 `DEVICE_MSIX_VADDR`，窗口基址写进 `DeviceGrant.msix_table_vaddr`。**多实例**（xHCI）：`DEVICE_MULTI_CFG/BAR/DMA_VADDR` 起每槽步长 1 页 / 4 页 / 16 页，驱动用 `libdevice::grant::DeviceGrant::load_at(slot)` 读取）

## 7. 构建 / 测试命令（Makefile）

| 命令 | 说明 |
| --- | --- |
| `make kernel` | 仅构建微内核 |
| `make user` | 仅构建用户态服务 → `build/user/srv/*.elf`（18 份） |
| `make hello` | 仅构建可执行文件加载演示程序 → `build/user/hello.elf` |
| `make boot` | 仅构建引导器 |
| `make iso` | 构建完整 ISO（`build/morion-os.iso`） |
| `make run` | QEMU 运行（KVM） |
| `make run-nokvm` | QEMU 运行（无 KVM） |
| `make run-nvme` | **文件系统验证主用**：q35 + NVMe 单控制器**八** namespace（nsid1 `nvme.img` FAT32 / nsid2 `mfs.img` MorionFS / nsid3 `ext2.img` ext2 只读 / nsid4 `parts.img` MBR 分区测试盘 / nsid5 `exfat.img` exFAT 读写 / nsid6 `spare.img` 空白盘供 `mkfs.mfs` 自测 / nsid7 `pt.img` 分区表读写自测盘 / nsid8 `iso.img` ISO9660 只读，`morion-os.iso` 的副本） |
| `make run-ide` | IDE PIO 运行（回退验证路径） |
| `make debug` | QEMU + GDB（`-s -S`） |
| `make clean` / `check` / `clippy` | 清理 / 检查 / 静态检查 |

内核目标：`x86_64-unknown-none`；引导器目标：`x86_64-unknown-uefi`。

### 用户态程序构建（[user/](../../user/)）

- 自定义 target：`user/x86_64-morion-user.json`（`code-model=large` + `rustc-abi=softfloat` + `relocation-model=static`），解决用户基址 `0x8000_0000_0000` 超出 32 位重定位范围的问题。
- 链接脚本：`user/linker.ld`，`ENTRY(_start)`，链接到 `0x8000000000`，`_start` 置于镜像最前端。
- **E2b 起每个服务是独立程序**：`user/srv`（crate `morion-srv`）里一个服务一个 `[[bin]]`，各模块用 `#[cfg(feature = "svc-<name>")]` 门控 —— 一个 bin 只编自己的服务模块 + `common`。入口 `_start(domain_id)`（libmorion 提供）调各 bin 的 `morion_main`，后者打印 `[up] <name> (domain N)` 后进 `morion_srv::<mod>::run()`。
- 构建链：`cargo build --target user/x86_64-morion-user.json --package morion-srv --release -Z json-target-spec` → `build/user/srv/<name>.elf`（18 份，各自一份 ELF）。
- 服务 ELF 的**载体**（E3b 起）：引导器从**自己所在的 ESP**（`efiboot.img`）的 `\EFI\morion\services\<name>.elf` 读入内存 —— 故 Makefile 在生成 ESP 时 `mcopy` 这 18 份进去；内核镜像里**不再有服务副本**（内核体积因此从 ~686 KiB 降到 ~337 KiB）。
- **同一批 ELF 还要进 FAT32 根盘**（E3c）：`nvme.img` 的 `/system/services/*.elf` 是监督者 `init` 的**盘上重启源**（E3c 后续起，重启**优先**走引导模块内存镜像，失败才回退它）。两个载体同源（都取自 `build/user/srv/`），任何一处落后都会让"回退重启"拿到旧镜像。
- 读取方式：优先 `BootServices::get_image_file_system`（"本映像所在的卷"）；El Torito 光盘引导下这条链若解析不出来，退化为枚举所有 `SimpleFileSystem` 卷、用"能否读出第一个服务 ELF"判定。读文件走**裸 `SimpleFileSystem` 协议**（不用 `uefi::fs::FileSystem`：其 `read` 是 `vec![0; file_size]`，异种卷返回离谱大小时会 `capacity overflow` panic），并设 8 MiB 上限。
- ⚠️ **引导器的全局分配器必须先 `uefi::allocator::init(&mut st)`**：uefi 的 `Allocator` 靠内部静态 `SYSTEM_TABLE` 找 BootServices，`#[entry]` 不代为登记；不初始化就在第一次 `Vec`/`String` 分配时崩（症状是 `#UD`，且引导器默认 panic 处理器只 spin、看不到任何输出）。`exit_boot_services` 前调 `uefi::allocator::exit_boot_services()`。

## 8. 工程约定

- 引导 Logo 必须为 32 位 BGRA BMP（`BITMAPINFOHEADER + BI_RGB`，自底向上像素序，4 字节行对齐）。
- `boot/loader/resources/` 下图片需同时保留 PNG 与转换后的 BMP。
- 系统主 Logo 位于 `resources/system/logo/`。
- 不要删除未确认无用的资源或系统 Logo；资源路径变更时必须同步更新引导配置。
- 硬件不支持鼠标输入，相关资源应删除。

## 9. 阶段进度

| 阶段 | 内容 | 状态 |
| --- | --- | --- |
| 1 | CPU 初始化（GDT/TSS/IDT + video + bootinfo） | ✅ |
| 2 | 物理内存管理（位图帧分配器） | ✅ |
| 3 | 虚拟内存 + 内核堆（4 级页表） | ✅ |
| 4 | 硬件中断（PIC + PIT + 键盘） | ✅ |
| 5 | 任务 + 上下文切换 + 抢占调度 | ✅ |
| 6 | 进程/域抽象（独立 PML4） | ✅ |
| 7 | IPC（消息邮箱 + 阻塞唤醒） | ✅ |
| 8 | 能力系统（最小权限） | ✅ |
| 9 | 用户态运行模型（Ring 3）+ 系统调用 ABI | ✅ |
| 10 | libuser + 可加载用户程序（`user/` crate + `SYS_EXIT`） | ✅ |
| 11 | IPC + 能力系统整合（多域授权 + 用户态 sender/receiver 演示） | ✅ |
| 12 | 跨域共享内存（`MapInto` 能力 + `SYS_ALLOC_PAGE`/`SYS_SHARE_PAGE`） | ✅ |
| 13 | 内存管理完善（`SYS_UNMAP` + 共享帧引用计数 `inc_ref`/`dec_ref`） | ✅ |
| 14 | 按需分页（外部页管理器模型）：缺页捕获转发 + 匿名零帧映射 + 分页器域 | ✅ |
| 15 | 同步 IPC（`call`/`reply`）：回复目标追踪 + echo 服务演示 + 匿名零帧清零 | ✅ |
| 16 | 用户态中断/驱动框架（`Irq` 能力 + `irq::dispatch` + 键盘驱动迁到用户态） | ✅ |
| 17 | 控制台阻塞读行（`SYS_READLINE` + 输入行队列 + shell 域 8 骨架） | ✅ |
| 18 | Shell 基础命令（`help/echo/ls/cat/clear` + `sys_clear`；VFS 请求携带客户端缓冲地址） | ✅ |
| 19 | Shell 路径与写命令（`cd/pwd/mkdir/rm/touch` + cwd 归一化 + 相对路径解析） | ✅ |
| 20 | 行内提示符（输入起点追踪 + `flush()`；提示符含 cwd）+ 保留活动页表帧修复 | ✅ |
| 21 | 启动 ASCII LOGO（`video::logo`，61x25，按几何编排；整块居中 + 单次重绘） | ✅ |
| 22 | 渐变终端背景（`video::bg`，由 `.raw` 采样竖直色表）+ 启动页表改入 `.bss` | ✅ |
| 23 | 挂载层（`mount_srv` 域 9：挂载点前缀 → 服务域；libvfs 按挂载表路由 + fd 编码服务域） | ✅ |
| 24 | tmpfs 内存文件系统（`tmpfs_srv` 域 10）：挂载 `/tmp`，与 fat32 共存构成统一目录树 | ✅ |
| 25 | MorionFS（`mfs_srv` 域 11）：块设备后端（NVMe nsid2）+ COW + CRC32 + 超级块 A/B + 内建快照 + 自动格式化，挂载 `/mfs`；**MFS2 起空闲位图 + mark & sweep 空间回收**（`MSGC`/`MSST`）、**MFS3 起文件一/二级间接块**（突破 ≈4 MiB）、**MFS4 起变长目录项 + 扩展目录块 + 名字 ≤255 字节**、**MFS5 起节点元数据（时间戳/权限/owner）+ `truncate`/`rename`/`chmod`**、**MFS6 起 inode 号间接层（索引块 + 表块）+ 硬链接 `LINK`**（顺带去掉沿祖先链的逐级回写，写代价与目录深度无关） | ✅ |
| 26 | 运行时挂载（`MNTA`/`MNTD` + 自动分配空闲 `/mnt<N>`）+ 能力即句柄（`SYS_CAP_ISSUE`/`LOOKUP`/`DROP`，libvfs `cap_guard`） | ✅ |
| 27 | 帧缓冲渲染性能（32 位写 + 输入行局部重绘）与终端输出批量化 | ✅ |
| 28 | VFAT 长名读取（`readdir` 拼接 LFN + 校验和 + UTF-8；`open` 按长名回退；`DirEntry.long` 协议扩展） | ✅ |
| 29 | ext2 只读兼容（`ext2_srv` 域 12：超级块 / 块组描述符 / inode 块映射 / 目录遍历，挂载 `/ext2`，宿主 `mke2fs` 预格式化 + `debugfs` 预置文件） | ✅ |
| 30 | exFAT 兼容（`exfat_srv` 域 13）：**M6a 只读** = 引导区 + boot checksum / FAT 链 / entry set + set checksum / 分配位图 / upcase 表，挂载 `/usb`，宿主 `mkfs.exfat` 预格式化；**M6b 读写** = 位图分配/释放、FAT 链扩展、entry set 增删（含 NameHash / SetChecksum 生成），`CREAT/WRITE/MKDIR/UNLINK/RMDIR/TRUNCATE`；结果由宿主 `fsck.exfat` 交叉校验 | ✅ |
| 31 | 大容量卷（**M6c**）：NVMe 单命令支持多页 DMA（PRP 表页；单命令 ≤ 256 扇区 = 128 KiB，更大的请求由 block_srv 切段）；exFAT 去掉 4 KiB 簇 / 4 KiB 位图 / 8 KiB upcase 三处硬上限（集群缓冲依簇大小动态分配 ≤ 256 KiB、位图与 upcase 改按需扇区窗口）；**MFS 非 MFS 卷拒绝格式化护栏**（接真机盘不误格式化） | ✅ |
| 32 | 多卷挂载（**M1b**）：请求 tag 高 32 位携带卷编码（`enc_of_vol` = 卷号 + 1，0 = 默认卷）+ `mount_lookup` 回复扩为 `[63:40] 卷编码`；一次打开绑定一个卷（`fd → vol`），服务按卷切换时**重新解析该卷几何**（fat32 重载 BPB / ext2、exFAT 重挂载）；新增 `MNTV` tag，各文件服务把自己那类的额外卷自动上报，mount_srv 挂到 `/usb<卷号>`（补 `SendTo(mount_srv)` 能力，MFS 不参与 —— 第 34 行起改为参与）；fat32 簇缓冲 2 页 → 16 页整簇（64 KiB 簇上限，`SecPerClus ≤ 128`）、ext2 块组上限 16 → 4096 | ✅ |
| 33 | MFS 按卷几何格式化（**M7**）：block_srv 补 `Identify Namespace`(CNS=0) 的 **NSZE**（整盘卷 `sectors` 不再恒为 0）；`mfs_format` 按该卷真实容量定总块数（此前写死 4096 块 = 16 MiB），挂载时校验盘上总块数不超过卷容量；`mfs-dbg` 增 `volsec=`；卷表查询收敛为 `vol_find_desc`；测试卷默认 16 → **64 MiB**，FS-21 断言 `total × 8 == 卷 sectors` | ✅ |
| 34 | MFS 显式格式化 + 多卷（**M8 / S2**）：`MSST` 同级的 `MKFS` tag（`vfs::mfs_mkfs(vol)`，按卷号寻址、不经挂载路由）+ `mfs_mkfs_volume` 护栏（**只接受 `MFS` / `UNKNOWN` 卷**，绝不吞别人的分区）；`mfs_load_state` 从 `mfs_mount_or_format` 拆出（只载入不格式化）；mfs_srv 按请求切卷（`MFS_CUR_VOL`/`MFS_CUR_SECTORS` + `MfsFd.vol`，切卷重载内存态）并参与额外卷挂载 `/usb<卷号>`（补 `SendTo(mount_srv)`）；block_srv 启动打印卷表；shell 加 `mkfs.mfs <卷号>`；新增空白测试盘（nsid 6）+ FS-22 | ✅ |
| 35 | MFS 主卷切换（**S2 补齐**）：超级块 payload `+256` 存**主卷序号**（`MFS_SB_PRIMARY`，不升 magic，老卷该处为 0 = 非主卷）；`mkfs.mfs` 置「现有最大 + 1」并随提交落盘（`mfs_next_primary_serial`）；认领改走 `mfs_vol_claim`（序号最大且 >0 者胜出 → 第一个 MFS 卷 → 回退约定卷号 1），于是「最近一次显式格式化过的卷」就是**下次启动**的 `/mfs`；`MKFS` 成功回复由 `1` 改为**盘上回读**的序号；新增 FS-24（序号递增 + 普通提交后标记不丢 + 主卷不受扰动） | ✅ |
| 36 | MFS 只改标记换主卷（**S2 补齐**）：新 tag `MFS_SETPRIMARY_TAG`（`vfs::mfs_set_primary(vol)`）+ `mfs_set_primary_volume` —— **不动数据**地给一块已有 MFS 卷换主卷（`mkfs.mfs` 会擦除）；`mfs_sb_probe` 拆出以区分「不是 MFS」与「是 MFS 但序号 0」，**无格式化兜底**、非 MFS/不存在卷号一律拒；与 mkfs 共用 `mfs_next_primary_serial`；shell 加 `mfs.primary <卷号>`（含 `help`）；新增 FS-25 | ✅ |
| 37 | IDE PIO 容量探测（**M7 遗留收口**）：IDE 回退路径的整盘卷不再恒报 `sectors = 0` —— 新增 `ide_identify`/`ide_capacity_sectors`，用 **ATA IDENTIFY DEVICE**（`0xEC`）现问容量（优先 LBA48 word 100-103，需 word 83 bit10 支持位；否则 LBA28 word 60-61），**夹在 28 位 LBA 上限**（`0x0FFF_FFFF` 扇区 = 128 GiB）内；`BLOCK_OP_LIST_VOLUMES` 改从卷表取真实值；问不出（无盘 / ABRT / 超时）才是容量未知。实测 1024 MiB 盘 → `sectors=2097152` | ✅ |
| 38 | **block_srv 写分区表（S2 卷管理收口）**：opcode `3..7` = 建/删/清空/重读分区表 + 裸读一扇区，一律**按 nsid 寻址**（新增 `PartReq`，与 `BlockReq` 同尺寸）；表风格按盘自适应（空白盘默认 **GPT**，可 `mbr` 强制且仅限空白盘）；GPT 写全「保护性 MBR + 主头/主项数组 + 备份项数组/备份头」并把头与项数组 CRC32 算对（项数组 16 KiB 按页流式处理）；起点 1 MiB 对齐、GUID 确定性派生；**只动表不动数据**，删到最后一个就整表清空；改动后立即重扫重建卷表。shell 加 `part.create/del/wipe/reload`（shell → block_srv `SendTo`）；新增 `build/pt.img`（nsid 7，64 MiB）+ **FS-26**（含宿主 `sgdisk -v` 跨实现校验） | ✅ |
| 39 | **NVMe 中断化（MSI/MSI-X）**：内核新增 LAPIC 最小支撑（`arch/apic.rs`：`IA32_APIC_BASE`/`SVR`/`TPR`/`LVT0`-ExtINT 透传/`EOI`）、PCI 能力链表遍历与 MSI-X 定位（`pci::find_msix`/`disable_intx`/`enable_msix`）、MSI 向量段 `0x50..0x5F` 的 IDT 处理器（`eoi` + 置待处理位）、向量注册与 `SYS_IRQ_POLL`/`SYS_MSIX_ENABLE`；分工 = 内核管中断配置（LAPIC + PCI 配置空间 + 向量段），驱动写 MSI-X 表（该 BAR 由固件分配在 4 GiB 以上，内核到不了，且本就非缓存映射给驱动）。`nvme::setup` 在内核侧准备向量 + 授权 `Irq`，驱动写表项 0 → 请内核开 MSI-X → 注册向量 → `submit_wait` 改「先等中断再查 CQE」（`create_iocq` 补 **IEN=1**，否则 I/O CQ 根本不投中断），等不到则**粘性回退轮询**；启动打 `MSI-X prepared/enabled` 与 `after volume scan cmds=/irq_cmds=/poll_cmds=/irqs=` 两路证据，运行期每 4096 条命令再打一行 | ✅ |
| 40 | **阻塞等中断（等待原语）**：调度器加带超时阻塞（TCB `wake_deadline` + `block_current_timeout_ms`，`tick()` 到期唤醒 `Sleeping` 与带超时 `Blocked` 两态）与伪等待键 `irq_wait_token`（当时按向量取键，**S5 起改为按域取键**，见第 41 行）；`irq::set_pending` 置位后 `wake_one` 唤醒等待该向量的域（取完锁再进调度器，不形成锁嵌套）；新 syscall `SYS_IRQ_WAIT(36)`（阻塞等向量中断，超时返回 0）；空闲任务改 `hlt(); yield_now();`，让被中断唤醒的域立刻接手而不必等一个时钟 tick。驱动 `submit_wait` 的中断路径改为「`SYS_IRQ_POLL` 快路径 → 未命中 `SYS_IRQ_WAIT` 阻塞」，**彻底去掉前一轮的每轮踢宿主自旋**，等不到中断仍是轮数 × 超时的看门狗后粘性回退。实测：中断路径 `irq_cmds=28672 poll_cmds=0` 零回退、自测 **314 s**（旧「每轮踢」实现 342 s，同轮轮询对照 174 s —— 这套 QEMU/KVM 下中断等待每条命令仍多约半个 tick） | ✅ |
| 41 | **多向量 + `wait_any`（中断/等待原语做深）**：等待原语从「按向量取键」改为「**按域取键 + 向量掩码**」—— 调度器 `irq_wait_token(domain) = u64::MAX-0x300-domain`（落点 `[u64::MAX-0x3FF, u64::MAX-0x300]`，与真实域 id / `INPUT_WAIT` 不重叠），`irq` 侧加 `ANY_MASK: [u64; 64]` 记「每个域正在等的向量掩码」。`SYS_IRQ_POLL(34)` / `SYS_IRQ_WAIT(36)` 的入参 `rdi` 从「向量号」改为**掩码**（位 `i` ↔ 向量 `idt::MSI_VECTOR_BASE + i`），返回**命中的向量号**（0 = 无 / 超时 / 非法）；掩码里每个位都须持有 `Capability::Irq` 且是该向量的注册者，一个不满足即整体非法。`take_pending_any(mask, domain)` 只取自己注册的位，`set_pending` 置位后算出「掩码含该向量」的域、放锁后逐个 `wake_one(irq_wait_token(domain))`。NVMe 侧：`NVME_MSIX_VECTORS = 3`、`NVME_DMA_PAGES = 5 → 7`，建 **admin + 2 条 I/O 队列**，每条 CQ 用**自己的**向量（0x50/0x51/0x52），驱动按段**轮转选队列**、I/O 完成等 `1<<IO_QUEUES` 掩码（`wait_any`）。⚠️ 踩到的坑:`Create I/O CQ` 的 `CDW11` 里 **IV 必须等于完成队列下标**（admin CQ 恒 0），写成「队列序号」会让 qid 1 与 admin 抢向量 0 —— 症状是 I/O 完成投的是 0x50 而驱动在等掩码位 1/2，永远等不到、13 条命令后即回退轮询（`vecs=0x1`）。实测三条向量都真实投递：`after volume scan cmds=29 irq_cmds=29 poll_cmds=0 irqs=29 vecs=0x7 mode=irq`、运行期 `cmds=8192 irq_cmds=8192 poll_cmds=0 irqs=8192 vecs=0x7 mode=irq` | ✅ |
| 42 | **终端中文 / 非 ASCII 点阵渲染**：内核终端原只有 8x16 ASCII 位图，`SYS_PUTS` 拿到的是 UTF-8，汉字（3 字节）被逐字节喂进 `draw_char` 后落在「不可打印」分支被丢掉 —— 中文直接不显示。新增 `video/unicode.rs`（UTF-8 解码 + 二分查字形 + 绘制 + 豆腐块）与生成的字库 `video/cjk.bin`（**GNU Unifont**，OFL-1.1：GB2312 全集 ∪ 仓库非 ASCII 字符 ≈ 7500 字 / 276 KB，定长 37 字节记录、**宽度随字形存**，故内核不必维护 East Asian Width 表）。终端行模型从「字节 = 一列」改为**按显示列**：`append_cp` 按列数判满行、渲染逐字符推进 8/16 px、光标按字节下标折算显示位置且下划线宽度取字符宽度、退格/←/→ 走 `prev_index`/`next_index` 不切开多字节字符。验证：`screendump` 截图确认内核启动行与 Ring 3 shell 行都正确显示汉字与全角标点、宽窄混排对齐（**内核侧字库已于第 54 行 G3c 卸除** —— 字库与汉字渲染现在归用户态 `gfx_srv`） | ✅ |
| 43 | **可执行文件加载（ELF + 运行时 spawn）**（**E1**）：此前所有域跑的是同一份编译期嵌入的扁平二进制（`load_user_program` 拷到 `USER_BASE`，用户态 `_start(domain_id)` 按域分流），既跑不了用户编的程序，也没有"每程序独立地址空间"。新增内核 **ELF64 加载器**（`elf.rs`：magic/`ELFCLASS64`/`ET_EXEC`/`EM_X86_64`/`phentsize=56`/`phnum≤32`、每段 `filesz≤memsz`+文件不越界+段落在 `[USER_SPACE_BASE, USER_SPACE_END)`、**入口必须落在已载入段内**；不分配资源、不 panic）与 `exec.rs`（建域 + 逐段映射 + 栈 + 起任务），新 syscall `SYS_SPAWN_ELF(37)`（`Capability::Spawn` 门禁，返回新域 id；镜像字节来自用户态故校验全在核内，并按页确认缓冲**已映射**）。配套地基修正：`MAX_TASKS` 16→32 + `HEAP_SIZE` 1→4 MiB（每任务 32 KiB 内核栈来自内核堆）、`spawn` 满表改 `try_spawn_user` 返回 false（运行时用户可触发路径不 panic）、**`Domain::new` 显式跳过 P4[1]**（否则运行时建域会与调用者共用用户空间页表 → 无隔离且 `PageAlreadyMapped`）、`USER_STACK_TOP/PAGES` 提到 `paging` 作唯一来源。演示程序 `user/hello` 是**独立 crate/独立 ELF**，自测 FS-27 把它写进 `/tmp` 再从**文件**读回加载。实测：314 s、零失败，`FS27 exec loaded 5568 bytes -> domain 14` + 子程序 `exec: … 我的域 = 14, 入口 = 0x8000000000`（入口正是其链接地址）；内核新增 4 个 ELF 解析单测（`cargo test --lib -p morion-kernel` 全过） | ✅ |
| 44 | **用户态运行库 libmorion + `run` 命令**（**E2a**）：抽出 **libmorion**（`user/libmorion`，crate 名 `morion`）—— `syscall`（syscall 封装 + 打印 + `domain_id()`）与 `vfs`（libvfs）从 `morion-user` 移入库，库另提供入口样板 `_start(domain_id)`（放 `.text._start`，`ENTRY(_start)`）+ `#[panic_handler]`，程序只实现 `morion_main(domain_id)`（crt0 把域 id 交给它，返回即退出）—— `morion-user` 与 `morion-hello` 都依赖它，`hello` 从"自带 syscall 桩"瘦成 20 行主逻辑。新增 `exec::spawn_file(path)`：`vfs::open` → 分块读进本域内存 → `SYS_SPAWN_ELF`；**经一页中转**而不是把每个暂存页都共享出去（否则几百 KB 的程序要占几十个共享帧槽位，内核只有 64 个），且对同一 (页, 域) 只 `share_page` 一次、`alloc_page` 前先用 `sys_virt_to_phys` 判已映射 —— 两处漏了都会在**第二次** `run` 时撞 `PageAlreadyMapped` panic。**跨进程那处也漏过**：中转页地址原先所有客户端共用一个固定 vaddr，而 `SYS_SHARE_PAGE` 是映射进目标服务域的**同一地址** —— app 自测的 FS-27 共享给 fat32_srv 之后，shell 再 `run` 同一张盘就在服务域同址撞 `PageAlreadyMapped`（表现为跑完 `SELFTEST DONE` 后 `run` 必崩）。现按**调用方域 id 错开**中转页地址（与 `RESULT_BUF`/`SHELL_RESULT_BUF` 同一做法）。shell 新增 **`run <file>`** 命令（并补 `Capability::Spawn`），把"可执行文件加载"从自测里的证据变成**用户可见的功能**；FS-27 自测改为从**磁盘文件** `/hello.mex` 走同一条 `spawn_file` 路径（不再内嵌镜像、不再经 tmpfs 运输）。构建：`make hello`；`$(NVME_IMG)` 依赖 `$(HELLO_ELF)` 并 `mcopy` 成 `::/hello.mex`（回归脚本也会就地注入，免去"先 make 一遍镜像"的隐含前提）。实测：交互 `run /hello.mex` → `run: loaded /hello.mex -> new domain 14` 且子程序打印 `exec: … 我的域 = 14, 入口 = 0x8000000000`；全量回归零失败 | ✅ |
| 45 | **域销毁 / 退出即回收 + 服务拆成独立程序**（**E2b**，三步）：**① 域销毁（地基）** —— 域表改 `Vec<Option<Domain>>` + `slot_for` **复用空槽**（域 id 是各全局表下标，单调增长会越界 `irq::ANY_MASK`），`domain::destroy` 顺序 = 摘域表槽位 → `paging::free_user_space`（遍历 P4[1] 逐页归还 + 回收页表帧）→ 清 `cap/ipc/pager/irq` 按域行 → `scheduler::remove_domain`（摘任务 + 唤醒等它的域）；帧记账规则 = `frame_allocator::release_user_frame`（登记过引用计数的按计数递减、**未登记**的镜像页/栈帧/页表帧视为独占直接归还）；新 syscall `SYS_DOMAIN_DESTROY(38)`（门禁 `Spawn` 且 `pager::of(target)==调用者`）/`SYS_DOMAIN_COUNT(39)`/`SYS_FRAME_FREE(40)`。**② 退出即回收** —— `exit_current` 若为本域最后一个任务则 `domain::request_destroy` **只登记**（不能就地拆自己正在用的栈/页表），由时钟 `tick` 开头 `reclaim_pending` 在别的任务上下文销毁；引导期服务域走白名单（`is_boot`/`BOOT_DOMAINS=14`）永不自动销毁。**③ 服务拆成独立程序** —— 新建 `user/srv`（crate `morion-srv`）：14 个服务各一个 `[[bin]]` → **各一份独立 ELF**，各模块 `#[cfg(feature="svc-<name>")]` 门控（一个 bin 只编自己的服务 + `common`），删掉 17814 行单文件 `user/src/main.rs` 与 `morion-user`；内核改 `SERVICE_ELFS` 表 + `exec::spawn_elf_at(domain, image)`（不建域/不登记全局表）逐个载入**各自固定域**，删 `load_user_program`/`USER_PROGRAM`；每个程序入口打印 `[up] <name> (domain N)`。验证：内核单测 12 项全过；FS-28 `exit-reclaim OK (domain 14 reused 8x, frames stable)`；启动 `[OK] 14 service ELFs loaded (embedded)` + 14 行 `[up]`；全量回归 `SELFTEST DONE`×1、`FAILED`/`PANIC` 0、`irq_cmds==cmds` 且 `poll_cmds=0`、宿主 `sgdisk -v` "No problems found" | ✅ |
| 46 | **服务生命周期收口 ①：用户页 W^X**（**E3a**）：E1 起就记着的一笔 —— `map_user_page` 原先没有权限参数，所有用户页都可写、可执行。本轮：`elf::parse` 解析 `p_flags` 并**拒绝 `PF_W\|PF_X` 的段**（镜像侧）；`paging` 引入 `UserPagePerm { ReadOnly, ReadWrite, ReadExecute }`，`map_user_page` 带权限参数（`ReadOnly`/`ReadWrite` 置 `NO_EXECUTE`，仅 `ReadExecute` 可执行且绝不置 `WRITABLE`），`paging::init` 开 **`EFER.NXE`**（CPUID 无 NX 时告警并跳过）；`exec::map_image` 改**两遍**（先按「页权限并集」建映射、再拷内容，避免事后改页表项），并集为 W+X 的页**拒绝加载**（不静默降级成 RWX）；`user/linker.ld` 在 `.data` 前 `ALIGN(4096)` —— 否则 `.text/.rodata`(RX) 与 `.data/.bss`(RW) 会落在**同一页**（实测改前 `sender.elf` 三段全挤在 `0x…000..0x7d8`，页级 W^X 不可能满足）。顺带补上 W^X 引入的新失败模式：用户态 `P=1` 保护违例（写只读页 / 执行 NX 页）**终止该任务**，而不是转给分页器（那样会让它去映射一个**已映射**的页 → 内核 `PageAlreadyMapped` panic）。验证：内核单测 15 项（新增 W^X 位不变式、三种权限的期望位、W+X 段被拒）；全量回归 `SELFTEST DONE`×1、`FAILED`/`PANIC` 0、`irq_cmds==cmds` 且 `poll_cmds=0`、宿主 `sgdisk -v` 无问题 | ✅ |
| 47 | **服务生命周期收口 ②：服务移出内核镜像（引导模块）**（**E3b**）：14 份服务 ELF 原先由 `include_bytes!` 嵌进内核（`SERVICE_ELFS`），内核体积随服务数线性膨胀。改为：**引导器**在 `exit_boot_services` 之前用 UEFI 文件系统从**自己所在的 ESP**（`\EFI\morion\services\<name>.elf`）读入镜像，各拷进 `LOADER_DATA` 页（内核帧分配器只放行 `CONVENTIONAL`，故这些帧天然被保留），再把 `ServiceModule { domain, addr, len }` 表经**扩展的 `BootInfo`**（`version 2 → 3`，新增 `svc_addr/svc_count/svc_entry_size`）交给内核；内核删掉 `SERVICE_ELFS`，改遍历 `BootInfo::service_modules()` 并逐个 `exec::spawn_elf_at`（以物理地址给出的镜像先过 `paging::is_identity_mapped`）。构建：内核不再依赖服务 ELF，改由 `iso` 依赖 `$(SRV_STAMP)` 并把 14 份 `mcopy` 进 ESP。**内核 ELF 702200 → 345376 字节（−51%）**。踩到并修掉两个"引导器第一次读文件/分配内存"才会暴露的坑：① 引导器的全局分配器**必须显式 `uefi::allocator::init(&mut st)`**（`#[entry]` 不代为登记；不初始化就在第一次 `Vec`/`String` 分配时 `#UD`）；② `uefi::fs::FileSystem::read` 的 `vec![0; file_size]` 会在异种卷（ISO9660）上 `capacity overflow` panic → 改走**裸 `SimpleFileSystem` 协议**读取 + 8 MiB 上限。顺带把引导期进度与失败原因镜像到 **COM1**（原先只画帧缓冲，headless 下失败表现为"日志停在 BdsDxe"，无从定位）。验证：`[boot] service modules loaded: 14` + `[OK] 14 service ELFs loaded (boot modules)` + `[up]` × 14；全量回归 `SELFTEST DONE`×1、`FAILED`/`PANIC` 0、`irq_cmds==cmds` 且 `poll_cmds=0`、宿主 `sgdisk -v` "No problems found" | ✅ |
| 48 | **服务生命周期收口 ③：`init` 与监督重启（E3c）**：新增域 14 `init`（[`user/srv/src/init.rs`](../../user/srv/src/init.rs) + `svc-init` 门控 + 第 15 个引导模块）与两个 syscall —— `SYS_DOMAIN_ALIVE(42)`（该域是否还有存活任务）与 `SYS_SPAWN_ELF_AT(41)`（在**指定域**里加载并启动：先验镜像 → 目标域须存在且**无存活任务** → `domain::reset` 清用户地址空间 → `scheduler::reap_terminated` 摘已终止任务（不摘会每轮重启漏掉一份 32 KiB 内核栈，迟早占满 `MAX_TASKS`）→ 再映射新镜像，故**域号不变**）。监督者每 40 ms 巡检 `echo` / `kbd` / `mount_srv` / `tmpfs_srv` / `ext2_srv` / `exfat_srv`，实例没了就从 FAT32 根盘 `/system/services/<name>.elf` 读回镜像原地拉起（`BOOT_DOMAINS` 14 → 15）。**自测 FS-29**：app 用 `sys_send(3, ECHO_QUIT_TAG)` 让 echo 自己 `SYS_EXIT` → 断言它一度"没有存活任务" → 等 init 拉起 → 断言**域号仍是 3**、新实例能正常回显、存活域数不变。**取证**：`init: restarted echo (domain 3, total 1)` + `app: FS29 supervisor restart OK`；`SELFTEST DONE`×1、`FAILED`/`PANIC` 0、`irq_cmds == cmds = 28672` 且 `poll_cmds = 0`、宿主 `sgdisk -v` "No problems found"、启动 `[OK] 15 service ELFs loaded (boot modules)` + `[up]` × 15 | ✅ |
| 49 | **服务生命周期收口 ④：重启不依赖盘**（**E3c 后续**）：新增 `SYS_SPAWN_ELF_MODULE(43)`（`rdi=域号`）—— 与 `SYS_SPAWN_ELF_AT` 共用同一套「验镜像 → 目标域无存活任务 → `domain::reset` → `reap_terminated` → 起任务」流程（抽成 `restart_in_place`），区别只在镜像来源：内核按域号去 `bootinfo::get().service_modules()`（E3b 交来的 `LOADER_DATA` 镜像）里取，过 `is_identity_mapped` 后映射，**不依赖磁盘**。init 重启**先试内存镜像、失败回退盘**并打印来源；监督集 6 → 9（新增 `pager / fat32_srv / mfs_srv`），于是「读盘要靠文件服务、文件服务死了没法自救」的鸡生蛋问题不复存在；唯一排除 `block_srv`（`domain::reset` 会释放内核为它映射的 NVMe 配置/DMA 帧、甚至把 BAR0 的 MMIO 地址当 RAM 交出）。回归：`init: restarted echo (domain 3, total 1, from memory)` | ✅ |
| 50 | **图形子系统 G1：帧缓冲用户态化**：把**屏幕**从内核搬到用户态服务 `gfx_srv`（域 15）—— `domain::create()` 增域 + `BOOT_DOMAINS` 15 → 16 + `cap/ipc/pager::init` 16 + `SERVICE_FILES`/`SRV_NAMES` 加 `gfx_srv`；新增无参能力 `Fb`（`CAP_KIND_FB=5`）与三个 syscall：`SYS_FB_INFO(44)`（写回 `FbInfo { addr, width, height, stride, bpp }`）/`SYS_FB_MAP(45)`（把整块帧缓冲按 4 KiB 非缓存页映射进本域，**先整段查重**再映射，避免半途映射与 `PageAlreadyMapped`）/`SYS_FB_TAKEOVER(46)`（宣告接管）。内核 `video` 加 `FB_TAKEN_OVER` 原子标志，置位后内核**不再画帧缓冲**：`print`/`print_logo`/`clear_screen` 直接跳过、`redraw`/`redraw_input_line` 成空操作，`print` 仍写 COM1（headless 回归不受影响）；**输入编辑照旧**（`term_put` 等只跳过重绘，见第 53 行）；`gfx_srv` 取几何 → 映射到 `USER_SPACE_BASE + 1 GiB` → 画测试图案（全屏底色 + 居中色块）→ **回读校验**（四角/中心像素等于写入值）→ 接管 → 重画。顺带把 init 巡检改成**两连击去抖**（连续两轮确认无任务才重启）—— G1 让打印与内存重启都变快，E3c 的 20 ms 轮询方（FS-29）会错过极短的死亡窗口，去抖让死亡状态至少持续一个巡检周期。回归：`gfx: framebuffer 1280x800 stride=1280 phys=0x80000000` + `gfx: 1280x800 text console ready (kernel console detached)` | ✅ |
| 51 | **图形子系统 G2：绘制原语 + 共享表面 + `libmorion::gfx`**：`gfx_srv` 加请求循环（`sys_recv_msg`/`sys_reply`）与三个原语 `GFX_OP_FILL`/`GFX_OP_RECT`/`GFX_OP_BLIT`（+ `GFX_OP_PING`），循环**在接管之后**才起，故客户端首条请求必然落在屏幕已归用户态之后；新增客户端库 [`user/libmorion/src/gfx.rs`](../../user/libmorion/src/gfx.rs)（协议 `GfxReq`/`GFX_TAG`/`GFX_OP_*` + `Surface` 分配/共享/像素/`rect`/`blit` + 屏幕级 `fill_screen`/`screen_rect`/`ping`）。表面按域 id 错开（`SURFACE_BASE = USER_BASE + 64 MiB`，步长 4 MiB，上限 1 MiB），避免多客户端把表面共享到服务域同一 VA 撞 `PageAlreadyMapped`。**关键取证**：`GFX_OP_BLIT` 拷完**回读帧缓冲**抽 5 点与表面比对，全等才回 1 —— 无显示器也能断言"真画上去了"。引导期给 app/shell 授 `SendTo(gfx_srv)` + `MapInto(gfx_srv)`。自测 **GS-1**（app）：`fill_screen`+`screen_rect` → 160×120 表面四条竖直色带 → 客户端回读 → `blit` 到 (16,16) → `app: GS1 gfx primitives + shared surface OK (blit verified on framebuffer)`。**顺带修掉一个静默坑**：app 的 16 个能力槽被新增的 `SendTo/MapInto(gfx_srv)` 占满，导致其后的 `SendTo(echo)` 授权静默失败（FS-29 报 `send quit to echo FAILED`）—— `CAP_SLOTS` 16 → 32，且 `grant` 槽满时打印 `[WARN] capability table full: grant dropped`，不再无声丢授权 | ✅ |
| 52 | **图形子系统 G3a：服务内终端 + 文本渲染外移**：字库归用户态 —— `user/srv/src/gfx/` 新增 `mod.rs`（`Fb` 视图）/`font.rs`（ASCII 8×16 字模表）/`glyphs.rs`（UTF-8 解码 + 字形二分查找 + 显示宽度）/`term.rs`（按**显示列**排版：光标、换行、滚动、清屏、`\r`/`\t`），`cjk.bin`（≈276 KB）`git mv` 进服务（内核 `unicode.rs` 暂留但改指用户态那份，G3c 删）。`gfx_srv` 接管后清屏用服务内终端写横幅。**落笔即校验**：每字符整格逐像素「算色 → 写 → 读回比对」，不一致回 0。新协议 `GFX_OP_TEXT(4)`/`CLEAR(5)`/`MOVE(6)`/`QUERY(7)`（文本经**共享页**传 —— 本域窗口 +1 MiB 一页，不塞 payload；`MOVE` 越界拒而不夹取）；客户端 `morion::gfx::{print, clear_screen, move_cursor, cursor}`。自测 **GT-1**：`TEXT("GT-1 ")` 断言光标列 = 5、`TEXT("汉字宽字符")` 断言列 = 15（5×2 列）→ `app: GT1 text console OK (layout cols verified, framebuffer pixel readback matched)` | ✅ |
| 53 | **图形子系统 G3b：shell 输出上屏**：内核加 `SYS_CONSOLE_READY(47)`（无能力门禁，读 `video::FB_TAKEN_OVER`）—— 客户端不必用一次 `SYS_CALL` 白等图形服务。`libmorion::syscall` 把打印唯一出口收成 `sink()`（`SYS_PUTS` → 内核终端 + COM1，**可选**镜像给 `gfx::print`），开关 `screen_mirror_on()` 按进程 opt-in（只有 shell 打开；自测成千上万条打印不该每条多一次 IPC 往返）。shell 启动有界等待控制台（`CONSOLE_WAIT_MS = 1000`，1 ms 一次查 `SYS_CONSOLE_READY`，到点退回只写串口）→ 确认 `SYS_CONSOLE_READY` 且 `sys_domain_alive(15)`（镜像走 `SYS_CALL`，目标没活任务会一直等回复）→ 开镜像；随后用 `GFX_OP_QUERY` 问光标、`row > 0` 打串口行 `shell: screen console mirror OK (gfx_srv cursor advanced)`（盲测自证）。**接管只停重绘、不停输入**：`term_put`（含回车提交）/退格/左右移/↑↓ 照常改状态并唤醒 `SYS_READLINE` —— 曾经这些函数在接管后一律早退，回车不再提交输入行，shell 永远收不到命令（表现为"终端卡死"），后来收成「只让 `redraw`/`redraw_input_line` 空操作」才对。已用 QEMU monitor `sendkey` 无头实测：注入 `h e l p ⏎` → 串口出完整命令列表；注入带退格的 `echo hi` → 出 `hi`。已知限制归 G4：输入行回显仍在**内核**终端，屏幕上打字看不见；屏幕控制台无行级保护 | ✅ |
| 54 | **图形子系统 G3c：内核卸 CJK 字库（−276 KB）**：内核侧 `cjk.bin` 的 `include_bytes!`（275983 字节）、定长 37 字节记录的二分查表（`Glyph`/`glyph`）与「有字形就按字形宽度排版」那条路径全部删除。留下接管前那几秒 + panic 屏够用的最小集：UTF-8 `decode`/`prev_index`/`next_index` **原样保留**（退格与 ←/→ 不切开多字节字符）、`width`/`str_width` 改按**东亚宽度**粗判（ASCII 1 格、汉字类 2 格、控制字符 0 格，与用户态 `gfx_srv` 口径一致，接管前后列数不突变）、`draw` 非 ASCII 画**空心豆腐块**（仍按 2 格占位）。**内核 ELF 347376 → 70504 字节（−276872，≈ −80%）**，`cjk.bin` 只剩 `user/srv/src/gfx/cjk.bin` 一份。代价（已知且接受）：`gfx_srv` 接管前的几秒与 panic 屏上中文是豆腐块；**COM1 全程原样 UTF-8**（`print` 不经过本模块），headless 回归判据不变。顺带补 4 条 host 单测锁住宽度口径 / 混排列数 / 字符边界 / 截断序列（内核单测 16 → 20） | ✅ |
| 55 | **图形子系统 G4：输入搬出内核（行编辑外移）**：内核侧删光输入机件 —— `term_put`/`term_backspace`/`term_left`/`term_right`/`scroll_view_up/down`/`input_read`/输入行队列/`INPUT_BASE`（行内提示符）/输入输出隔离（`input_detach`+`input_reattach`+`IN_SAVE_*`）/跨行累积 `IN_ACCUM`/`CURSOR_X,Y`+`set_cursor`/历史区光标导航（`CUR_ROW`/`CUR_COL`/`SCROLL_OFFSET`），`scheduler::is_waiting_on` 也一并删除；`video` 从此只有「512 行历史环 + 一行当前输出」，`print` 在接管后只写 COM1（内核终端只剩引导期日志与 panic 屏）。新增 [`key.rs`](../../kernel/src/key.rs)（64 字节环形键队列，满则丢新键）+ `SYS_KEY_PUSH(48)` / `SYS_KEY_READ(49)`（阻塞取键，`wake_one(KEY_WAIT)`，原名 `INPUT_WAIT`）；15..20 与 27 号 syscall **退役不再分配**。`kbd_srv` 只做 scancode→字节（可打印 / 退格 `0x08` / 回车 `'\n'`，方向键丢弃）；行编辑与回显落在 [`morion::console::readline`](../../user/libmorion/src/console.rs)（内核只搬字节；放客户端是因为 `gfx_srv` 单线程，服务端阻塞等键会饿死 app 自测的绘图请求）；`Term::write` 支持 `\b`（左移一列 + 涂背景，走逐像素回读）供退格擦屏；shell 的 `clear` 改清屏幕控制台。**顺带修掉一个真实竞态**：`gfx_srv` 原先「整屏绘制 → 回读校验 → 接管」，而接管前内核仍在整幅重绘，校验点会被擦成背景渐变 → 假失败（实测 `gfx: framebuffer readback FAILED`，随即 shell 报无控制台）；改为「顶部带 `probe` 探测 → 接管 → 独占后 `paint`+`verify`」。内核 ELF 70504 → 66040 字节。运行期证据（QEMU monitor `sendkey`）：`help⏎` → 回显 + 完整命令列表；`echo hiz`+退格+`⏎` → `echo hiz\x08` + `hi` | ✅ |
| 56 | **图形自测提前（g3b-reorder）**：把 app 自测的图形取证 **GS-1 / GT-1** 从 `run()` 的**末尾**（在 ~6 分钟的 NVMe FS 压测之后）挪到**最前**（共享结果页之后、第 1 条 FS 用例之前）—— 图形是唯一"看屏幕"的取证，提前跑让每次回归/开发都能**立刻**拿到图形结果，不必干等 FS 全套。纯重排，两处仍是"失败即 `return`"的语义（图形回归在开头 fail-fast，不被 FS 结果拖到最后）；`gfx_srv`（域 15）后启动，首个 `ipc::call` 会等到它接管并进入请求循环，无需自旋。顺带修掉 [`morion::console::readline`](../../user/libmorion/src/console.rs) 里一处 `clippy::collapsible_match`（内层 `if len < buf.len()` 折进 match guard），`make clippy -- -D warnings` 恢复全绿。验证：GS-1/GT-1 现出现在日志第 ~142 / ~144 行（shell 自证之后、FS 压测之前），且 `SELFTEST DONE` 与 `FAILED`/`PANIC` 0 不变 | ✅ |
| 57 | **图形子系统 G6：图形服务自愈（监督重启 + 客户端会话重建）**：修掉「`gfx_srv` 一崩，shell 的 ipc 永久挂死、屏幕永久死」这个真实缺口。**内核三处**：① `ipc::call` 由无限阻塞改为**带超时轮询**（`CALL_POLL_MS = 200`）+ 目标域**无存活任务**时立即失败返回 `u64::MAX`（调用方阻塞在**自己的域**键上，服务死在回复前就再没人回它，是挂死根因）；② 帧缓冲登记为**内核保留区间**（`frame_allocator::pin_range`，`free_frame` 空操作）—— `SYS_FB_MAP` 走 `map_mmio` 不计引用计数，「同域重启」清地址空间时 `free_user_space` 会把它当独占帧释放（大内存下把显存交回分配器）；③ 「原地重启」新增**丢弃目标域邮箱里未处理的请求**（`restart_in_place` 加 `ipc::remove_domain`），否则新实例会去读旧请求里的悬空共享页而再崩。**客户端**（[`morion::gfx`](../../user/libmorion/src/gfx.rs)）：服务重启会清空它域内页表，共享过去的文本页/表面随之消失 —— `call` 收 `u64::MAX` 时作废会话；`ensure_shared` 重建**只重发 `share` 不再 `alloc`**、且先**有界等待服务活过来**（`reset` 之后重发才安全）；服务端对悬空共享页回新码 `GFX_REPLY_NO_SESSION(2)`，`print`/`blit` 据此**重建共享再试一次**（覆盖"重启落在两次调用之间、客户端没察觉"，shell 的常态）。**服务**：`GFX_OP_EXIT(8)` 自测钩子（**先回复再退出**），`text`/`blit` 对不在本域映射的共享页回 `NO_SESSION`。**init**：`gfx_srv(15)` 纳入 `SUPERVISED`（10 个）。**顺带**：GT-1 的列数断言原依赖**全局光标**，被 shell 的启动输出插队会偏大 → 改为**重试到干净窗口**（屏幕多客户端共享，不引入原子返回列数的协议）。**自测 GS-2**：杀 `gfx_srv` 两轮（① 空窗期不调用走 `NO_SESSION` 重建；② 空窗期调用走 `ipc::call` 快速失败），日志 `init: restarted gfx_srv (domain 15, total N, from memory)` ×2 + `app: GS2 gfx_srv restart + client session rebuild OK (screen recovered)`。回归：`SELFTEST DONE`×1、`FAILED`/`PANIC` 0、`irq_cmds == 28672` 且 `poll_cmds = 0`、宿主 `sgdisk -v` "No problems found" | ✅ |
| 58 | **驱动通用化 D1：通用设备授权**：把内核里 **NVMe 专属**的 bring-up 抽成**通用**原语，让"加新驱动不必改内核"。新增 [`kernel/src/device.rs`](../../kernel/src/device.rs)（**取代 `kernel/src/nvme.rs`**）：`DeviceGrant` 描述结构（BAR + 连续 DMA 块 + MSI-X 参数，**不含**设备语义）+ `GrantRequest` + `grant()`（映射 BAR/DMA/描述页、签发 `Mmio` 能力）+ `grant_empty()` 降级 + `enable_msix()`；**MSI 向量段改为按设备分配**（原来每台设备都从段首拿固定几条，只够一台 NVMe —— 现游标 `MSI_NEXT` 从 `idt::MSI_VECTOR_BASE` 递增、段尽则降级轮询）。`main.rs` 里 NVMe 只剩一条**声明式需求**（`bar_pages: 4 / dma_pages: 7 / msix_vectors: 3`）；`SYS_MSIX_ENABLE` 转调 `device::enable_msix()`。驱动侧 [`block_srv.rs`](../../user/srv/src/block_srv.rs)：读通用描述 + **自行推导队列布局**（`DMA_OFF_*` 页偏移，ASQ/ACQ/ISQ1/ICQ1/ISQ2/ICQ2/data）—— 设备专属知识搬回驱动域。**纯重构，行为零变化**：回归 `SELFTEST DONE`×1、`FAILED`/`PANIC` 0、`irq_cmds=28672 poll_cmds=0`（MSI 向量段仍 `0x50..0x52`）、`[OK] 16 service ELFs loaded`、`sgdisk` No problems found | ✅ |
| 59 | **驱动路线 N0：域表扩容 + `net_srv` 骨架**：为网络驱动腾出域号 —— `domain::BOOT_DOMAINS` 16 → **17**、内核 `main.rs` 多建一个域（16）、引导器 `SERVICE_FILES` 加 `(16, "net_srv")`、`Makefile` 的 `SRV_NAMES` 加 `net_srv`、`morion-srv` 新增 `net_srv` feature/`[[bin]]`、`init` 监督集加 `(16, "net_srv")`（11 个）。内核 `ipc::init`/`cap::init`/`pager::init` 由**字面量 16 改为 `domain::BOOT_DOMAINS`** —— 这些表按域 id 下标访问，扩域后若表长不同步会**越界 panic**。`net_srv` 本步只是骨架（报到 + `sys_sleep` 保活），N2 才填 virtio-net 驱动。**验证**：启动日志 `[OK] 17 service ELFs loaded (boot modules)`、`[up] net_srv (domain 16)`、`init: supervising …/net_srv`；全量回归 `SELFTEST DONE`×1、`FAILED`/`PANIC` 0、`irq_cmds=28672 poll_cmds=0`、`sgdisk` No problems found（运行时 spawn 的域号随之 16 → 17，FS-28 用动态基线故无需改） | ✅ |
| 60 | **驱动路线 N1：PCI 通用查找 + 网卡设备声明**：`arch/pci.rs` 把 `read_bar0` 抽成通用 `read_bar(index)`（`0..=5`）并新增按类查找 `find_net`（网络控制器 class `0x02` + vendor `1AF4` + device `1041`/`1000` → 返回 **BAR4**，即 virtio-modern 的 common/notify/device/isr 配置区）。**修一个真坑**：高于 4 GiB 的 64 位 BAR（virtio-net 的 BAR4 = `0xC000000000`）低 dword 只剩标志位，若拿低 dword 判"未实现"会把它误判为不存在 → 改为先拼出完整 64 位地址再判 0。`main.rs` 给域 16 加一条**声明式需求**（与 NVMe 同款 `device::grant`）`bar_pages: 4 / dma_pages: 8 / msix_vectors: 2 / label: "net"`；`net_srv` 读 `DeviceGrant` 打印取证。QEMU（`make run-nvme` 与 `scripts/fs-regress.sh`）加 `-netdev user,id=n0 -device virtio-net-pci,netdev=n0,mac=52:54:00:12:34:56`。**已知缺口（→ N2）**：virtio-net 的 **MSI-X 表在 BAR1**（与设备 BAR 不同根），D1 的 `grant` 目前只映射一根 BAR 且要求 `table_bir == 0` → 现**降级轮询**（日志 `net: MSI-X table in BAR1, not BAR0 -> polling`）。**验证**：`[OK] virtio-net modern BAR4=0x000000C000000000`、`net: device grant bar_vaddr=0x8000820000 … dma_bytes=32768`；全量回归 `SELFTEST DONE`×1、`FAILED`/`PANIC` 0、`[OK] 17 service ELFs loaded`、`irq_cmds=28672 poll_cmds=0`、`sgdisk` No problems found | ✅ |
| 61 | **驱动路线 N2a：`net_srv` virtio-net bring-up + 轮询取帧**：新增内核窄接口 **`SYS_DEVICE_CONFIG_READ(50)`** + `device::config_read`：内核按 `domain → bus/dev/func` 绑定表（`grant` 时登记）只放行"读**自己那台**设备"的配置空间 dword，驱动据此**自行解析** virtio PCI 能力（common/notify/ISR/device 四个区域都在内核交给的 BAR 里；notify 另读 `notify_off_multiplier`），内核因此**不必懂 virtio 协议**。[`net_srv`](../../user/srv/src/net_srv.rs)：复位（写 0 等确认）→ `ACKNOWLEDGE|DRIVER` → 读设备特性并只接子集（必须 `VIRTIO_F_VERSION_1`，另取 `VIRTIO_NET_F_MAC`）→ `FEATURES_OK`（回读校验）→ 读 device cfg 取 **MAC** → 建 RX(0)/TX(1) virtqueue（desc/avail/used 三环排在内核交出的**连续 DMA 块**里，深度 8，环地址写**物理**地址）→ 投满 RX 缓冲 → `DRIVER_OK` → 轮询 used 环取帧 + 补投 + 统计。**取证**：`net: virtio-net up MAC=563412005452 num_queues=3 rx=8 tx=8`、`net: DRIVER_OK, RX buffers posted`，且回归里**真的收到帧**（`net: rx frames=1`）；全量回归不退化（`SELFTEST DONE`×1、`FAILED`/`PANIC` 0、`17 service ELFs`、`irq_cmds=28672 poll_cmds=0`、`sgdisk` No problems found）。**缺口（→ N2b）**：MSI-X 表在 BAR1，尚未中断化（现降级轮询） | ✅ |
| 62 | **驱动路线 N2b：`net_srv` MSI-X 中断化**：让 D1 的通用授权支持"**MSI-X 表不在设备 BAR 上**"—— `setup_msix` 按 MSI-X 能力的 `BIR` 用 `pci::read_bar` 读出那根 BAR，非缓存地映射到新窗口 **`DEVICE_MSIX_VADDR`**（`USER_BASE + 0x84_0000`，`device.rs`），把窗口基址写进**新增的** `DeviceGrant.msix_table_vaddr`（表与设备 BAR 同根时 = `bar_vaddr`，故 NVMe 行为不变）。[`net_srv`](../../user/srv/src/net_srv.rs)：写 MSI-X 表项（RX→表项 0、TX→表项 1，用 `msix_table_vaddr + msix_table_offset`）→ 设 `queue_msix_vector` → `sys_register_irq` 两条向量 → `SYS_MSIX_ENABLE` → 收帧走**中断**（`SYS_IRQ_POLL` 快路径 + `SYS_IRQ_WAIT` 阻塞，200 ms 超时回落重扫 used 环）；掩码按 `向量段基址 - MSI_VECTOR_BASE`（libmorion 新常量 `0x50`）整体左移 —— **向量段按设备分配**，NVMe 占 `0x50..0x52`、net 占 `0x53..0x54`。**取证**：`net: MSI-X prepared vectors=0x53..0x54 table_bar=1 table_vaddr=0x8000840000`、`dev: MSI-X enabled`、`net: MSI-X enabled vectors=0x53..0x54`；NVMe 完成路径不受影响（`irq_cmds=28672 poll_cmds=0`）；全量回归全绿 | ✅ |
| 63 | **驱动路线 N3：`net_srv` ARP 端到端自测**：`net_srv` 起来后自发一帧**广播 ARP 请求**（问 QEMU user-net 网关 `10.0.2.2` 的 MAC，源 `10.0.2.15`）→ 主循环收帧 → 校验以太类型 `0x0806` + oper=`reply` + 发送方 IP=网关 → 打 `NET1 virtio-net up, MAC=52:54:00:12:34:56, ARP reply OK`（同时验证 **TX（描述符 + avail + 门铃）→ 设备发包 → slirp 应答 → RX（used 环）**整条通路）。**踩到的坑**：virtio-net 包头长度对 **modern**（`VIRTIO_F_VERSION_1`）设备恒为 **12 字节**（`num_buffers` 总在；只有 legacy 未协商 `MRG_RXBUF` 才是 10）—— 按 10 拼包时设备**已发出**（`tx_used=1`）但 slirp 解包错位丢帧、无应答，改 12 后立刻收到应答。全量回归仍全绿 | ✅ |
| 64 | **驱动路线 D2：抽 `libdevice` 公共库（首批：驱动底座）**：新增 crate [`user/libdevice`](../../user/libdevice)（`#![no_std]`，零依赖），把"与我是服务还是飞地应用无关"的底座集中：`grant`（**唯一来源**的 `DeviceGrant` + `DEVICE_CFG_VADDR`/`DEVICE_GRANT_MAGIC` + `load()/is_valid()/page()`）、`mmio`（`rd8/16/32/64`、`wr8/16/32/64`、`fence()`）、`msix`（`write_table_entry`）。`block_srv`（NVMe）与 `net_srv`（virtio-net）**改为消费者**：各自删掉重复的 `DeviceGrant` 镜像、MMIO 读写函数、MSI-X 表项写入；`block_srv` 的 MSI-X 表基址改用 `DeviceGrant.msix_table_vaddr`（NVMe 表在 BAR0，值等于 `bar_vaddr`，行为不变）。workspace `members` / `user/srv` 依赖 / `Makefile` 的 `SRV_SRC` 同步。**验证**：全量回归 `SELFTEST DONE`×1、`FAILED`/`PANIC` 0、`NET1 … ARP reply OK`、NVMe `irq_cmds=28672 poll_cmds=0`、`sgdisk` No problems found。**注**：设备**语义**（NVMe 队列/协议状态机、virtio vring）留到有第二个消费者时再抽（D2b / 随 D3） | ✅ |
| 65 | **驱动路线 D3：第二个真实驱动 `virtio_blk_srv`**：用 D1 的**通用设备授权**驱动一台**新类型**设备（virtio-blk），全程**不改内核设备逻辑**。内核侧：`arch/pci.rs` 加 `find_virtio_blk`（存储控制器 class `0x01` + vendor `1AF4` + device `1042`/`1001` → **BAR4**）、`domain::BOOT_DOMAINS` 17 → **18**、`main.rs` 建域 17 并加一条声明式 `device::grant`（`bar_pages: 4 / dma_pages: 8 / msix_vectors: 2 / label: "vblk"`）；引导器 `SERVICE_FILES` / `Makefile` `SRV_NAMES` / `morion-srv` feature+`[[bin]]` / `lib.rs` 同步。驱动 [`virtio_blk_srv.rs`](../../user/srv/src/virtio_blk_srv.rs)（**self-contained**，与 `net_srv` 同款 virtio-modern：通过 `SYS_DEVICE_CONFIG_READ` 自解析能力 → 复位 → 协商（只接 `VIRTIO_F_VERSION_1`）→ 读 device cfg 取**容量** → 建**单个**请求队列（环在通用 DMA 块里）→ MSI-X 中断化（表在 BAR1，表项 0 → 向量 `0x55`）→ `DRIVER_OK`）。设备语义 = **三段式描述符链** `header(16B 设备只读) → data(512B，读时设备可写) → status(1B 设备可写)`；同步等完成（`used.idx` 变化，中断走 poll+wait 快路径、超时兜底）。**自测**：读扇区 0 校验宿主预写签名 + 写扇区 1 读回校验 → `VBLK1 virtio-blk OK, cap=2048, sector0 sig=MORION-VBLK-TST!, sig=ok, rw=ok`。QEMU（`make run-nvme` 与 `scripts/fs-regress.sh`）加 `-drive …id=vblk0 -device virtio-blk-pci,drive=vblk0`，盘（`build/vblk.img`，1 MiB）扇区 0 预写签名（`dd … conv=notrunc,sync`）。**踩到的坑**：`dd` 写签名时漏 `conv=notrunc` 会把 1 MiB 镜像**截断成 512 字节**（QEMU 只报 `cap=1` 扇区）→ 写扇区 1 越界，现象是 `sig=ok` 但 `rw=BAD`。**验证**：`[OK] 18 service ELFs loaded` + `[OK] virtio-blk modern BAR4=…` + `vblk: MSI-X enabled vector=0x55` + `VBLK1 … sig=ok, rw=ok`；全量回归 `SELFTEST DONE`×1、`FAILED`/`PANIC` 0、`NET1 … ARP reply OK`、NVMe `irq_cmds=28672 poll_cmds=0`、宿主 `sgdisk -v` No problems found | ✅ |
| 66 | **驱动路线 D2b：vring / virtio 传输层去重进 `libdevice::virtio`**：D2 只抽了底座（`grant`/`mmio`/`msix`），设备**语义**留到"有第二个消费者"再做 —— D3 带来了第二个 virtio 消费者（`net_srv` + `virtio_blk_srv` 各带一份 vring 代码），公共面自此可对照着抽。新增 [`libdevice/src/virtio.rs`](../../user/libdevice/src/virtio.rs)：`discover_caps`（能力链表 → common/notify/ISR/device 四区域）、`Caps`（common cfg 读写 + `reset`/`negotiate`/`failed`/`driver_ok`/`notify`/`read_isr`/`set_config_msix`）、`NegError`、`zero_page`、`setup_queue`、`Vq`（`set_desc`/`avail_push`/`kick`/`used_idx`/`used_elem`），以及常量（能力/`ST_*`/`C_*`/`DESC_F_*`/`NO_VECTOR`/`PAGE`）。两个驱动各删掉约 150 行重复（能力解析 / common cfg 访问 / 队列配置 / 环操作），只剩**设备语义**（网卡：包头长度 + ARP 报文 + 收帧回收；块设备：三段式请求链）。`discover_caps` 把「读 PCI 配置空间」做成参数 `Fn(u32) -> u32`（驱动传 `sys_device_config_read` 的闭包），`libdevice` 因此**保持零依赖**（飞地直通形态 E3 原样复用）。**行为零变化**：`net: virtio-net up MAC=… rx=8 tx=8` + `NET1 … ARP reply OK`、`VBLK1 virtio-blk OK, cap=2048, sig=ok, rw=ok`；全量回归 `SELFTEST DONE`×1、`FAILED`/`PANIC` 0、NVMe `irq_cmds=28672 poll_cmds=0`、宿主 `sgdisk -v` No problems found | ✅ |
| 67 | **驱动路线 D0：I/O 端口能力**：端口 syscall（`SYS_PORT_IN8/IN16/OUT8/OUT16`，22–25）此前**无门禁** —— 任何域都能读写任意 I/O 端口（真实缺口：能直接操作键盘控制器、CMOS、PIC 等）。本轮加 `Capability::IoPort(u16 base, u16 len)`：端口是**纯平坦地址空间**（没有 MMIO 那种页基址），故按**半开区间**授权而不是逐页（否则 IDE 的 8 个寄存器要占 8 个能力槽）；匹配用新增的 `cap::has_port(domain, port)`（区间匹配，与 `has` 的精确匹配不同）。四个 syscall 臂加门禁，**被拒返回 `u64::MAX`**（端口读只可能是 `0..=0xFF` / `0..=0xFFFF`，故哨兵不与真实值混淆）。`decode` 加 `kind 6 = CAP_KIND_IO_PORT`，`arg = (base << 16) | len`（要求 `len != 0` 且区间不越界）。引导期按需授权：`block_srv` `0x1F0..0x1F8`（IDE PIO 回退路径）、`mfs_srv` / `exfat_srv` `0x70..0x72`（CMOS RTC 写时间戳）。libmorion 加 `sys_port_in8_raw`（不截断，供自测断言被拒）。**自测**：app（无 `IoPort`）读 CMOS 数据口 `0x71` 必须被拒 → `app: D0 port capability gate OK (ungranted I/O port denied)`；内核单测加 1 条（区间半开 + 编码/越界拒绝，23 → 24）。**验证**：全量回归 `SELFTEST DONE`×1、`FAILED`/`PANIC` 0、NVMe `irq_cmds=28672 poll_cmds=0`、`sgdisk` No problems found；FS-13/FS-16 仍写得出节点时间戳 = 两处 `IoPort` 授权确实放行 | ✅ |
| 68 | **驱动路线 E1a：ACPI DMAR 探测**：内核此前**完全不碰 ACPI**，这是第一条 ACPI 路径 —— `RSDP → XSDT/RSDT → DMAR`（Intel VT-d 能力表，给 E1b/E1c 建重映射域用）。引导器在 `exit_boot_services` **之前**从 UEFI 配置表取 RSDP（优先 `ACPI2_GUID` 带 XSDT，退 `ACPI_GUID`），经 `BootInfo.rsdp_addr` 交给内核（布局 **version 3 → 4**，`BOOT_VERSION` 配套校验；`version < 4` 时该字段按"不可用"返回 0）。新增 [`kernel/src/arch/acpi.rs`](../../kernel/src/arch/acpi.rs)：`probe_dmar() -> DmarSummary`（RSDP 20 字节自校验和 → XSDT/RSDT 逐项找 `DMAR` → 解析重映射结构），全部物理访问前过 `is_identity_mapped`，畸形表只降级不 panic；纯函数 `parse_dmar`/`checksum_ok` 加 2 条单测（合成表 + 畸形表，24 → 26）。**踩到的坑**：DMAR 表体在 ACPI 表头后还有 12 字节（`Host Address Width` + `Flags` + `Reserved`），重映射结构从偏移 **48** 起而非 36 —— 按 36 解析会把 `Host Address Width` 当成 `type`，现象是"表找到了但 `drhd=0 rmrr=0`"。**取证**：无 IOMMU → `[OK] no ACPI DMAR (no IOMMU), VT-d disabled`（优雅降级）；`-machine q35 -device intel-iommu` → `[OK] ACPI DMAR found: len=128 aw=47 drhd=1 rmrr=0 checksum=ok` + `[OK]   DRHD[0] base=0x00000000FED90000 segment=0 include_pci_all=no scopes=8`。**注**：本机 QEMU 已是 11.x，`-machine intel-iommu=on` 属性**已被移除**，须用 `-device intel-iommu`。**验证**：全量回归 `SELFTEST DONE`×1、`FAILED`/`PANIC` 0、NVMe `irq_cmds=28672 poll_cmds=0`、`sgdisk` No problems found（无 IOMMU 时行为零变化） | ✅ |
| 69 | **驱动路线 E1b：VT-d DMA 重映射（把翻译打开）**：E1a 只探测，本轮真正打开 IOMMU。新增 [`kernel/src/arch/iommu.rs`](../../kernel/src/arch/iommu.rs)：按 `DRHD[0].reg_base`（QEMU `0xFED90000`，落在恒等映射内 → 直接以物理地址当虚拟地址 volatile 访问，同 [`arch/apic.rs`](../../kernel/src/arch/apic.rs) 访问 LAPIC）读 `VER/CAP/ECAP` → 选地址宽度（优先 39 位）→ 建**根表**（每总线一项）+ **上下文表**（每总线一张）+ **恒等二级页表**（AW=39 时顶层即 1 GiB 大页级，1 张表就覆盖前 4 GiB；AW=48 则 PML4 → PML3，2 张表）→ **每个枚举到的 PCI 功能点**写一条 `translated + 恒等` 上下文项（IOVA == 物理地址）→ `RTADDR` → `GCMD.SRTP` → `GCMD.TE`，回读 `GSTS.RTPS/TES` 确认。**口径**：`TE = 1` 后所有设备 DMA 都要查表，阶段一内核与既有驱动仍按物理地址 DMA，用**恒等翻译**放行 —— 行为零变化，且每个功能点在 IOMMU 里都有明确一项（不留"表里没有就放行"的隐式口子），这是 E1c 换**受限 IOVA 窗口**的前提。`Makefile` / `fs-regress.sh` 加 `IOMMU=1`（译成 `-machine q35 -device intel-iommu`）。**踩到的坑（关键）**：上下文项 `TT`（bits 3:2）取值写反 —— 按 Linux `CONTEXT_TT_*` / QEMU `VTD_CONTEXT_TT_*` 口径是 **`0b00` = translated（走二级页表）**、`0b01` = Device TLB、`0b10` = pass-through；写成 `0b01` 时 QEMU 直接报 `vtd_ce_type_check: DT specified but not supported` + `vtd_iommu_translate: detected translation failure (dev=00:02:00, iova=0x69a000)`，现象是 NVMe `Identify Controller FAILED`。注意 **virtio 设备默认绕过 IOMMU**，`VBLK1` 通过**不代表**翻译生效 —— 只有 NVMe 真正走查表，是这一步的证据来源。**取证**：`make run-nvme IOMMU=1` → `[OK] VT-d: IOMMU reg=0xFED90000 ver=1.0 sagaw=0x6 ecap=0xF02` + `[OK] VT-d: remap ON root=0x686000 ctx_buses=1 translated=8 (iova=identity 4GiB, aw=39) gsts=0xC0000000`；`-device intel-iommu` 下全量回归全绿（`SELFTEST DONE`×1、`FAILED`/`PANIC` 0、`irq_cmds == cmds == 28672` 且 `poll_cmds = 0`、`VBLK1 … sig=ok, rw=ok`、`NET1 … ARP reply OK`），且 **QEMU 侧零 VT-d 故障**；内核单测 26 → 29。**注**：本机 QEMU 11.x 有已知缺陷把 `ECAP.PT` 错放进 `CAP`（实测 `ecap=0x0F02`，bit 6 = 0），本步不依赖 pass-through 能力故不受影响 | ✅ |
| 70 | **驱动路线 E1c：受限 IOVA 窗口 + 越界 DMA 拒绝取证**：E1b 给每台设备都建了"恒等覆盖 4 GiB"的二级页表，本轮把**允许的 IOVA 集合**变成一条**显式窗口**。[`arch/iommu.rs`](../../kernel/src/arch/iommu.rs)：`build_identity_slpt` → `build_window_slpt(aw, limit)` + `fill_1g_ident(table, limit)`（每项过一遍 `window_permits`，**窗口外绝不建叶项**，这是隔离能力的全部依据）。**其余设备仍是 `[0, 4 GiB)` 恒等（行为零变化）；目标设备（NVMe）单列一张更小的窗口表 `[0, 3 GiB)`** —— 那张表就是 E2/E3 把飞地那台设备窗口继续收小的唯一落点，改它不波及其它设备。**目标为什么只能是 NVMe**：virtio 默认绕过 IOMMU（E1b 的坑），只有 NVMe 真走查表。**触发必须是"设备发起"的 DMA**：`block_srv` 在**卷扫描之后**提交一条 **1 扇区 NVMe 读、PRP1 = 3 GiB 整**（窗口外第一个地址；选 NVM 读而非 Admin Identify —— 卷扫描一路都在走同一条读路径）；探针走**有界轮询**、不碰中断模式、不计入 `nvme: stats`，故验收口径 `poll_cmds = 0` 与命令计数都不受影响。**取证路径**：越界 DMA 由用户态驱动在启动期发起，而内核没有任何周期性钩子 → 由**空闲任务**（[`main.rs`](../../kernel/src/main.rs) 的 `task_idle` 加一行）调 `poll_faults()` 读故障寄存器并打印（按"故障签名"去重、上限 8 条）。**三条易错口径（实测）**：① `FEDATA`／`FEADDR`／`FEUADDR`（0x3C/0x40/0x44）是**故障事件（MSI）的配置**寄存器、**不含**故障内容 —— SID／原因／故障地址在 **FRCD**（`0xB0 + 16*i`）；② 本机 QEMU 只置 `FSTS.PPF`（bit 1）而**不置** `FRI`（bit 0），故"有没有故障"必须按 `FSTS != 0` 判；③ 该 QEMU 只在故障中断**可投递**时才写 FRCD，我们没给 IOMMU 设备开 MSI，故内核侧 FRCD 为 0 —— 那一侧证据取 QEMU 自己的 stderr 行。**窗口必须严格 < 4 GiB**：该 QEMU 的 `intel-iommu` 只翻译 < 4 GiB 的 IOVA，**恰好 4 GiB 的 PRP 会落到系统地址空间**（实测既无 `vtd_iommu_translate` 日志、也不产生 FSTS 记录），故窗口取 3 GiB 而非 4 GiB。**取证**：`[OK] VT-d: remap ON … target=0x10/win=0xC0000000 …` + `IOMMU1 out-of-window DMA probe: prp=0xc0000000 window=[0,0xc0000000) probe=ok` + `[OK] VT-d: DMA refused target-sid=0x10 fsts=0x2 fectl=0x0 frcd[0]=0x0 (FRCD 未写: 故障中断未投递)`（同一处故障只报一次）；QEMU stderr（脚本丢弃 stderr，手测 `2>file` 才看得到）：`vtd_iova_to_sspte: detected sspte permission error (iova=0xc0000000, …)` + `vtd_iommu_translate: detected translation failure (dev=00:02:00, iova=0xc0000000)`。**验证**：同一次运行全量回归全绿（`SELFTEST DONE`×1、`FAILED`／`PANIC` 0、`irq_cmds == cmds == 28672` 且 `poll_cmds = 0`、`VBLK1 … sig=ok, rw=ok`、`NET1 … ARP reply OK`）；无 IOMMU 时窗口代码整段不执行、行为零变化（探针照跑，落到 q35 上不属于任何内存区的地址，写入被丢弃）；内核单测 29 → 31 | ✅ |
| 71 | **收口路线 V1：版本串 `SYS_UNAME(51)`**：新增系统调用报告系统名／release／构建号 —— 号 51 与转发臂在"并行接线层"里**预置**（见 [dev-workflow.md](dev-workflow.md) 的「并行接线层」；接线层本身见提交 `d3abfbd`），实现全部落在 [`kernel/src/version.rs`](../../kernel/src/version.rs)：`SYSTEM_NAME`／`VERSION`／`MACHINE`／`VARIANT`／`BUILD` 是**版本常量的唯一来源**（README 的「版本」段与 CHANGELOG 与它一致）。`handle` 先按 `is_user_address` 校验用户区间并核对缓冲长度（同 `SYS_FB_INFO` 口径，不信任调用方），再拷回并补结尾 NUL，返回写入字节数（不含 NUL），失败 `0`；`选择` `0` = `MorionOS <release> <machine>`、`1` = release、`2` = 构建号。构建号 = 构建时 git 短哈希，由 `Makefile` 注入 `MORION_BUILD`（无 git 时回落日期，手工 `cargo` 构建回落 `dev`）。用户态封装 `morion::syscall::sys_uname`；[`shell.rs`](../../user/srv/src/shell.rs) 加 `uname`／`version` 命令，并在启动时打一行版本串（自动化回归无需交互即可读到）。**取证**：`MorionOS v0.4.0 (build d3abfbd)`。**注**：变体选择用 `option_env!("MORION_NOGUI")` 而非 `--cfg` —— 后者在 `clippy -D warnings` 下会触发 `unexpected_cfgs`（未在 `build.rs` 声明） | ✅ |
| 72 | **收口路线 V2：无图形变体**：`make NOGUI=1 …` 注入编译期环境变量 `MORION_NOGUI`（内核 `version.rs` 的 `IS_NOGUI` 与用户态 `morion::syscall::NOGUI` **同一约定**）→ release 串带 `-nogui`、**shell 不开屏幕镜像**（输入／回显退回串口；`readline` 本就只依赖 `SYS_KEY_READ` ＋ `sink`，不依赖 `gfx_srv`）、产物落在**独立输出子目录** `build/nogui/`（`OUT_DIR ?= $(if $(NOGUI),build/nogui,build)`，切换变体不必 `make clean`）。**与路线图 D8 原文的差异（有意）**：当时 `gfx_srv` **仍照常加载** —— 引导器服务表写死 26 项、init 又监督域 15，真正"不启"要动 boot／kernel／init 的公共文件，且会让「26 个服务 ELF」判据变 25；故本步只关**屏幕镜像**这条用户可见图形路径，其余服务与**全量回归口径不变**。**验收**：`NOGUI=1 make QEMU=/bin/true run-nvme` + `OUT_DIR=build/nogui bash scripts/fs-regress.sh` 全绿 | ✅ |
| 73 | **驱动路线 D1b：运行期设备授权 `SYS_DEVICE_INFO(52)`／`SYS_DEVICE_GRANT(53)`**：把设备授权从 boot 期**声明式**改成**运行期 syscall**（号与转发臂同样在接线层预置，实现全在 [`device.rs`](../../kernel/src/device.rs)）。`syscall_info` 回打包的 `vendor`／`device`／`class`；`syscall_grant` 做**能力门禁**（须持有该设备 BAR 的 `Mmio` 凭证，由 `grant()` 一并签发；被拒时打印 `dev: device grant denied (no Mmio capability)` 并回 `0`）→ 幂等确认描述页 `magic` → 返回描述页在本域的虚拟地址。`a1` = `DEVICE_SELF`（`u64::MAX`；**不能用 `0`** —— 它是合法的 `00:00.0`）或显式 `pci_addr`（bus／dev／func 打包），显式地址必须**精确匹配本域绑定**（别的设备不认领）。`DeviceBinding` 增 `bar_paddr`／`cfg_paddr`；用户侧 [`libdevice/src/grant.rs`](../../user/libdevice/src/grant.rs) 的 `DeviceGrant::load()` 改为先发 `SYS_DEVICE_GRANT` 再读描述（**libdevice 仍零依赖**：本地编号 ＋ 裸 `syscall` 指令），因此三个驱动（NVMe／`net_srv`／`virtio_blk_srv`）**零改动**即完成迁移；被拒／无设备时回全零描述，与旧行为"读到 `grant_empty` 全零页"一致。**注**：设备资源仍在 boot 期由声明式 `grant()` 一次性备好（域号是 ABI、域在 boot 期即建好，运行期重复分配会与既有映射冲突）；运行期 syscall 提供的是**申请 ＋ 门禁 ＋ 幂等确认**的完整语义。**验证**：行为与改造前逐字一致（`irq_cmds == cmds == 28672`、`poll_cmds = 0`、`NET1 … ARP reply OK`、`VBLK1 … sig=ok, rw=ok`）；内核单测 31 → 34 | ✅ |
| 74 | **驱动路线 D4：`ahci_srv`（SATA/AHCI 只读）**：内核 `arch/pci.rs` 加 `find_ahci`（大容量存储类 `01:06:01` → **BAR5 = ABAR**）、`BOOT_DOMAINS` 18 → **19**、`main.rs` 建域 18 + 一行声明式 `device::grant`（`label: "ahci"`, `bar_pages: 2`, `dma_pages: 6`, **`msix_vectors: 0`**）；驱动 [`ahci_srv`](../user/srv/src/ahci_srv.rs)（域 18，self-contained，仍走 `DeviceGrant::load()` 运行期申请）：`GHC.AE` → 遍历 `PI` 选端口（`PxSSTS.DET==3` 且 `PxSIG==0101h`，跳过 ATAPI / 端口倍增器）→ 建命令列表(1 KiB)/Received FIS(256 B)/命令表(1 KiB)/数据页（页对齐天然满足）→ 启动端口 → `IDENTIFY DEVICE(0xEC)` 判类型取容量 → `READ DMA EXT(0x25, LBA48)` 读扇区 0。**关键取舍**：本仓库只有 MSI-X 一条中断通路（无 INTx、无 MSI 非 X），而 AHCI 常态用 INTx/MSI → 第一版**全轮询**（`PxCI`/`PxIS`）、**不申请向量**，故 `irq_cmds == cmds` 判据保持不变（日后走中断需先补 MSI/INTx 通路）。**取证/判据**：`[OK] 19 service ELFs loaded` + `AHCI1 ahci OK, cap=2048, sector0 sig=MORION-AHCI-TST!, sig=ok`；只发 IDENTIFY+READ、不发写命令，宿主 `sha256sum` 前后一致（只读成立）；测试盘由 `Makefile` 的 `AHCI_IMG` 规则生成（1 MiB + 扇区 0 预写签名）并接进 `make run-nvme` 与 `scripts/fs-regress.sh` | ✅ |
| 75 | **收口路线 V3：安装盘变体**：`make INSTALL=1 iso` 注入编译期 `MORION_INSTALL`（内核 `version.rs` 的 `IS_INSTALL` 与用户态 `morion::syscall::INSTALL_MODE` 同一约定）→ release 串带 `-install`（与 `-nogui` 可组合成 `-nogui-install`），产物落 `build/install/`。**唯一行为差异**：`mfs_srv` 的 `mkfs` 护栏在该变体里对**非空白卷**默认放开，放行时打印 `mfs: mkfs: overwriting an existing filesystem on volume <n> (install image; …)`；日常镜像 `INSTALL_MODE == false`，护栏一字不放宽（`--force` 仍是唯一出口）。**关键取舍**：FS-22 的「别人的分区必须被拒」两条断言在安装盘里**跳过**并打印 SKIPPED —— 那变体下护栏已放开，照旧去调等于当场格掉正在跑的 FAT 根卷；护栏本身由日常镜像的全量回归守着；「不存在的卷号一律被拒」在任何变体下都保留。**取证**：安装盘 `uname` → `MorionOS 0.4.0-install x86_64`；回归 `REGRESS_ISO=build/install/morion-os.iso bash scripts/fs-regress.sh` → `SELFTEST DONE`×1、`FAILED/PANIC` 0（日志含 `FS22 guard checks SKIPPED`），日常镜像同口径全绿且**没有**该行 SKIPPED。顺带修掉回归脚本把启动竞态提示 `shell: screen console mirror FAILED (gfx_srv cursor not advanced)` 误判为失败提前收工的 bug | ✅ |
| 76 | **文件系统流 01：MFS 健壮性收口**：magic 判定改**三态** —— 空白卷（`kind=unknown`）才自动格式化；**MFS 系但修订 ≠ 本构建 MFS8 → 拒绝挂载 + 打印盘上 magic／期望值／处置建议，且一个字节都不写盘**；非 MFS 卷照旧拒。新增 `MFS_FSCK_TAG="MFSC"` + `mfs.fsck [--repair]`（可达性只从**当前目录树**走、快照不作根；默认只报不修，`--repair` 复用 GC 骨架回收泄漏 inode/块）与 `MFS_SYNC_TAG="MSYN"` + `mfs.sync`（幂等 `mfs_bmp_flush` + 回复落盘 gen）。**关键取舍**：不升 magic、不改盘上布局（一升就会把既有 MFS8 盘全判成不匹配）。**取证/判据**：FS-30（把 `build/mfs.img` 两份超级块 magic 改成 `MFS7` → 拒绝挂载，且盘 `sha256` 起机前后完全一致）/FS-31（健康卷 0 泄漏 + `--repair` 幂等）/FS-32（写 → `mfs.sync` → 裸读扇区 0 断 gen）；`scripts/fsck-leak.sh` 补 `--repair` 泄漏回收用例（宿主改 `/mfs/LEAK.TXT` 目录项为空槽并重算块头 CRC → `1 leaked inode(s)` → `repaired 1 …, reclaimed 12 block(s)` → 重启后 `0`）| ✅ |
| 77 | **文件系统流 02：块层只读扇区缓存 + 顺序预读**（`block_srv`，四个文件服务**零改动**）：键 `(卷号, lba)`，128 行 × 4 KiB = 512 KiB；**写穿透 + 整卷失效**（`part.*` / `mkfs.mfs` 这类整卷改写后整卷失效），不允许脏数据；检测连续 lba 递增读做顺序预读。**关键取舍**：不做 write-back（不把掉电一致性引进来）；不改任何 FS 服务（纯透明加速）；不动 `mfs_srv` 的目录扫描（归 02b）。**取证/量化**：启动打印 `blk-cache: hits=… miss=… prefetch=… evict=…`（一次 after 运行 `hits=12559 miss=3163 prefetch=63`，命中率 ≈80%）；NVMe 命令 `28672 → 16384`；全量回归 **324 s → 258 s**（before/after 各 1 次，未取平均）；可见语义未变（`irq_cmds == cmds`、`poll_cmds = 0`、`VBLK1 … sig=ok, rw=ok`、`NET1 … ARP reply OK`、`sgdisk -v` 无问题）| ✅ |
| 78 | **文件系统四流收口补测**：① **AHCI 测试盘接进标准回归** —— `Makefile` 新增 `AHCI_IMG`/`AHCI_MIB` 与 `$(AHCI_IMG)` 规则（1 MiB，扇区 0 预写 `MORION-AHCI-TST!`，`dd … conv=notrunc,sync`；规则重建的镜像与 D4 那份 **sha256 逐字节一致**），并接进 `make run-nvme` 与 `scripts/fs-regress.sh`，回归判定新增 `AHCI1 … sig=ok` 一条；② **`mfs.fsck --repair` 泄漏回收用例** —— 新增 `scripts/fsck-leak.sh`（宿主改镜像 + 三轮启动，~17 分钟，判定**只看** `mfs.fsck:` 三行；泄漏只存在于两次 COW 提交之间的掉电窗口，用户态 API 造不出来）。**顺带修掉的工具问题**：`scripts/probe-shell.sh` 原先**漏挂 nsid=7（`pt.img`）**，导致 FS-26 `part wipe FAILED` 后整套自测停住、`PROBE_WAIT_PATTERN` 白等满超时（已补齐 7 个 namespace，并让等待循环在 QEMU 退出时立刻收手），另加 `PROBE_WAIT_PATTERN`/`PROBE_WAIT_TIMEOUT`/`PROBE_CMD_GAP` 开关。**判据**：带新判据的全量回归 258 s 全绿、`build/ahci.img` 的 sha 运行前后一致（只读成立）| ✅ |
| 79 | ~~**权限与多用户（04b）**~~ **（已被 #112 / MFS9 取代）**：按 [design-permissions.md](design-permissions.md) 在 `mfs_srv` 内落地 uid/gid + rwx 强制。**做法**：① 身份 = `Cred{uid,gid}`，服务侧按发起域 `msg.from` 现算静态表（`id < BOOT_DOMAINS(19)` → `0:0`；`>= 19` → `1000:1000`），请求消息**不携带**身份（防伪造），确定性函数免疫域号复用；② 元数据 `+32 uid / +34 gid`（各 u16），**不升 magic**、不改布局，`owner` 保持原义（创建者域号），`creat`/`mkdir`/`symlink` 写发起者身份；③ `mfs_check_access`（uid 0 直通；user→group→other）+ 检查点接入 OPEN/READ/WRITE/READDIR/CREAT/MKDIR/UNLINK/RMDIR/TRUNCATE/RENAME/LINK/SYMLINK/CHMOD/STAT/LSTAT/READLINK 与**新增 CHOWN**，`open` 时判一次并把权限快照记进 `MfsFd`（Unix 语义），路径类每次重判，目录语义含 `X` 穿越与 sticky 位；④ `MFS_E*`（高 16 位 `0xFFFF` 波段）区分 `EACCES`/`EPERM`/`ENOENT`…，客户端在 `vfs.rs` **归一化回 `u64::MAX`**（保持旧契约、避免大整数错误码被当成功字节数），原始码经 `mfs_last_errno()` 读出。**接口**：`MFS_CHOWN_TAG`("CHOW") + `vfs::chown`；`Stat`/`DirEntry` 增 `uid`/`gid`；shell `chown <uid>:<gid>` + `ls -l`/`stat` 显示 uid/gid。**内核（关键取舍）**：设计稿假设"运行期新建域"能直接发请求，但 `SYS_SPAWN_ELF` 建出的域**零能力**（连 `open` 都发不出去，且没有"授能力给别的域"的用户态 syscall）→ 在 `exec::spawn_elf` 给子域授**最小能力面** `SendTo(mount_srv)` / `SendTo(mfs_srv)` / `MapInto(mfs_srv)`（不授 Mmio/Irq/Fb/Spawn），顺带修了"运行时程序无法访问任何服务"。**取证/判据**：FS-34(0000 文件 open→`EACCES`)/FS-35(0666 可读、非属主 chmod→`EPERM`、自建文件 uid=1000、非 root chown→`EPERM`)/FS-36(sticky 删他人文件→`EACCES`、删自己→成功)/FS-37(不存在→`ENOENT`)；app 以 root 造夹具 → `spawn_file("hello.mex")` 低权域跑用例 → 结果位图 `/mfs/pub/perm.result` 由 app 读回断言 `app: FS34-37 permission suite OK` | ✅ |
| 80 | **文件系统 02b：MFS 目录项索引缓存**（`mfs_srv` 内，直击"每次 `mfs_dir_lookup` 都要读节点块 + 索引块 + 逐扩展块、每次 `mfs_read_blk` 都是一跳 block_srv IPC"）。**做法**：按 `(卷号, 目录 ino)` 把目录条目解析进内存表 `name -> (块, 块内偏移)`，首次查找一次性遍历（节点块 + 索引块 + 各扩展块），之后纯内存比对、**零 block_srv IPC**；8 目录槽 × 8 KiB arena（变长打包），满则 clock 淘汰，装不下 / 结构可疑标 `incomplete` 并**回退线性扫描**（绝不误判"不存在"）。**失效（关键取舍）**：`mfs_itab_set`（改 inode 表槽的唯一漏斗）、`mfs_itab_reload`（挂载 / **快照回滚**）、`mfs_gc`（搬块）、`mfs_format`；**踩到的坑**：只钩 `mfs_itab_set` 时，快照回滚（`MFS_SNAPRESTORE` 整张换 `MFS_ITAB` + `mfs_itab_reload`）不走该漏斗 → FS-10 的 `unlink` 被误判不存在，补钩 `mfs_itab_reload` 后修复。**取证/判据**：构建期开关 `MFS_DIDX_ENABLED`（默认 true）作唯一变量，同一台机器 before **274 s** / after **259 s**（各 1 次、未取平均，≈5.5%）；计数 `mfs-didx: lookups=4096 hits=3377 builds=1198 evict=691`（命中率 ≈82%）；四道门禁全过、回归 `SELFTEST DONE` / `FAILED/PANIC=0` / `FS34-37 permission suite OK` 全绿。**说明**：提升有限，因为标准回归里目录查找只占一小部分，大头仍是每请求一跳 IPC → 02b-2（请求批量化）另立一轮 | ✅ |
| 81 | **文件系统 03b：AHCI 盘接进块服务卷层（读 + 写）**：把 D4 的 `ahci_srv`（原只读自测完即常驻）变成真正的**块后端**。**做法**：① `common.rs` 加 `BLOCK_OP_ATTACH`；`ahci_srv` 自测通过后用 `sys_send_payload`（**异步**，见下）通知 `block_srv`，并加 `WRITE DMA EXT(0x35)` + `FLUSH CACHE EXT(0xEA)`、`issue()` 带方向位（命令头 bit6=W）、`bytes==0` 时 PRDTL=0；服务循环收 `BlockReq` 读/写（`count ≤ 8`，一页）。② `block_srv`：`Volume` 加 `backend`（nvme/ahci/ide），收到 ATTACH 时 `sys_alloc_page` 一个传输暂存页并 `sys_share_page` **同址共享**给 ahci（域 18）、登记 `backend=ahci` 卷；读/写命中该后端时走 `ahci_rw`（按 8 扇区切分 → `sys_call` 转发 → 与共享暂存页互拷），**绕开 NVMe 只读缓存**。③ 内核 `main.rs` 授权 `block → SendTo+MapInto → ahci`、`ahci → SendTo → block`（仍只是能力签发）。**关键取舍/坑**：ATTACH 用 `send` 不用 `call` —— `block_srv` 收到后会**回调** ahci 做读写校验，`call` 同步等回复会自锁；**写方向必须先拷数据进暂存页再发 IPC**（反之 ahci 取到上一笔残留 —— 首次回归 `rw=bad(cmp)` 的根因，回读恰是扇区 0 签名）；`PART_RELOAD` 会 `vol_reset` 重建 NVMe 卷表，故 AHCI 卷另存一份、重扫后 `vol_ahci_reattach` 挂回表尾。**取证/判据**：`AHCI1 ahci OK … sig=ok` + `block: ahci volume attached (vol=8, sectors=2048, sig=ok)` + `AHCI2 ahci volume rw OK, vol=8, lba=2047, rw=ok`，卷表末行 `backend=ahci` 在多次 `PART_RELOAD` 后仍在；回归判定加这三条；四道门禁全过、全量回归 258 s `SELFTEST DONE`×1 / `FAILED/PANIC` 0、exit 0 | ✅ |
| 82 | **文件系统 02b-2：驱动侧批量提交 / 等完成**。**量化先行（修正 02b 推断）**：块请求计数 `reads=11885 / writes=12691`、NVMe 命令 **16384**、`poll_cmds=0` → 258 s ÷ 16384 ≈ **15.7 ms/命令**，耗时主因是**每条命令的完成等待**而非每请求一跳 IPC。**做法（三层）**：① `block_srv::nvme_batch_rw` —— 一条 I/O 队列排 k 条 SQE、**只敲一次门铃**、统一等 k 个完成（中断优先、回退轮询）；② `common.rs` 加 `BLOCK_OP_BATCH_READ/WRITE` + `BLOCK_BATCH_MAX=16` + `BatchEnt{lba,sectors,buf}`（每子请求 ≤ 8 扇区 = 一页）+ `block_batch()`，非 NVMe 后端自动退回逐块；③ `mfs_srv` 写回攒批 —— `mfs_commit`（COW 内容块）与 `mfs_write_blk`（位图数据 / 头块 / 超级块）共用 16 页**写暂存窗**（同址共享给 block_srv），满窗或 `mfs_bmp_flush` 末尾才一次批写。**关键取舍**：写后读一致 = `mfs_read_blk` 命中暂存块先落盘；顺序安全 = GC / fsck / 换卷 / 裸读超级块前强制落盘；暂存窗与描述符页同址共享给 block_srv，故地址须独家。**坑**：`BatchEnt` 数组必须放**共享页**（栈上数组在 block_srv 地址空间无效 → 首次回归 FS-5 `read after restore FAILED`）；`W_BY_VOL.len()` 触发 clippy `static_mut_refs`。**取证/判据**：`mfs-wb: blocks=13409 batches=1445 avg=9`（平均 9 条一批）；NVMe 命令**不变 16384**、中断 16385 → **6159**；全量回归 **258 s → 133 s（-48%）**、`SELFTEST DONE`×1 / `FAILED/PANIC` 0、exit 0。**顺带**：`common.rs` 另加 opt-in 通用写背缓存（`block_wb_enable/flush`）并接 `fat32_srv`/`exfat_srv`，但实测二者写的块极少（38 / 284 vs MFS 12369），收益仅数秒 | ✅ |
| 83 | **文件系统 02b-2 续：完成路径改轮询 + 时钟 tick 100→500 Hz**。在 133 s 基础上继续量化。**① 只读缓存 128 → 240 行（中性）**：`BLK_CACHE_LINES` 提到 240（`+0x30_0000..+0x3F_0000`，960 KiB，避开用户栈底 `+0x3F_9000`），淘汰 2036 → 1522、未命中 2875 → 2632，但耗时 **118 → 118 s** → **读缓存不是瓶颈**（真正下盘的读是单块元数据读，约占命令数 1/6），扩容只作负载余量保留。**② 完成路径默认改轮询**（`block_srv` 的 `NVME_POLL_FIRST`）：A/B 同代码仅此开关不同 —— 100 Hz 轮询 **118 s** vs 中断 133 s、1 kHz 23 s vs 28 s（轮询恒快）；MSI-X 仍照常配置与逐向量注册，只是默认读 CQE 不等中断，中断路径代码与 `irq_cmds`/`irqs` 证据改回 `false` 即可复现。**③ 时钟 tick 100 → 500 Hz（决定性）**：`arch/pit::TARGET_FREQ` 提到 500（`ms_to_ticks` 改为按 `TARGET_FREQ` 计算，保持超时毫秒语义不变），同一份代码全量回归 **118 s → 33 s（3.6×）**、逐条命令墙钟 **7.2 → 1.4 ms**（`cmds` 不变 16384）。根因确认：**调度 / IPC 唤醒都被时钟 tick 量化**，100 Hz 时一次「阻塞→唤醒」最坏等 10 ms（那轮 QEMU 进程 CPU 仅 ~9%，91% 在等 tick）—— 这正是此前「每条命令 ~7 ms」的真正来源。**关键取舍**：1000 Hz 更快（→ 23 s）但 ~18% 概率触发内核**潜藏竞态** —— 能力负例测试 `receiver: call echo WITHOUT capability unexpectedly OK`（域 1 零能力却调通 echo）→ 门禁 `EXIT=1`；100 Hz 下 8+ 次全绿，故根因是**更快的抢占暴露了内核 `current_domain()` / 域生命周期的交错**（非本轮 FS 改动引入），停 500 Hz（tick 2 ms）在提速与稳定间取平衡，修好竞态后可再上 1000 Hz。**取证/判据**：`[OK] PIC remapped + PIT timer started (500 Hz)`、`nvme: msix ready … completion mode=poll`、`irq_cmds=0 poll_cmds=16384 mode=poll`；500 Hz 下全量回归**连续 16 次全绿**（`SELFTEST DONE`×1 / `FAILED`·`PANIC` 0 / exit 0，33~34 s）；四道门禁全过（内核单测 34 passed） | ✅ |
| 84 | **驱动路线 N3b：`net_srv` 最小 IPv4 栈（IPv4 / ICMP / UDP）**：纯 [`net_srv.rs`](../../user/srv/src/net_srv.rs) 内实现网卡之上的协议语义，**不加服务、不改公共文件**。**做法**：20 字节定长 IPv4 头（`IHL=5`、DF）构造 + 解析，Internet 校验和（RFC 1071 反码和）覆盖头部；解析拒非 IPv4 / 版本非 4 / IHL 或总长越界 / 校验和非法 / **任何分片**（不实现重组，MF 与 frag_offset≠0 一律拒）。ICMP echo：向网关 `10.0.2.2` 发 request 收 reply（id/seq + 负载，校验 type=0 与校验和）端到端，另加「收发往 `OUR_IP` 的 request → 回 reply」（目的 MAC 取请求源 MAC）。UDP：构造报头（校验和置 0）+ 发送，slirp 对未监听端口回 **ICMP 目的不可达（type 3 code 3）**，解析内嵌原始 IP/UDP 作副证据。IP 帧走**独立 TX 页**（`IP_TX_BUF_PAGE=7`，与 ARP 的页 6 错开）并串行复用（`tx_send` 等 used 环前进再复用）；网关 MAC 从 ARP 应答 `sha` 取，不写死。**关键取舍**：不实现分片/重组（故一律拒分片）、不做 TCP/DHCP/多网卡；「收 request 回 reply」以**合成请求 + 解析回包断言字段与 IP/ICMP 双校验和**自证（无对端、确定性）；探针有界收手（`NET2_TIMEOUT_MS`），超时字段标 `timeout` 而非静默。**取证/判据**：`net: ipv4/icmp echo-reply path OK (synthetic request answered, checksums verified)` + `net: icmp echo reply from 10.0.2.2` + `net: udp 10.0.2.2:9999 -> icmp port unreachable` + 单行 `NET2 ipv4/icmp OK, echo reply from 10.0.2.2, udp TX 10.0.2.2:9999 -> icmp unreachable, echo-reply path OK`；`NET1 … ARP reply OK` 不变；全量回归 `SELFTEST DONE`×1、`FAILED`/`PANIC` 0、19 service ELFs、`VBLK1`/`AHCI1`/`AHCI2` 照旧 | ✅ |
| 85 | **内核调度 1000 Hz：修正 1000 Hz 下暴露的启动期竞态（sender/receiver 显式握手）**。背景：第 83 行把 1000 Hz 下 ~18% 的概率失败归为「内核 `current_domain()` / 域生命周期竞态」并保守停在 500 Hz。本轮定位到**真正根因是测试时序、不是内核 bug** —— `sender`（域 0，先起跑）委派 `SendTo(3)` 给 `receiver`（域 1）会与 `receiver` 的「启动时零能力」负例**赛跑**，1000 Hz 下委派抢先就让负例「意外通过」（`receiver: call echo WITHOUT capability unexpectedly OK`）。**做法**：`common.rs` 加 `RECV_HANDSHAKE_TAG`/`RECV_HANDSHAKE_ACK`；`sender` 先发 TAG 并阻塞等 ACK，`receiver` 跑完负例后回 ACK —— 回 ACK 时 `receiver` **仍零能力**（内核对 `reply` 不查 `SendTo`，回复目标由内核在 `recv` 时记录），故握手不削弱「零能力启动」这个前提；顺序改由**同步**而非时间片决定。`arch/pit::TARGET_FREQ` 500 → **1000**；`main.rs` 的频率提示改为读 `TARGET_FREQ` 动态打印。**关键取舍**：这是**测试前提的修复**（原负例本就依赖调度顺序），没有改内核调度/域生命周期语义；先确认根因再提速，避免把测试缺陷当成内核缺陷。**取证/判据**：`[OK] PIC remapped + PIT timer started (1000 Hz)`；全量回归**连续 5 次全绿**（`SELFTEST DONE`×1 / `FAILED`·`PANIC` 0 / exit 0，**~23 s**）；无 `handshake FAILED`、无能力负例误通过；`NET1`/`NET2`/`VBLK1`/`AHCI1`/`AHCI2` 照旧；四道门禁全过（内核单测 34 passed） | ✅ |
| 86 | **驱动路线 N3c：`net_srv` DHCP 客户端**：纯 [`net_srv.rs`](../../user/srv/src/net_srv.rs) 内（不加服务 / 不改公共文件）实现 BOOTP/DHCP 客户端 —— 以太广播 + IPv4(`0.0.0.0`→`255.255.255.255`) + UDP `68→67` 上跑 `DHCPDISCOVER` → `DHCPOFFER` → `DHCPREQUEST`（带 option 50 请求 IP + 54 服务端标识）→ `DHCPACK`，解析 `yiaddr` 与 option 1/3/6（掩码 / 路由器 / DNS）；报文补齐到 BOOTP 经典最小 300 字节、`flags` 置广播位（尚未取得 IP，避免服务端 ARP）。**关键取舍**：DHCP 与随后的 ARP **串行复用同一 TX 页**（页 6），不额外占 DMA 页；RX used 环消费游标由 `dhcp_acquire` 与主循环**共用**（DHCP 消费后主循环接着走，避免重放已消费条目）；取到租约后把写死的本机 / 网关地址换成运行期值（`our_ip()`/`gw_ip()`，无路由器 option 时回落默认），有界收手（`DHCP_TIMEOUT_MS=3000`）失败则回落 `10.0.2.15`/`10.0.2.2`。**取证/判据**：`net: DHCPDISCOVER sent (broadcast)` + `net: DHCPOFFER 10.0.2.15 from 10.0.2.2` + `net: DHCPREQUEST sent for 10.0.2.15` + `NET3 dhcp OK, ip=10.0.2.15 mask=255.255.255.0 gw=10.0.2.2 dns=10.0.2.3`；`NET1`/`NET2` 不变；全量回归**连续 3 次全绿**（~23 s）；四道门禁全过（内核单测 34 passed） | ✅ |
| 87 | **驱动路线 N4：`net_srv` 最小 TCP + ARP 缓存老化**：仍只在 [`net_srv.rs`](../../user/srv/src/net_srv.rs) 内（不加服务 / 不改公共文件）。**TCP**：TCP 头构造/解析（校验和含 12 字节伪首部；解析时校验 data offset 与伪首部校验和）、三次握手（SYN / SYN-ACK / ACK）与一个最小 PSH/ACK 数据段。自证用**确定性**路线 —— 无对端合成 SYN-ACK → 解析断言字段/序号/校验和 → 生成握手 ACK 与数据段 → 篡改一个载荷字节确认校验和被拦截；并**另发真实 SYN 到 `10.0.2.2:12345`** 取链路证据（slirp 回 RST 即证明真实 TCP 帧被接受，作副证据）。**ARP 缓存老化**：网关 MAC 进带 TTL（30 s）的缓存（命中计数），过期重发广播 ARP 刷新（无墙钟 syscall，用 RX 循环等待量累计近似）。**坑（关键）**：`tcp_parse` 的 data offset 一度误读 TCP 头**第 0 字节**（sport 高位）而非**第 12 字节** —— 解析恒失败、自证报 FAILED；改 `rd8(tcp + 12)` 后修复。**取证/判据**：`net: arp cache aging OK, hits=3 ttl_ms=30000` + `net: tcp SYN sent to 10.0.2.2:12345` + `net: tcp peer refused (RST)` + `NET4 tcp OK, handshake+data selftest OK, peer refused(RST)`；`NET1`/`NET2`/`NET3` 不变；全量回归**连续 3 次全绿**（~23 s）；四道门禁全过（内核单测 34 passed） | ✅ |
| 88 | **文件系统：ext2 只读 → 有限写**：`ext2_srv`（域 12）从「写类 tag 一律 `u64::MAX`」扩到 **`CREAT` / `WRITE` / `UNLINK`** 三类（仅改 `ext2_srv.rs`；`app.rs` 加一行 `sys_share_page(WRITE_BUF, EXT2_DOMAIN)`）。**做法**：`ext2_mount` 另缓存块/inode 位图与几何；`ext2_alloc_block` / `ext2_alloc_inode` 按组扫位图分配并同步超级块 `s_free_*` 与块组描述符 `bg_free_*`；`ext2_dir_add` 优先复用 `ino==0` 空槽、否则按 `rec_len` 切分尾项，目录块满则追加新目录块；`WRITE` 支持直接块 + 一级间接（`ext2_get_or_alloc_block`，块不对齐读-改-写），末尾重算 `i_blocks` 与 `size`；`UNLINK` 摘目录项 + 释放数据/间接块 + 清位图与 inode。**关键取舍**：只更新**主**超级块/主 GDT（`sparse_super` 的备份份未同步）；不建 htree；实测 `build/ext2.img` 的 `s_feature_incompat` 不含 metadata_csum（`mke2fs -t ext2`）故不做校验和；不支持二级/三级间接写入（新建文件远小于上限）。**取证/判据**：FS7 由「创建必须被拒」改写为**写往返自证** —— `creat` → `write(MORION EXT2 WRITE OK …)` → `close` → 重新 `open` → `read` 断言内容一致 → `unlink` → 再 `open` 必失败（另留「不存在路径必须失败」断言），末了自清理使 free counts 复原 → 回归可反复跑；`app: FS7 ext2 write round-trip OK (creat/write/read/unlink)`；全量回归**连续 3 次全绿**（`SELFTEST DONE`×1 / `FAILED`·`PANIC` 0 / exit 0）；四道门禁全过（内核单测 34 passed） | ✅ |
| 89 | **图形 G5：surface 合成 / 多窗口（合成器 + 控制台窗口化）**：`gfx_srv` 内引入 `Compositor`（窗口表 `MAX_WINDOWS=4`，**槽 0 = 文本控制台窗口**），窗口 = 几何 + z 序 + 一块**同址共享**表面。**做法**：合成 = 铺桌面底色（`DESK_BG`，与控制台底色**故意不同**，以便「窗口外 = 桌面底色」可逐像素断言）+ 按 z 升序 blit 各窗口（与目标矩形**取交** → 一步完成屏幕边界 + 窗口边界双向裁剪，源偏移只读窗口表面内部）。文本终端渲染进控制台窗口的**后备表面**（`SYS_ALLOC_PAGE` 私有页，`CONSOLE_VADDR = USER_BASE+512 MiB`），落笔仍逐像素写后回读，并累积**脏矩形**只重合成受影响区域；`GFX_OP_TEXT/CLEAR/MOVE/QUERY` 对外语义不变（shell 镜像自证照旧）。**协议（`libmorion::gfx` 新增）**：`GFX_OP_WIN_CREATE/MOVE/RAISE/DESTROY/FLUSH`、`GFX_OP_PIXEL`、`GFX_OP_COMPOSE`、`GFX_OP_INFO`；客户端 `Window`（create/surface/present/move_to/raise/destroy）+ `Surface` 支持**多槽**（`SURFACE_SLOTS=3`，各 1 MiB，按域 id 错开）。**坑（关键，本轮排查并修复）**：窗口 id 最初**直接用槽号**，而槽 2 的 id **== `GFX_REPLY_NO_SESSION(2)`** → 客户端的「会话失效重试」被误触发 → 对**已映射**的页重发 `SYS_SHARE_PAGE` → 内核 `map_user_page` 撞 `PageAlreadyMapped` panic（`dom=15`）；修法是 id 用独立命名空间 `WIN_ID_BASE(0x100) + 槽号`，避开小整数回复码（`0`/`1`/`2`）。**取证/判据**：`gfx: compositor ready (console = window 0, z-order + clipping)` + GS-3（两个 300×300 重叠窗口：重叠区显上层色、非重叠区各显其色、窗口外显桌面底色、`raise` 下层后重叠区**翻转** —— 全部靠**服务端回读帧缓冲**断言）`app: GS3 window compositor OK (z-order + clipping verified on framebuffer)`；GS-1/GT-1/GS-2 与 `shell: screen console mirror OK` 不变；全量回归**连续 3 次全绿**；四道门禁全过（内核单测 34 passed） | ✅ |
| 90 | **网络 N5：驱动/栈解耦（等价重构）**：把 `net_srv` 收敛为**纯 NIC 驱动** —— 只收发裸以太帧（`NET_REQ_TAG="NETW"`：`NET_OP_TX/RX/INFO`），帧经**共享页同址传递**；ARP/IPv4/ICMP/UDP/TCP 语义让位给后续的 `netstack_srv`，`libdevice` 提供网卡无关的底座。纯重构：`NET1..NET4` marker 逐字不变。 | ✅ |
| 91 | **网络 N6：`netstack_srv` + UDP socket + `Capability::Net` 端口门禁**：新增域 21 `netstack_srv`（用户态协议栈，经帧级 IPC 调 `net_srv` 收发帧），`BOOT_DOMAINS` 21 → 22；内核新增 `Capability::Net{lo,hi}`（闭区间）与 `SYS_NET_BIND` / `SYS_NET_OWNER` 一对 syscall；`libmorion` 新增 `net` 模块（libnetv：`socket/bind/sendto/recvfrom/close`）。`bind` 先经内核登记端口归属（核其 `Net` 能力），协议栈再用 `SYS_NET_OWNER` 比对请求来源域 —— 端口归属**不可伪造**；`init` 给 app/shell 授最小端口能力。取证 `netstack: up (frame link to net_srv OK)` + `app: NET5 udp socket OK (cap-gate denial + loopback recv + tx probe)`。 | ✅ |
| 92 | **网络 N6.5 / N6.6：应用面 socket + 回环 + virtio-net 头修复**：应用经 libnetv 走完整 UDP socket（本机目标**栈内回环自投递** + 真实 TX 到 slirp `10.0.2.2:9999` 触发 **ICMP 端口不可达**回程）。**踩到并修掉的关键坑**：virtio-net **modern** 设备要求每帧**前置 12 字节 virtio-net 头**（协议栈交来的是裸以太帧）—— 原实现把裸帧拷到 TX 缓冲起始处、缺头，设备静默丢帧（现象：整期只有启动 ARP 应答到过 `netstack`）。取证 `netstack: nic rx (icmp unreachable) OK`。 | ✅ |
| 93 | **网络 N7.1：TCP 连接状态机 + 重传**：`netstack_srv` 内实现 TCP 状态机（Closed / Listen / SynSent / SynRcvd / Established / FinWait1 / FinWait2 / CloseWait / TimeWait）、RTO 重传与伪首部校验和；确定性自证 `NET6 tcp conn OK (state machine + retransmit + checksum)`，并另发真实 SYN 取链路证据（slirp 回 RST → `netstack: tcp peer refused (RST) OK`）。 | ✅ |
| 94 | **网络 N7.2：TCP socket API（客户端）**：`libmorion::net` 补 `tcp_socket/tcp_bind/tcp_connect/tcp_send/tcp_recv/tcp_close`（socket 服务 `NETS_OP_TSOCKET..TCLOSE`），app 自测 `NET12 tcp client OK (syn tx + peer rst rx)`。**踩到的坑**：协议栈状态（4 TCP + 4 UDP ≈ 18 KiB）放 `run()` 栈帧会超出 **32 KiB 用户栈** → 触发 pager `map_anon` 失败；移入 `static mut STACK`（`addr_of_mut!` 访问）后回归恢复全绿。 | ✅ |
| 95 | **网络 N8：DNS 最小解析 + 应用面汇总**：`libmorion::net` 加 `getaddrinfo`（最小 A 记录：手工组包 QNAME、解析含压缩指针的应答，走 UDP 53 到 slirp DNS `10.0.2.3`）+ 确定性自证 `dns_selftest`；`app` 用一条汇总行 `app: NET7 app socket OK (udp + nic1 + tcp + dns + http)` 收口应用面。取证 `app: NET8 dns OK, A=…`。 | ✅ |
| 96 | **网络 N9.1：`e1000e_srv`（第二台真网卡 Intel 82574L）**：内核 `pci::find_e1000e`（class `02` / vendor `8086` / device `10D3` → BAR0）+ 建域 22 + 声明式 `device::grant`；驱动（域 22，MMIO + 传统 RX/TX 描述符环、**全轮询**）复位后**从 RAL/RAH 读 MAC**（EEPROM 作回落）→ 建环 → 广播 ARP。`BOOT_DOMAINS` 22 → 23；取证 `NET9 e1000e OK, MAC=…, ARP reply OK`。 | ✅ |
| 97 | **网络 N9.2：多网卡出口（e1000e 作为 NIC1）**：`netstack_srv` **不认识具体网卡**，只按**网卡索引**用同一套 `NetReq` 收发裸帧；NIC 0 = virtio-net、NIC 1 = e1000e，socket 建时可指定出口（`socket_on(nic)`），**上层 socket API 不变**。取证 `netstack: nic1 up (e1000e OK)` + `app: NET11 udp via e1000e (nic1) OK` + `netstack: nic1 rx (icmp unreachable) OK`。 | ✅ |
| 98 | **网络 N8.2：回环 TCP 服务端 + 客户机内建 HTTP + shell `wget`**：`netstack_srv` 加**被动打开**（`TLISTEN`/`TACCEPT` 语义）与**栈内回环 pump**（目的为本机的段直接投回栈内对端，客户端↔服务端在客户机内完成完整握手/收发/FIN）；内建一个监听 `10.0.2.15:80` 的 HTTP 响应；shell 加 `wget <path>`，app 自测 `app: NET13 http OK (loopback tcp + guest httpd, 200 + body)`。 | ✅ |
| 99 | **网络 N8.2 拆分：内建 HTTP → 独立服务 `httpd_srv`（域 23）**：把 N8.2 内建在 `netstack_srv` 里的 HTTP 响应**拆成独立服务域** —— 协议栈只留 TCP 原语，`httpd_srv` 自己 `tcp_listen(80)` + `tcp_accept` 回固定响应（内核授 `SendTo/MapInto(netstack_srv)` + `Net(80,80)`）。配套：① `libmorion::net` 加 `tcp_listen`/`tcp_accept`；② 协议栈引入**连接归属域**（`TcpConn.owner`）——`TBIND/TCONNECT/TSEND/TRECV/TCLOSE` 只能操作本域连接，`TACCEPT` 要求监听者属主相符并把连接归属转给该域，`TLISTEN` 也过 `SYS_NET_OWNER` 端口门禁；③ **修掉一个真 bug**：`net.rs` 的负载共享页原为**写死的同一 VA**，而 netstack 现在有 app / `httpd_srv` 两个客户端 —— 后共享者的页覆盖前者，netstack 于是读到**别人页**里的数据（表现为 app 收到自己的 GET，`NET13 response mismatch`）；改为 `USER_BASE + 0x1B_0000 + domain_id * 4 KiB` **按域派生**（libvfs 早已用 `RESULT_BUF`/`SHELL_RESULT_BUF` 同理规避）。`BOOT_DOMAINS` 23 → 24、`SUPERVISED` 13 → 14。取证：`httpd: listening on :80` + `app: NET13 http OK` + `cap-audit: domains=24 caps=107 violations=0`；四道门禁全过、全量回归 `REGRESS_EXIT=0`。 | ✅ |
| 100 | **网络 V6.1：IPv6 地址 + SLAAC + NDP**：`netstack_srv` 的 `Link` 增 `v6_global/v6_gw/gw6_mac/v6_up`；`icmpv6_input` 处理 **RA→SLAAC**（前缀 + EUI-64 组全局地址）、**NS→NA**（被问本机地址即回通告）、**NA→记路由器**；RA 的 SLLAO 选项直取路由器 MAC（免一次 NS/NA）；新增 `csum_v6`（IPv6 伪首部）与 ICMPv6 构造/解析；链路本地 `fe80::` 由 MAC 派生。**踩到并修掉的坑**：三个 ICMPv6 构造器在算校验和时**未先把校验和字段清零**（残留上一帧字节），使"算出的校验和"不满足标准验证（NS 确定性自证因此失败；真机亦会拒收）—— 已改为显式清零后再算。取证 `NET16 ndp self-test OK (ns->na)` + `NET16 ipv6 slaac OK (g=fec0:0:0:0:5054:ff:fe12:3456, gw mac learned)`；四道门禁全过、全量回归 `REGRESS_EXIT=0`。 | ✅ |
| 101 | **网络 V6.2：ICMPv6 echo + UDPv6 + TCPv6（复用 v4 状态机）**：新增 IPv6 分用 `ipv6_input`（ICMPv6→处理器 / UDP→`deliver`+错误 / TCP→状态机）；`build_echo6`/`echo6_reply`（echo 请求就地改写为应答）；`build_udp6`（**v6 下 UDP 校验和必需**）+ `udp6_input`（校验→投递；无人接收回 `icmpv6_port_unreach`，调用包先挪到页内 scratch 再原地构造）；`tcp_build6`/`tcp_parse6` 与 v4 **共用同一套 `tcp_handle`/`tcp_tick`** —— `TcpConn` 增 `family/remote6/local6`，`tcp_seg` 按 `family` 分派，`tcp_input` 收 `SrcId`(V4/V6) 做地址匹配。三项各有**确定性自证**，另加真实链路 ping6（slirp 回 echo reply）。取证 `NET17 icmpv6 echo OK (req->reply)` + `NET17 ipv6 echo OK (router replied)` + `NET17 udp6 OK (checksum + deliver + port-unreach)` + `NET18 tcp6 OK (state machine + v6 pseudo-header)`；四道门禁全过、全量回归 `REGRESS_EXIT=0`。 | ✅ |
| 102 | **网络 V6.3：应用侧 IPv6 地址面（`IpAddr` + DNS AAAA）**：`libmorion::net` 增 `IpAddr{V4,V6}`；`dns_build` 参数化 QTYPE；新增 `dns_parse_aaaa`（QTYPE 28 / RDATA 16）与确定性自证 `dns_selftest_aaaa`（`2001:db8::1`）；`getaddrinfo6`（真实 AAAA 查询）+ 双栈 `resolve`（先 A 后 AAAA）；app 加 `net19_dns_aaaa`（确定性 + 真实 best-effort），汇总行改 `(udp + nic1 + tcp + dns + dns6 + http)`。端口门禁不变（DNS 仍走 v4 UDP）。取证 `app: NET19 dns AAAA OK, AAAA=2001:db8:0:0:0:0:0:1`；四道门禁全过、全量回归 `REGRESS_EXIT=0`。socket 的 family 形参 / v6 收发随 V6.4 双栈落地。 | ✅ |
| 103 | **网络 V6.4：双栈 UDP socket（`sendto6` + v4-mapped）**：`netstack_srv` 加 `NETS_OP_SENDTO6`（目的 IPv6 经共享页 `buf[0..16]` 传、负载在 `buf[16..16+len]`）与 `sock_sendto6` —— `::1`/本机 v6 走栈内回环 `deliver`；**v4-mapped `::ffff:a.b.c.d` 取出 IPv4 走原 v4 路径**；其余经 `build_udp6` 发出。`libmorion::net` 加 `sendto6` + `v4_mapped`，同一 socket 对 v4/v6 双栈（`socket()` 语义不变）。app 自测 `net20_udp6`（同一 socket：`::1` 回环 + `::ffff:10.0.2.15` 回环，逐字节校验），汇总行追加 `udp6`。取证 `app: NET20 udp6 socket OK (::1 loopback + v4-mapped dual-stack)`；四道门禁全过、全量回归 `REGRESS_EXIT=0`。 | ✅ |
| 104 | **网络 DRV-A：NIC 接线表驱动化**：内核新增只读 **NIC 表页** `NIC_TABLE_VADDR = USER_SPACE_BASE + 0x85_0000`（`kernel/src/net.rs`，与 `DEVICE_CFG_VADDR` 同构）；探测完 virtio-net / e1000e 后组装 `NicTable{magic,count,entries[NicEntry{domain,io_vaddr,kind}]}`，`frame_allocator` 取帧写入并 `paging::map_user_page(netstack_domain, …, ReadOnly)`。`netstack_srv` 启动读表建 `Link[]`（`nics` 运行期值），删除 `NIC_COUNT`/`NET_DOMAIN`/`E1000E_DOMAIN`/`IO0_VADDR`/`IO1_VADDR` 硬编码；`Stack.links` 改为 `[Link; NIC_MAX(8)]`。加网卡只需内核往表里追加一条。既有 `netstack: up (frame link to net_srv OK)` / `netstack: nic1 up (e1000e OK)` 逐字不变，新增 `netstack: links=2 (virtio-net+e1000e)`。四道门禁全过、全量回归 `REGRESS_EXIT=0`。 | ✅ |
| 105 | **网络 DRV-B：第三台网卡 `e1000_srv`（Intel 82540EM）**：验证 DRV-A 收益 —— **加网卡不改协议栈**。① 把 e1000e_srv 的 8254x 驱动核心抽成共享模块 `intel_nic.rs`（`run(name, marker)`：复位 / EEPROM 读 MAC / 建 16B 传统 RX·TX 环 / 广播 ARP / 帧级 IPC 收发），`e1000e_srv` 与新的 `e1000_srv` 都只是薄壳；② 内核 `pci::find_e1000`（class `02` / vendor `8086` / device `100E` → BAR0）+ 建域 24 + 声明式 `device::grant`，`NIC_KIND_E1000=3` 追加进 NIC 表；③ netstack 读表即得 `nics=3`，协议栈**未改一字**。**踩到并修掉的三个坑**：① 82540EM 复位后需置 `CTRL.SLU`（Set Link Up）链路才通；② 自测单发一个 ARP 会因复位后首帧被丢而超时 → 改为像 `arp_learn_gw` 一样重试（最多 10 次、每次轮询 100 ms）；③ `cap-audit` 最小权限 MMIO 白名单需补域 24。`BOOT_DOMAINS` 24 → 25、`SUPERVISED` 14 → 15。取证 `NET15 e1000(82540EM) OK, MAC=52:54:00:dd:ee:ff, ARP reply OK` + `netstack: nic2 up (e1000 OK)` + `netstack: links=3 (virtio-net+e1000e+e1000)` + `app: NET21 udp via e1000 (nic2) OK` + `netstack: nic2 rx (icmp unreachable) OK`；四道门禁全过、全量回归 `REGRESS_EXIT=0`。（rtl8139 需内核补 I/O-BAR 授权通路，顺延。） | ✅ |
| 106 | **网络完善：shell 网络命令 + 协议栈 op（`net` / `ping` / `ping6` / `dns`）**：把网络从「能用」补到「可诊断」。① 协议栈新增三个 socket 服务 op —— `NETS_OP_NETINFO=14`（链路状态快照 `NetLinkInfo{nic,kind,up,v4,gw4,mac,v6_up,v6,v6_gw}` 写共享页，`sock=u64::MAX` 取全部）、`NETS_OP_PING4=15`（`addr` = 目的 IPv4）、`NETS_OP_PING6=16`（`buf[0..16]` = 目的 IPv6）；`Link` 增 `kind` 供展示。② `sock_ping4`/`sock_ping6` 在协议栈内**同步**构造 ICMP/ICMPv6 echo（v4 新建 `build_echo4`/`is_echo_reply4`，v6 复用 `build_echo6`）并有界（1 s）等应答；ping6 目的为链路本地（`fe80::/10`）时源也用链路本地、下一跳取 RA 记录的 `gw6_mac`，全局目的才用 SLAAC 地址。③ `libmorion::net` 加 `link_infos`/`LinkInfo`、`ping4`/`ping6`、`parse_ipv4`/`parse_ipv6`（支持 `::` 压缩与末尾内嵌 v4）。④ shell 加 `net`（别名 `ifconfig`，打印各网卡 型号/MAC/IPv4/网关/IPv6/路由器）、`ping <ip|host>`（v6 字面量自动转 ping6）、`ping6 <ip|host>`、`dns <name>`（别名 `nslookup`，A + AAAA）。取证 `app: NET22 net status OK (links=3, nic0=virtio-net)` + `app: NET23 ping OK (10.0.2.2 replied)` + `app: NET24 ping6 OK (router replied)`；四道门禁全过、全量回归 `REGRESS_EXIT=0`。 | ✅ |
| 107 | **网络 W1：无线抽象层（`wifi_srv` + L2 契约 + 802.11 控制面契约）**：**不做真驱动** —— QEMU 无 802.11 设备，真机需 vfio 直通 + 固件加载 + 完整 802.11/WPA 栈（体量≈一个子系统，plan-net-v6 §3.4）。① [common.rs](../../user/srv/src/common.rs) 固化 **L2 链路接口**契约（即 `NET_REQ_TX/RX/INFO`；上层只见「一条以太链路」、不知 L2 种类），并加 `NIC_KIND_WIFI=4`；② 新增 `wifi_srv`（**域 25**，无设备、纳入监督）—— 定义「station **关联成功后**以 `NIC_KIND_WIFI` 注册为 NIC 表一条普通 `Link`」的模型（抽象层不注册，因无 radio），并把 L2 / 控制面两类请求分发（`wifi_serve`/`l2_serve`）；③ 控制面 IPC 契约 `WIFI_REQ_TAG="WIFI"` + `WIFI_OP_STATUS=0/SCAN=1/ASSOC=2/DISCONNECT=3`（`WifiReq/WifiStatus/WifiBss`），本轮**空实现**（无 radio：status 报 `radio=0`、scan 返 0 条、assoc 返 0）；④ 客户端库 `morion::wifi`（`status/scan/assoc/disconnect`，控制面共享页 `USER_BASE + 0xA0_0000 + domain_id*4 KiB`）；⑤ shell 加 `wifi [status|scan|connect <ssid> [psk]]`。内核授 shell/app/netstack `SendTo+MapInto(wifi_srv)`（netstack 那条为「关联后即链路」预留）。`BOOT_DOMAINS` 25 → 26、`SUPERVISED` 15 → 16。取证 `WIFI0 wifi_srv up (abstraction only: no radio, no firmware)` + `app: NET25 wifi abstraction OK (status round-trip, radio=0)`；四道门禁全过、全量回归 `REGRESS_EXIT=0`。真机接入时只换 radio 后端，契约不变。 | ✅ |
| 108 | **2026-11-12 批次补记：多用户 / 应用 / 包管理 / 飞地 IOVA / 网络安全 / USB 热插拔**：① 多用户身份与登录口令（`SYS_CRED`(67) + shell `su/login/passwd/logout`；**该身份接口已被 #112 的 Principal + Grant 取代**，`SYS_CRED` 仅保留号段）；② 图形控件库与预装应用骨架（`calc` / `sysinfo` / `editor` / `files`）；③ Nix 式包管理 MVP（依赖解析、引用 GC）；④ 飞地 IOVA 分配与设备独占（`SYS_ENCLAVE_MAP`(68) / `SYS_ENCLAVE_DETACH`(69) 及其错误码）；⑤ 安全边界加固（能力 / 域 / IPC、用户拷贝与 W^X、文件系统路径与权限语义、fd 归属、FAT 写权限）；⑥ USB：Hub 下游枚举、根端口热插拔与启动提速；⑦ 构建期预创建挂载点、账户库改 tmpfs、`run` 支持 `/apps` 简名；⑧ 预装应用与飞地示例纳入 `make check`。验证：QEMU 回归 + 内核单测；**真机未整体验证**（r8169 依赖真机，见 [plan-net-real.md](plan-net-real.md)）。 | ✅ |
| 109 | **IOMMU E1d：AMD-Vi（AMD 平台 DMA 隔离）**：把 E1a–E1c 的 Intel VT-d 路径扩成双平台。① [`arch/acpi.rs`](../../kernel/src/arch/acpi.rs) 解析 **IVRS**（IVHD `0x10`/`0x11`、设备范围 / 别名条目、IVMD），合成表有单测；② [`arch/iommu.rs`](../../kernel/src/arch/iommu.rs) 新增 AMD-Vi：**Device Table 32 B DTE** + 每设备 **4 级 I/O 页表**，只映射已授权的 BAR / DMA 范围（不再恒等覆盖）；③ 使能 IOMMU、命令缓冲、事件日志，授权后发 `DEVTAB` + `IOMMU_PAGES` 失效并等待完成；④ 事件环轮询打印 fault；无 IVRS 或初始化失败时**完全回退**，不影响启动；⑤ 同时存在 DMAR 与 IVRS 时 **VT-d 优先**。验证：QEMU / 内核单测；**真机（AMD 平台）尚未验证**。 | ✅ |
| 110 | **驱动通用化：`libdevmodel` + HDA / 输入 / WLAN 三件套**：① 新增零依赖 [`user/libdevmodel`](../../user/libdevmodel)：设备描述 / `Driver` 契约 / `AudioOps`·`InputOps`·`WlanOps` / 可覆盖 `Registry` —— 厂商专有驱动按优先级替换通用实现，服务层与 IPC 契约不变；② **HDA**：CORB/RIRB + 立即命令回退、通用 codec 发现、BDL 播放，26 款 codec / 19 款控制器芯片表，新增 `hda_srv`（**域 27**），QEMU `intel-hda` 实测 `drain=ok`；③ **输入**：PS/2 鼠标（3/4 字节包 + `GET_ID` 设备类型）、I2C-HID 触摸板协议与厂商表，并入 `kbd`（i8042 单一所有者）；④ **WLAN**：station 状态机 / 固件契约 / 24 款芯片 PCI ID 表 + 厂商注册槽，`wifi_srv` 接入通用层（仍是 `NoRadioHw` 空后端）。⑤ 内核 `device::grant` 显式开启 Memory Space / Bus Master；`BOOT_DOMAINS` → **28**；Makefile 的 QEMU 增加 `intel-hda` + wav 音频后端。验证：QEMU（HDA 实测、其余编译与回归）；**真机未验证**。 | ✅ |
| 111 | **安全加固：原地重启提权 + 控制台/日志门禁**：① `SYS_SPAWN_ELF_AT` / `SYS_SPAWN_ELF_MODULE` 仅允许**监督者 `init`** 或**目标域的分页器**调用 —— 阻止持 `Spawn` 的 `shell` / `app` 把服务域镜像换成自己的 ELF、借壳继承服务能力；② `SYS_CLEAR` / `SYS_CONSOLE_READY` / `SYS_CONSOLE_SCROLL` / `SYS_CONSOLE_LINE_EDIT` 仅对键盘输入域、`Spawn` 终端前端与 `Fb` 屏幕接管方开放，运行时普通应用不能再改写共享控制台；③ `SYS_LOG_TOTAL` / `SYS_LOG_READ` / `SYS_LOG_OLDEST` 仅 `Spawn` 持有者可读（日志含 BAR / DMA 等诊断信息）；④ 新增纯函数门禁 + 2 组单测，`architecture.md` 同步实现现状。验证：内核 72 tests、`make check`/`clippy`、QEMU `cap-audit OK` + gfx/shell/app 回归；**真机未验证**。 | ✅ |
| 112 | **身份模型收口：Principal + Grant（MFS9）**：按 [design-identity.md](design-identity.md) 彻底移除 uid/gid。**内核**：`Domain.principals: [u64;4]`、`SYS_PRINCIPAL_INFO/BIND/OF(70–72)`、`Capability::Identity`（只读）与 `IdentityBind`（绑定；init / shell 过渡持有）；`SYS_CRED(67)` 退役。**MFS9**：`+0` 低 8 位改存属主权利位、`+32 owner_principal(u64)`；新增卷级 `GRANT_TABLE`（`MFGT` 24 B 条目块链，按 `(ino,principal)` 排序，COW + 随快照回滚，GC 视为可达根，上限 2048，溢出 `ENOSPC`）；访问判定 = 属主快路径 → grant 并集（`ADMIN` 覆盖读写删授权），逐级 `TRAVERSE`、创建父目录 `CREATE|WRITE`、删除节点 `DELETE` 或父目录 `ADMIN`，`open` 快照权利进 `MfsFd`；无主体域回退 `guest`。**接口**：`GRNT`/`RVKE`/`GRTS` + `vfs::grant/revoke/grants`；`Stat`/`DirEntry` 改 `owner:u64` + `rights:u32`；shell 新增 `grant/revoke/grants`、`ls -l`/`stat` 显示主体与权利，**删除 `chmod`/`chown`**；`su`/`login` 改 `SYS_PRINCIPAL_BIND`。**迁移**：MFS8 拒挂 → 服务进入只处理 `mfs.migrate [vol]` 的降级循环，旧 `uid N`→`compat:N`（迁移期兼容人格，无 `uid 0` 特例、无隐式 root）、rwx→权利位、group/other 位→role grant。**取证/判据**：FS-13 grant/revoke + GC 持久性；FS-34 无 grant→`EPERM`、FS-35 授权可读/非属主 grant→`EPERM`/自建文件属主=guest、FS-36 非属主 revoke→`EPERM`、FS-37 `ENOENT`；`cap-audit violations=0`；QEMU `REGRESS_EXIT=0`。（`make iso` 不构建 `hello.mex`，回归前需 `make hello`） | ✅ |
| 113 | **身份残渣清理**：删除内核 `Cred` 表与 `SYS_CRED` 处理臂/用户态包装；`Identity` / `IdentityBind` 拆成读写两张能力，`mfs_srv`/`mount_srv`/`fat32_srv` 只持只读；`mount_srv` 与 `fat32_srv` 的写/挂载门禁由 uid 0 改为「已绑定且非 guest」主体判定；shell 账户库改为 `name:principal:home`，删除 uid/gid 字段、`uid 0` 免密/特权路径与未知 uid 兼容；`SYSTEM_ROOT`→`SYSTEM_VOLUME`，MFS8 迁移映射为 `compat:N`；同步 README / architecture / design-identity / shell-reference / app-dev-guide / commands / roadmap 的历史标注与现状。 | ✅ |
| 114 | **设备管理器 1B（只读注册表）**：新增引导域 28 `devmgr_srv`（`BOOT_DOMAINS` 28→29）；内核 `device::grant()` 把已授权设备登记到固定表，新增 `SYS_DEVICE_ENUM(73)` + `Capability::DeviceAdmin`（kind 10，仅域 28）；40 B `DeviceRec`（owner/BDF/VID:PID/class/BAR/DMA/MSI-X）；IPC `DLST/DINF/DPIN`；shell `dev.list` / `dev.info`。不做 claim/热插拔/持久化（1C/1D）。验证：`make check`、内核 70 tests、QEMU `dev.list` 5 台、`fs-regress` 全绿。 | ✅ |
| 115 | **包管理 v1 激活 + CI 矩阵**：`pkg activate` 把当前代际各包 `bin/*` 链接到 `/mfs/apps`，`install/remove/switch/rollback` 后自动激活，shell 启动时静默激活；`run` 查找顺序增加 `/mfs/apps`；`pkg selftest` 增加激活断言。新增 `scripts/ci-matrix.sh`（build-only / full / only，default/nogui/safe/install 变体，日志与汇总）。验证：`pkg selftest` → `PKG SELFTEST OK`；`ci-matrix --build-only` 四变体 PASS。 | ✅ |
