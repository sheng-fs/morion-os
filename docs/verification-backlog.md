# 验证待办（Verification Backlog）

本文件只记录一件事：**哪些已经写出来的东西还没有被真正测过**。

它和 [dev-reference.md](dev-reference.md)（做了什么）、`docs/roadmap-*.md`（接下来做什么）分开维护：

- `dev-reference.md` 里的「✅」只表示**代码落地 + 自动化回归通过**，不等于真机通过。
- 本文件区分「QEMU 通过」「真机通过」「未测」「阻塞」「未实现」五种状态。
- 每次刷盘做完真机测试后，回来更新对应行（日期、镜像版本、结果），不要只在聊天里说。

最后更新：2026-11-30

## 0. 状态口径

| 标记 | 含义 |
| --- | --- |
| `[真机通过]` | 在真机 U 盘启动镜像上验证过，并记录了日期与判据 |
| `[仅QEMU]` | 只在 QEMU + 脚本覆盖，真机未验证 |
| `[未测]` | 代码已合并，但没有任何运行期验证（连 QEMU 断言也没有） |
| `[阻塞]` | 已知真机失败，定位/修复未完成 |
| `[未实现]` | 功能本身没做，**不算测试缺口**，列出来避免混淆 |

判据必须是**可观察的输出**（日志行、shell 命令输出、`fsck` 结果、帧缓冲截图），不能写「应该没问题」。

## 1. 当前阻塞（P0）

| 项 | 现状 | 已知证据 | 下一步 |
| --- | --- | --- | --- |
| 1 TB 移动硬盘（CBM2199，宿主 `/dev/sda`）无法枚举 | `[阻塞]` / 修复版待测 | 真机 ctrl#1：`USBCMD=0x8 USBSTS=0x1011 CRCR=0`（HCE + 未运行）→ Enable Slot 超时。根因指向固件把控制器留在 **D3hot**：CAP 可读但 RS/CRCR 写不进去。已加 PCI D0 上电 + HCRST 硬恢复 + `cmd-timeout` 现场日志 | 刷 NOGUI 修复版后先看 `pci: device b:d.f powered D0 (was D3)`；再看 `xhci: ctrl#N started USBCMD=…` 是否 `controller running`；成功则 `probe … result=storage`，随后 `mount` / `ls /usbN` |

> 2026-11-27：该盘已由用户确认备份，并整盘格式化为 **exFAT / 标签 `MORIONUSB` / 128 KiB 簇 / 无分区表**（`fsck.exfat -n` = clean，1 目录 0 文件），作为后续挂载测试盘。
> 注意：它同时是 ctrl#1 枚举失败的样本盘 —— **枚举问题不修，Morion 里仍看不到它**。挂载验证以只读为主。

## 1.5 下一次真机测试清单（2026-11-28 镜像，按顺序一次做完）

> 目标：一条命令拍全现场，避免“敲一条、拍一张、回来再问”。每步的判据都是**屏幕可见输出**。

| # | 操作 | 通过判据 | 失败时要拍的行 |
| --- | --- | --- | --- |
| 1 | `version` | 出现 `(build <本次短哈希>)`，不是旧镜像 | 整行 |
| 2 | 在提示符处**什么都不按，等 2–3 分钟** | 提示符/已输入文字始终在最底部；日志只在它上面滚动；**不再出现“提示符一行一行重复”**；若屏幕异常按 **Ctrl+L** 可清屏重画 | 屏幕整体 |
| 3.5 | `kbdtest 20` 中途按 Ctrl+C | 立刻打印 `kbdtest: stopped, N key(s) seen` 并回到提示符；不会刷屏、不会卡住 | 该行 |
| 3 | `report` | 一次打印 版本 / 卷表 / df / 设备 / PCI + 分段日志，并把整段日志写到 ESP 的 `/diag.log`；把 U 盘插回电脑挂载 ESP 即可直接读文件 | `/diag.log`（若写失败会打印 `dmesg: cannot create`） |
| 4 | `kbdtest 30`，先按**自带键盘**再按**底部外接键盘** | 每次按键出现 `kbdtest: key=0x.. dec=..`；两个键盘都应出字节 | 无字节时拍 `diag` 的 `xhci: USB HID keyboard ready (...)` 或 `cc=17` 行 |
| 5 | 插上 1 TB U 盘，等 5 s，再 `dmesg -t 40` | 出现 `block: usb disk attached` / `usb volume attached`；`mount`/`drives` 能看到卷 | `xhci: hub ...`、`hub descriptor`、`probe ... result=` |
| 6 | `mount`、`drives`、`ls C:` / `cd C:` | 卷表有真实 `id/kind/sectors`；盘符能跟随挂载点 | 卷表 |
| 7 | `net`（若插手机共享） | 有 MAC/IPv4/网关；再 `dhcp` 后租约仍在 | `net`、`diag` 的 network 段 |
| 8 | `dmesg -g "unexpected tag"` | **最多一条**（带 `from=` 与 `dropped, no reply`），不再刷屏 | 该行 |

## 2. 本轮改动（2026-11-23 之后）待真机复测

这些是最近修完、但只在 QEMU 或代码层面验证过的项，优先级最高。

| 项 | 状态 | 已有证据 | 真机判据 |
| --- | --- | --- | --- |
| 引导分区识别 + 启动分区只读 | `[仅QEMU]` | 用 `build/nogui/morion-usb-persist.img` 原盘在 QEMU 里以 USB 存储启动并通过：`boot partition: lba=2048 sectors=131072 (read-only)`、`vol 1 [boot] [ro]`、`report` 写入 `/usb2/diag.log`（PERSIST），其它卷可写；ISO 启动无 HardDrive 节点时显示 `not identified` | 真机（USB 启动）日志出现 `[boot] boot partition = lba N + M sectors` 与内核 `[OK] boot partition: lba=N sectors=M (read-only)`；`boot` 命令列出同一区间；`drives` 里启动分区带 `[boot] [ro]`；`report` 改写到同一 U 盘的可写卷（不是启动分区）；对启动分区写文件应打印 `block: write to read-only volume ... refused` |
| exFAT 卷自动挂载（真机曾 `mount FAILED vol=5 stage=2`） | `[未测]`（修复后） | 历史上 2026-11-08 真机通过；11 月下旬真机回归失败，11-23 改为热插拔等待 + 不回退卷 5 | `exfat: mounted vol=N`；`mount` 卷表出现该卷；`ls /usbN` 能列目录；**不出现**重启循环 |
| 挂载失败不再无限重启 | `[未测]` | init 新增累计重启预算 `MAX_TOTAL_FAILS=20`，QEMU 正常路径通过 | 故意不给 exFAT 卷，观察 60 s 内 `init: giving up ...` 最多一次，shell 仍可输入 |
| 手动挂载 `mount` / `umount` | `[仅QEMU]` | QEMU sendkey：`mount` 列卷、`mount 5 /data`、`ls /data`、`umount /data` 通过 | 真机插 exFAT U 盘后执行同样四条；`/data` 卸载后 `ls` 报错且不破坏原挂载 |
| 手动 DHCP `dhcp [nic]` | `[仅QEMU]` | QEMU `usb-net`：DISCOVER 后重新绑定。真机曾出现「命令报 failed、几秒后自己拿到租约」——11-27 改为受理后等 2 s 再打印 `net` | 真机手机共享：先 `net` 看地址，再 `dhcp`，应打印 `renew started` + 最终租约，`ping` 仍通 |
| `mount` 卷表显示 | `[仅QEMU]` | 真机曾所有卷都是 `unknown 0 sectors`（读错缓冲页）；11-27 改用 `SHELL_RESULT_BUF` | 真机 `mount` 的卷表出现真实 `id / kind / sectors`，不再全 0 |
| 静态 IP `ip <nic> <addr>/<prefix> [gw] [dns]` | `[仅QEMU]` | QEMU 注入命令后 `net` 显示新地址 | 真机设置同网段静态地址后 `ping` 网关；`ip dhcp <nic>` 能切回 DHCP |
| 拔插后重新 DHCP（`NET_LINK_DOWN_TAG`） | `[仅QEMU]` | QEMU 热拔插 `usb-net`，链路 down→up 后重新 DHCP | 真机反复关闭/打开手机「USB 网络共享」，每次 `net` 都能拿到新地址，不再停在 `ipv4=no-lease` |
| 手机 Mass Storage 接口不再当 U 盘 | `[仅QEMU]` | 代码按 class=08 + 厂商 VID 跳过；QEMU 无对应复合设备 | 真机插手机（MTP/充电/U 盘模式）观察 `xhci: ... result=other -> held`，无 SCSI 探测失败与重枚举 |
| 无键盘时日志噪音 / 60 s 提示只打一次 | `[未测]` | `kbd.rs` 只在首次 60 s 打印 | 真机不接键盘启动，等 2 分钟以上，确认提示只出现一次且不刷屏 |
| PS/2 键盘 `0xF4` 扫描使能 | `[仅QEMU]` | 已按 Linux atkbd 方式补发；11-27 又修了 IRQ1 伪中断/AUX 字节误读（`kbd: no key in 5s` 刷屏的来源） | 真机冷启动后直接打字，`kbd: first scancode received` 出现；无键时只出现一次 5 s + 一次 60 s 提示 |
| 图形构建桌面首屏（渐变 + 字标 + 版本 + 日志） | `[仅QEMU]` | QEMU `screendump` 已肉眼核对 | 真机 U 盘启动图形构建，屏幕停在桌面首屏，**不再弹 shell 窗口** |
| NOGUI 构建终屏 | `[仅QEMU]` | QEMU screendump + 串口 `app: NOGUI build - gfx self-tests skipped` | 真机 NOGUI 镜像：一路文字日志，最后停在 shell 提示符 |
| SAFE 构建终屏 | `[仅QEMU]` | QEMU screendump | 真机 SAFE 镜像：只暴露启动盘链上的块控制器，文字控制台可用 |
| `input_srv` 骨架（域 29） | `[仅QEMU]` | INJECT / POLL / SET_FOCUS 自测；shell 打印 `input_srv: focus wired` | 真机确认服务启动、shell 不阻塞；接真实键盘事件是下一步，不算本轮缺口 |
| IPC 未知 tag 回环刷屏（`nvme: unexpected tag=0`） | `[仅QEMU]` | 2026-11-28：block/ahci/xhci/net/netstack/r8169/intel_nic 对未知 tag 一律丢弃不回复；QEMU 回归无该日志 | 真机开机放置 30 分钟以上再敲命令，屏幕/`diag` 中 `nvme: unexpected tag` 应**最多一条**（含 `from=`），不再刷屏 |
| shell 输入行被异步日志冲掉 / 提示符反复重画（“跳舞”） | `[仅QEMU]` | 2026-11-28：内核终端改为「日志覆盖当前提示符行、输入行整体下移重画」，**不再把提示符提交进历史**；提示符/口令提示之前先进入行编辑态 | 真机在提示符处停留数分钟（驱动持续打日志）：提示符始终只有底部一行，不重复、不被冲掉；回车不会一次性冒出积压日志 |
| USB HID `Configure Endpoint cc=17` | `[未测]` | 2026-11-28：补 Average TRB Length=1024、Max ESIT Payload、SuperSpeed Max Burst；再加“填满中间 DCI”“两种 SET_CONFIGURATION 顺序”重试与失败上下文 dump | 真机插键盘后应出现 `xhci: USB HID keyboard ready (... spd= mps= burst= ...)`；若仍失败，日志里 `cc=17 ... fill=1` 与 `xhci: ctx ctrl=... slot0=... ep0=...` 是继续定位的关键 |
| 命令输出不可见 / 提示符“冻住” | `[仅QEMU]` | 2026-11-29：`handle_scancode` 任何非翻页键都清 E0 前缀并强制回底部；编辑期日志只重画两行，避免整屏闪烁 | 长输出后按 ↑/PageUp 再按任意普通键：应立即回到底部并显示提示符+已输入内容；`diag`/`mount`/`drives` 输出不再“消失” |
| USB HID 全速端点 `cc=17`（FS 指数间隔） | `[仅QEMU]`（HS 通过） | 2026-11-29：全速设备按 `3+ceil(log2(bInterval))` 试 Interval（NEC 0x11 quirk） | 真机插键盘后出现 `xhci: kbd Configure Endpoint OK with FS exponent interval=3 (NEC/AMD quirk)`，随后 `kbdtest` 能看到按键 |
| 多 USB 存储设备（1 TB + 启动盘同时） | `[未实现]` | 1 TB 已在 USB 层识别（`cap=2048000000 sector=0x-exfat`），但 block_srv 只挂第一个 USB 后端 | 计划：`StorageDev[]` 多槽 + 卷→设备映射，`drives` 应同时列出两块盘 |
| `diag` 一次性诊断 | `[仅QEMU]` | 2026-11-28 新增；共用日志快照，分段过滤 | 真机一条 `diag` 能覆盖版本/卷表/网络/PCI 与 xhci/kbd/hub/usb/nvme/block/mount/net 日志，便于拍照 |
| `kbdtest [秒数]` 原始按键回显 | `[仅QEMU]` | 2026-11-28 新增；轮询内核按键队列 | 真机运行 `kbdtest 30` 后按内外键盘的键，应打印 `key=0x.. dec=..`；无任何字节说明键没进内核队列 |
| `dmesg -t [N]` 只看最后 N 行 | `[仅QEMU]` | 2026-11-28 新增；两遍扫描 + 行起点环形缓冲 | 真机 `dmesg -t 40` 只打印最近 40 行，末尾有 `dmesg: tail 40 lines (...)` |

## 3. USB / 存储

| 项 | 状态 | 说明 / 判据 |
| --- | --- | --- |
| USB 3.x 存储读写 + 持久化分区 | `[真机通过]` | 2026-11-08/09：thinkplus 256 GB、exFAT `PERSIST` 写入后宿主可读；仅验证该盘 |
| 多 xHCI 控制器 | `[阻塞]` | ctrl#0 正常，ctrl#1 Enable Slot 超时（见第 1 节） |
| USB HID 键盘（含 Ctrl 修饰键） | `[真机未通过]` | 2026-11-04 曾通过；2026-11-27 真机拔手机插键盘后无任何 HID 日志、按键无反应。已修 `SET_PROTOCOL` 的 wIndex（复合设备接口 0 未必是键盘）并给 xHCI 控制器加超时软恢复；2026-11-28 又补上端点上下文的 Average TRB Length / Max ESIT Payload / Max Burst（cc=17 的已知原因）；待复测 |
| Hub 下游热插拔 / 抖动防抖 | `[仅QEMU]` | QEMU `usb-hub` + `usb-kbd`；真机只有过「抖动拖死输入」的故障复现，修复后未在同一个坏 Hub 上复测 |
| 嵌套 Hub / SuperSpeed Hub | `[未实现]` | 只扫一层，日志 `nested-hub-ignored` |
| UAS（USB Attached SCSI） | `[未实现]` | 只做 BOT |
| 多 LUN / UNIT ATTENTION | `[未测]` | 单 LUN 盘未覆盖；真机多分区读卡器需试 |
| 真盘写路径（系统盘以外的只读盘） | `[未测]` | 读路径与签名校验已过；写入会改数据，需一块可牺牲的盘 |
| 手机 CDC-NCM 网络共享 | `[未实现]` | 只做 CDC-ECM + RNDIS |
| Type-C PD / Alt Mode | `[未实现]` | 只提供 xHCI 可见的数据面 |
| 真机 ATAPI 光驱 | `[未实现]` | ISO 以裸块设备读取，未接真实光驱 |
| ISO 安装器（P11b） | `[未实现]` | 未做「读 `/cdrom/efiboot.img` → 分区 → 裸拷到目标盘」 |
| NTFS | `[未实现]` | 整盘 NTFS 移动硬盘不能挂载 |

## 4. 网络

| 项 | 状态 | 说明 / 判据 |
| --- | --- | --- |
| 手机 USB 网络共享（RNDIS / ECM） | `[真机通过]` | 华为 `12d1:108a` 真机直通验证；后续加了 class-08 跳过，需按第 2 节复测 |
| `r8169` 有线网卡 | `[未测]` | 驱动已合并，真机从未验证（见 [plan-net-real.md](plan-net-real.md)） |
| `e1000e` / `e1000` | `[仅QEMU]` | QEMU 对应芯片模型通过；真实 Intel 网卡未插过 |
| IPv4 DHCP / ping / DNS | `[真机通过]` | 手机共享场景已通；静态 IP 与手动 renew 见第 2 节 |
| IPv6 / `ping6` / `dns` AAAA | `[仅QEMU]` | QEMU 有 RA / 路由；真机运营商网络未验证 |
| 断链后命令立即失败（`idle_serving`） | `[仅QEMU]` | 无网卡时 `net/ping/dhcp/ip` 立即返回；真机拔掉共享后的行为待复测 |
| TCP 子集 / `httpd_srv` | `[仅QEMU]` | 无拥塞控制；未做真机长时间下载/并发 |
| 无线 `wifi_srv` | `[未实现]` | 只有抽象层与空后端（`radio=0`），无固件/802.11/WPA |
| Intel AX210 | `[未实现]` | 见 plan-net-real Phase 3 |
| 网络长稳（数小时 / 大流量） | `[未测]` | 无掉线、无内存泄漏、无服务重启的持续观测未做 |

## 5. 图形 / 输入

| 项 | 状态 | 说明 |
| --- | --- | --- |
| 帧缓冲接管 / 合成器 / 文本渲染 | `[仅QEMU]` | GS-1/GT-1/GS-2/GS-3 均在 QEMU；真机核显未验证 |
| 桌面首屏 / 不弹 shell 窗口 | `[仅QEMU]` | 见第 2 节 |
| PS/2 鼠标 | `[仅QEMU]` | 通用输入驱动已并入 `kbd`，真机指针事件未接 GUI |
| I2C-HID 触摸板 | `[未测]` | 协议与厂商表已写，无硬件可测 |
| 窗口销毁自测 | `[未测]` | 协议已实现，自测没写 |
| 桌面环境（窗口管理器 / 亚克力风格） | `[未实现]` | 只有帧缓冲与桌面首屏 |
| write-combining | `[未实现]` | 见 [roadmap-gfx.md](roadmap-gfx.md) |

## 6. 内核 / 安全 / 内存

| 项 | 状态 | 说明 |
| --- | --- | --- |
| VT-d DMA 隔离 | `[仅QEMU]` | E1a–E1c；真机整体未验证 |
| AMD-Vi | `[未测]` | 代码与单测有，**真机 AMD 平台未验证** |
| 性能飞地设备窗口（`SYS_ENCLAVE_MAP/DETACH`） | `[仅QEMU]` | 内核单测 + QEMU；真机未验证 |
| 飞地管理器 E2/E3 | `[未实现]` | 见 README 阶段三 |
| 原地重启提权门禁 | `[仅QEMU]` | 对抗性探针通过；真机未测 |
| 控制台 / 日志能力门禁 | `[仅QEMU]` | 同上 |
| 通用 DMA 池（`SYS_DMA_ALLOC/FREE`） | `[仅QEMU]` | app 自测 `DMA1 ... OK` |
| syscall fuzz | `[仅QEMU]` | `FUZZ OK calls=2000` |
| 用户栈溢出终止 + 守护页 | `[仅QEMU]` | 曾真机触发；修复后只在 QEMU 复现 |
| Ctrl+C 取消同步 IPC | `[仅QEMU]` | QEMU 灌键撑爆队列后取消；真机未复测 |
| 真机 ACPI 关机 / 重启 | `[真机通过]` | `poweroff` / `reboot` 已跑通 |
| 长时间稳定性（数小时） | `[未测]` | 服务重启、句柄/内存增长、日志刷屏均未观测 |
| 虚拟化 | `[未实现]` | 设计已定，无实现 |

## 7. 文件系统

| 项 | 状态 | 说明 |
| --- | --- | --- |
| FAT32 / ext2 / exFAT 真盘**读** | `[真机通过]` | 2026-11 真机三块盘同时在线，数据零改动 |
| exFAT 真盘**写** | `[真机通过]` | 2026-11-08/09 持久化分区写入；近期改动后需按第 2 节复测 |
| MFS9 迁移（MFS8 → MFS9） | `[仅QEMU]` | 真机旧 MFS 卷未迁移过 |
| MFS grant / revoke / GC 持久性 | `[仅QEMU]` | 回归 FS-13 / FS-34..37 覆盖 |
| ext4 写 / UDF | `[未实现]` | README 已知缺口 |
| ISO9660 只读 | `[仅QEMU]` | `ISO1 ... read=ok`；真机未从真实 ISO 卷启动测 |
| 只读盘写保护（`readonly=on`） | `[真机通过]` | 真机磁盘未被写入 |
| 掉电一致性 | `[未测]` | 无 write-back 缓存，但未做拔电/断电测试 |

## 8. 设备管理 / 包管理

| 项 | 状态 | 说明 |
| --- | --- | --- |
| `devmgr` 注册表 / claim / 事件 | `[仅QEMU]` | `dev.list/status/claim/events`；真机未跑 |
| claim 持久化 | `[未实现]` | 重启后按内核授权重建，不落盘 |
| `removed` 热插拔事件 | `[未实现]` | 内核设备表无撤销路径，只发 `added` |
| `pkg` 构建 / 安装 / 代际 / 回滚 / GC / 激活 | `[仅QEMU]` | `pkg selftest` 通过；真机 MFS 上的 store 未长时间使用 |
| 远程仓库 / 包签名 | `[未实现]` | 见 README 状态表 |
| 能力注册与发现服务 | `[未实现]` | README 已知缺口 |
| AI 调用网关 | `[未实现]` | README 已知缺口 |

## 9. 构建 / 变体

| 项 | 状态 | 说明 |
| --- | --- | --- |
| 普通 / NOGUI / SAFE / INSTALL 四变体构建 | `[仅QEMU]` | `scripts/ci-matrix.sh --build-only` 通过；只证明能编，不证明能跑 |
| 变体缓存交叉污染 | `[仅QEMU]` | `build/.variant-active` 修复后，需按「SAFE → 普通 → NOGUI」顺序各启动一次，确认 `uname` 版本串正确 |
| 三镜像刷盘一致性 | `[真机通过]` | 每次交付核对 ESP 哈希与镜像 SHA |
| `scripts/phone-passthrough.sh` | `[未测]` | 本机新增脚本，尚未按文档完整跑一遍 |

## 10. 建议测试顺序

1. **1 TB 盘枚举**（先加 ctrl#1 诊断与 Enable Slot 重试）——存储链路的最大缺口。
2. **exFAT 自动挂载 + 手动 `mount` / `umount` + 重启预算**——验证第 2 节的主要修复。
3. **网络重插 + 静态 IP + 断链失败**——把「网络基本通了」补成「网络可诊断、可恢复」。
4. **三变体终屏**（普通 / NOGUI / SAFE）——确认没有残留 shell 窗口与黑屏。
5. **`input_srv` 接真实键盘事件**——骨架已就绪，接线后再测。
6. **长稳与真机驱动清单**（r8169、e1000e、HDA、VT-d/AMD-Vi）。

每完成一项，把对应行改成 `[真机通过]`，并在下面「测试记录」追加一行。

## 11. 测试记录模板

新增记录时复制这一段：

```text
日期：
镜像：morion-usb-persist.img / SHA256：
机型 / 硬件：
测试项：
执行命令：
观察结果（原样粘贴关键日志）：
数据盘校验（前 8 MiB sha256 前后一致）：
结论：通过 / 失败（失败另开阻塞项）
```

| 日期 | 镜像 SHA256（前 12 位） | 机型 / 外设 | 测试项 | 结果 |
| --- | --- | --- | --- | --- |
| 2026-11-27 | —（仅宿主侧格式化） | 笔记本 + 1 TB CBM2199（`/dev/sda`） | 整盘 exFAT `MORIONUSB`，128 KiB 簇，`fsck.exfat -n` clean | 格式化成功；Morion 挂载待枚举修复后测 |
| 2026-11-27 | —（宿主侧健康抽检） | 同上 | 只读挂载 + 9 GiB 抽样读（头/尾各 2 GiB，10/25/50/75/90% 各 1 GiB） | 全部 OK、无 I/O 错误；SMART 不支持（桥接返回 unsupported opcode）；USB 2.0 BOT，实测顺序读 25.5 MB/s。**未做全盘面扫描** |
| 2026-11-27 | `237b31021927…`（NOGUI 修复版） | 笔记本 + 手机共享 + USB 键盘 + 1 TB `MORIONUSB` | 真机回归：`dhcp` 先报 failed 后自动拿到租约；`mount` 卷表全 `unknown 0 sectors`；拔手机插键盘无 HID 日志、按键无反应；ctrl#1 Enable Slot 超时 | 已修 mount 缓冲页 / dhcp 误报 / IRQ1 伪中断 / HID `SET_PROTOCOL` 接口号 / xHCI 超时诊断+软恢复；**待本镜像复测** |
| 2026-11-27 | `d33cef92bebf…`（NOGUI D0 修复版） | 同上 | 根据 ctrl#1 现场 `USBCMD=0x8 / USBSTS=0x1011 / CRCR=0` 判定控制器未出 D3hot；新增 PCI D0 上电 + HCRST 硬恢复 | 镜像已刷启动盘（ESP/PERSIST 哈希一致）；待真机看 `powered D0 (was D3)` 与 `result=storage/hid` |
| 2026-11-27 | `4ec6a1fb2e01…`（NOGUI 步长/诊断版） | 同上 | D0 后 ctrl#1 仍：启动时 `USBCMD=0x1` 正常，census 时变成 `USBCMD=0x0 / CRCR=0`，AMD-Vi 在 IOVA 0 报页故障；同时发现多实例 DMA 步长 24 页 < xHCI 需要的 46 页 | 已修步长并移到 16 MiB 窗口；新增 `CRCR write lost` / `rt=/db=` 诊断；镜像已刷（哈希一致） |
| 2026-11-27 | `50600d9ced43…`（NOGUI 两阶段版） | 同上 | 启动盘在 Type-C 上能用（走 ctrl#0 SuperSpeed），键盘/1TB 走同一 Type-C 的 USB2 lane，落在 ctrl#1/2（故障 sid `0x801/0x804`，同一 PCI 设备的两个 xHCI 功能）。逐台 HCRST 会互相复位 | 已改为「先全部 HCRST，再统一编程/启动」；日志打印 `ctrl#N at b:d.f` 验证是否同设备。镜像已刷（哈希一致） |
| 2026-11-27 | `bbaae7a82a44…`（NOGUI PCI 枚举版） | 笔记本宿主拓扑核对：只有 **3 个 xHCI**（06:00.3 / 06:00.4 / 07:00.0），键盘 0c45:8006 与启动盘同在 06:00.3，1TB 在 06:00.4 的 USB2 Hub 后面 | 宿主 `lspci` 无 `08:00.x`，而 Morion 的 AMD-Vi 事件出现 `sid=0x801/0x804`，说明内核盲扫 0..255 造出了幽灵控制器 | 已改为**只沿 PCI 桥递归枚举** + 驱动侧 BAR0 去重；镜像已刷（ESP/PERSIST 哈希一致）。待真机确认 `ctrl#N at 6:0.3/6:0.4/7:0.0` 只有三台、无 `skip duplicate` |
| 2026-11-27 | `29d8882835ed…`（NOGUI 键盘/启动版） | 内置键盘是 **AT Translated Set 2 / i8042 serio0**；上一版 `cfg` 未开 translation、且 mfs 在块卷就绪前启动 | 真机日志：`kbd: first scancode received` 后无后续；`mfs: mount/format FAILED` 连续重启、ext2 反复失败 | 已加完整 i8042 初始化（translation/时钟/IRQ/0xF4 ACK）、mfs 等待块卷、ext2 idle；镜像已刷（哈希一致） |
| 2026-11-28 | `d3b85192504b…`（NOGUI 枚举回退版） | 内置键盘上下键可滚动内核日志，普通键无回显；`vol: 0 nsid=0 sectors=0 kind=unknown backend=ide` | 键盘本身是通的（方向键走 `sys_console_scroll`）；真正的问题是递归 PCI 枚举漏掉 NVMe，block 回退 IDE，MFS 失败导致 shell 无提示符 | 已回退全总线扫描、保留 xHCI BAR0 去重；镜像已刷（哈希一致） |
| 2026-11-28 | `8d0c052913a0…`（NOGUI absent 协议版） | 无 ext2/ISO/MFS 的服务仍被 init 反复重启 | 用户要求：驱动确认硬件不存在后不要再加载该服务 | 新增 `SYS_MARK_ABSENT`/`SYS_DOMAIN_ABSENT`；ext2、iso9660、mfs 接入，init 命中后打印一次并停用。镜像已刷（哈希一致） |
| 2026-11-28 | `ef9cfaa1ee15…`（NOGUI 盘符/Hub 版） | 内置键盘已可用、shell 正常；外接键盘 `Configure Endpoint FAILED`；1TB 在 ctrl#1 的 USB2 Hub 后面，Hub 已枚举但下游端口没有扫到；MFS 卷是 MFS8 旧格式 | 照片：`mfs: on-disk magic MFS8 != expected MFS9`；`hub ports=3` 后无下游端口日志；USB3 Hub `hub descriptor FAILED` | 新增盘符（C:..Z:）、Hub 端口诊断、HID Configure Endpoint cc 诊断；镜像已刷（哈希一致）。待测 `drives`/`ls C:`、`hub port N ...`、`kbd Configure Endpoint cc=…`；MFS 需执行 `mfs.migrate` |
| 2026-11-28 | `9dc51ab38fc8…`（NOGUI 盘符跟随/Hub12 版） | `mfs.migrate` 成功（MFS8→MFS9）；盘符表 C:..K: 正常；但 `ls C:` 仍找 `/usb0`，因为 `mount C: /data` 后别名没跟随 | 照片：`/data -> domain 6 vol 0`，`ls C:` 报 cannot open /usb0；USB3 Hub 对 9 字节 hub 描述符 STALL；USB2 Hub 三端口 status=0x0 | 盘符改为跟随实际挂载点；Hub 描述符改 12 字节；HID 记录 bulkin_dci；kbd 5s 日志只打一次。镜像已刷（哈希一致） |
| 2026-11-28 | `ed224404f182…`（NOGUI HID cc17/Hub cfg 版） | 照片拿到 `kbd Configure Endpoint cc=17 dci=3 mps=16 interval=1 ring=0xd530000`；USB3 Hub 仍 `hub descriptor FAILED` | cc=17 = Invalid TR Dequeue Pointer（槽位环页复用残留 TRB）；USB3 Hub 未配置时对 class 请求 STALL | `Ring::new` 清零整条环；cc=17 时自动换 Bulk OUT 环重试；读 Hub 描述符前先 SET_CONFIGURATION。镜像已刷（哈希一致）。待测 `kbd endpoint ring retried … OK` / `USB HID keyboard ready`、USB3 Hub `hub ports=4` 与 1TB 出现 |
