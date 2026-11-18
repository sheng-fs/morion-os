# 身份与授权模型：Principal + Grant

> 状态：**已实现（P0–P5 + 对抗性安全探针）**。MFS9 已替换 04b 的 uid/gid 过渡实现；
> 原生 shell 不再提供 `chmod` / `chown`。本文是身份与授权的权威设计；
> [design-permissions.md](design-permissions.md) 保留为 04b 的历史设计记录，
> 其中的 uid/gid/root 描述**不得**作为当前实现依据。
>
> 目标：放弃传统 UID/GID，把「身份」与「授权」都纳入能力模型；不引入 setuid、隐式 root、组解析。

## 1. 目标与非目标

**目标**

- 身份不可伪造：文件服务看到的发起者身份由**内核**填写，不信任消息里的自报字段。
- 无隐式权威：不存在「uid 0 什么都能做」；`ADMIN` 是显式授予的权利。
- 无组：用「角色主体」替代 gid，一个域可同时持有主主体与若干角色主体。
- 可撤销、可审计：授权与撤销都是显式操作；`grants` 可查节点授权。独立的审计日志通道是后续项。
- 性能不退化：属主快路径只做一次 `u64` 比较；打开时快照权利。

**非目标（本阶段）**

- POSIX 兼容层（`chmod`/`chown`/setuid 的模拟）——留给未来的 libc/兼容服务。
- 分布式身份（公钥主体、跨机签名）。
- 细粒度审计策略引擎、入侵检测（后续安全服务）。

## 2. 术语

| 术语 | 定义 |
| --- | --- |
| Principal（主体） | 持久身份，64 位 `PrincipalId`，由身份服务分配；内核只当不透明值搬运 |
| PrincipalSet | 一个域持有的主体集合：`primary` + 最多 3 个 `role` |
| Rights（权利） | `TRAVERSE(1<<0)`、`READ(1<<1)`、`WRITE(1<<2)`、`CREATE(1<<3)`、`DELETE(1<<4)`、`EXEC(1<<5)`、`ADMIN(1<<6)`、`INHERIT(1<<7)` |
| Grant（授权） | `(node, principal, rights)` 三元组，落在卷级 GRANT_TABLE |
| Owner（属主） | 节点创建时的 `primary` 主体，默认拥有全部权利 |

主体类别（由身份服务维护，不属于内核语义）：

- `system`：引导/内核级服务（`system:init`、`system:store`）。
- `service`：常驻服务（`service:netstack`、`service:fat32`）。
- `user`：登录用户（`user:jinjun`）。
- `role`：角色（`role:audio`、`role:network`、`role:all`）。
- `guest`：匿名会话，仅被授予 `/tmp` 等公共路径。
- `compat`：**仅迁移期**的兼容人格（`compat:<old-uid>`），由 MFS8 迁移产生；
  它是普通主体，没有 `uid 0` 特例，也没有隐式权威。

## 3. 安全性质

1. **不可伪造**：`SYS_PRINCIPAL_OF(域)` 由内核读域表返回；IPC 消息本身不携带可信身份。
2. **无环境权威**：没有 uid/gid 直通；`system:init` 的权威来自它持有的 `ADMIN` 授权。
3. **最小权限**：新域的主体集为空，必须由 `init`/`auth` 通过 `SYS_PRINCIPAL_BIND` 显式绑定。
4. **可撤销**：删除 grant 即撤销；已打开的 fd 保留打开时的权利快照（Unix 语义）。
   “立即失效”的 `revoke --now`（节点 generation）是计划项，尚未实现。
5. **可审计（部分）**：`grants` 可查节点上的授权条目；`bind/grant/revoke` 的独立
   审计日志通道是后续项，当前只靠调用方与服务日志。
6. **卷级操作不按路径放行**：快照 / 回滚 / GC / fsck / sync / mkfs / setprimary / 迁移 /
   用量查询统一要求「当前卷根目录 `ADMIN`」；未绑定域（回退 `guest`）在切换卷之前即被拒。
7. **匿名 guest 无管理权威**：新建卷的根目录只给 `guest` 授 `TRAVERSE|READ`，
   不再给 `WRITE/CREATE/DELETE/ADMIN` —— 否则 guest 可删任意根级条目并调用卷管理操作。

## 4. 内核接口

内核不理解 principal 的业务含义，只保证「域 → 主体集」的绑定不可伪造，并提供查询。

```
SYS_PRINCIPAL_INFO(70)   rdi = 用户缓冲(4 × u64)
    写回本域 PrincipalSet：[primary, role0, role1, role2]，未使用槽为 0。
    返回 1 / 0（缓冲非法）。

SYS_PRINCIPAL_BIND(71)   rdi = 目标域, rsi = 用户缓冲(4 × u64)
    设置目标域的主体集。门禁：调用者须持有 Capability::Identity。
    用于 init 绑服务主体、auth 绑登录会话。返回 1 / 0。

SYS_PRINCIPAL_OF(72)     rdi = 目标域, rsi = 用户缓冲(4 × u64)
    只读查询任意域的主体集。门禁：Capability::Identity。
    文件服务用它按 IPC 的 msg.from 取得发起者，而不是相信请求里的字段。
```

- 新增两张无参能力：`Capability::Identity`（只读，`CAP_KIND_IDENTITY = 8`）与
  `Capability::IdentityBind`（绑定，`CAP_KIND_IDENTITY_BIND = 9`）：
  - `init`：绑定信任根（引导期给各域绑主体），同时持只读 `Identity` 与写 `IdentityBind`；
  - `mfs_srv` / `mount_srv` / `fat32_srv`：**只读**查询发起者主体
    （`SYS_PRINCIPAL_OF`），不绑定任何域；
  - `shell`：**过渡**的登录代理（`su`/`login` 时重绑本域主体），只持 `IdentityBind`；
    `auth` 服务落地后收回。
  - 能力审计（`cap-audit`）把以上持有点列为正向要求。
  - `Identity` 只覆盖 `SYS_PRINCIPAL_OF`（读）；`SYS_PRINCIPAL_BIND`（写）需要另一张
    `IdentityBind`。两者分离，只读服务拿不到绑定权。
- `Domain` 增加 `principals: [u64; 4]`：
  - `create()` 置零；
  - `reset()`（原地重启）**保留**，服务重启后身份不变；
  - `destroy()` 随域一起清除。
- 未绑定主体的运行期域在 MFS 侧回退为 `guest`（`identity::GUEST`），只能靠显式 grant
  访问；它不会被误当成某个登录用户或 root。
- **退役 `SYS_CRED(67)`**：号段保留但不再使用；用户态改用 70–72（shell 的 `su`/`login`
  已改用 `SYS_PRINCIPAL_BIND`）。
- 引导期：`init` 自绑 `system:init`，按服务名绑 `service:<name>`；`app` / `shell`
  暂绑 `user:<account-id>` + `role:all`（当前引导期用 `user:1000` 作为临时账号序号，
  它不是 POSIX uid，`0` 没有特殊含义），登录后由 shell 重绑。不再有「引导域一律 root」。

## 5. MFS9 磁盘布局

MFS8 → MFS9 的修订号 +1；MFS8 卷**拒绝挂载**并提示迁移。

**节点元数据（40 B 不变）**

| 偏移 | 大小 | 含义 |
| --- | --- | --- |
| `+0` | u16 | 属主权利位（原 `mode`，去掉 setuid/setgid/sticky 语义） |
| `+2` | u16 | 保留 |
| `+32` | u64 | `owner_principal`（替代 uid/gid 各 u16） |

**卷级 GRANT_TABLE**

- 条目定长 24 B：`{ ino: u64, principal: u64, rights: u32, flags: u32 }`。
- 按 `(ino, principal)` 升序存放，COW 提交，随快照一起回滚。
- 盘上是块链 `MFGT`：每块 payload = `count u32 | next u32 | entries[170]`；超级块
  `+40 grant_root` / `+44 grant_count`，快照记录 `+20 grant_root`。
- 内存侧是定长有序数组（上限 2048 条），二分查找；`grant`/`revoke` 后整表 COW 重建。
- 溢出（>2048 条）返回 `ENOSPC`，不做静默丢弃。
- GC 把「当前表 + 每张快照的表」都视为可达根（授权链不在目录树里，漏标会被回收）。

**访问判定（顺序即性能路径）**

1. 主体集包含 `owner_principal` → 用属主权利位（一次 `u64` 比较，快路径）。
2. 否则在 GRANT_TABLE 中按 `ino` 查找，命中任一持有主体的条目 → 取权利并集。
3. 目录穿越逐级要求 `TRAVERSE`；创建要求父目录 `CREATE|WRITE`；删除要求节点 `DELETE` 或父目录 `ADMIN`。
4. `open` 时把有效权利快照进 `MfsFd`（与旧行为一致）；路径操作每次重判。
5. `ADMIN` 覆盖读/写/删除/授权，但**不能**绕过 `TRAVERSE` 之外的内核能力门禁。
6. **卷级管理面**（不按路径寻址）：`SNAP/SNAPLIST/SNAPRESTORE/MIGRATE/GC/FSCK/SYNC/
   MKFS/SETPRIMARY/STAT` 统一要求当前卷根目录 `ADMIN`；未绑定域在卷切换前就被拒，
   防止低权域借 tag 的卷编码把服务内存态切到别的卷。MFS8 的「只服务 migrate」降级
   循环没有根目录可判，改用粗筛「已绑定且非 `guest`」。

新建卷的根授权因此是：

| 主体 | 根目录权利 |
| --- | --- |
| `role:all` | 全部（引导期「同一工作区」的过渡等价物） |
| `guest` | `TRAVERSE \| READ`（只可进入与列目录，写/删/授权一律拒绝） |

**错误码**

- `MFS_EPERM`：调用方主体在该节点上没有任何 grant（不属主、无条目）。
- `MFS_EACCES`：有主体/条目但缺少所需权利。
- 客户端仍归一为 `u64::MAX`，原始码经 `mfs_last_errno()` 读出。

## 6. 身份服务与登录

- 持久主体库：`/system/principals/<name>`，字段 `{id, class, password_hash, roles, created}`。
- `auth` 服务负责：密码校验（Argon2）、分配主体、绑定会话域、签发角色主体。
- `login`：认证成功 → `SYS_PRINCIPAL_BIND(shell_domain, {user, roles...})`。
- `su`：需要目标主体密码，或当前持有 `ADMIN`。
- 服务主体：`init` 在加载服务时绑定 `service:<name>`；服务只获得完成职责所需的最小 grant。
- 包存储：`/system/store` 属主 `system:store`，向 `role:all` 授 `READ|EXEC`。

## 7. 用户态接口

- `libvfs`：`principal_info()`、`grant(path, principal, rights)`、`revoke(path, principal)`、`grants(path)`。
- `Stat` / `DirEntry`：`uid/gid` 替换为 `owner: u64`、`rights: u32`。
- shell：
  - 新增 `whoami`（主体 + 角色）、`grant`、`revoke`、`grants`。
  - **移除 `chmod` / `chown`**；`ls -l`/`stat` 显示 `owner rights`（如 `user:jinjun rwx-`）。
- 兼容：未来 POSIX 层若需要 `chmod/chown`，由 libc 映射为 `grant/revoke`，不进入原生 shell。

## 8. 迁移

1. MFS9 挂载时校验修订号；MFS8 卷返回明确错误，不写盘。mfs_srv 挂载失败后进入
   **只服务 `mfs.migrate` 的降级循环**（其它请求一律失败），迁移成功后继续正常启动。
2. `mfs.migrate <vol>`（省略卷号 = 主卷）：
   - `uid N` → `compat:N`（迁移期**兼容人格**）。它只是普通主体，迁移后要靠显式
     grant 获得权利；**没有** `uid 0` 特例，也没有隐式 root；
   - 老 `mode` 的 owner 位 → 属主权利位（`r/w/x` + `DELETE` + `ADMIN`，目录再加 `CREATE`）；
   - group 位 → `role:<gid>` 的 grant，other 位 → `role:all` 的 grant；
   - 根目录补 `role:all` 的有限权利与 `guest` 的 `TRAVERSE|READ`（与新建卷一致）；
   - 盘上原 `uid 0` 文件迁移后归 `compat:0`，管理员再按需 `grant` 给真实主体。
3. 迁移是显式操作，失败可重试；不自动改写旧卷。迁移成功后超级块 magic/version
   变为 `MFS9`/9，普通挂载即可读。

## 9. 测试计划（已落地）

- 内核：`PrincipalSet` 默认零、`reset` 保留、`destroy` 清除、`BIND/OF` 门禁。
- MFS：属主快路径、角色并集、`ADMIN` 覆盖、`revoke` 后路径操作被拒、
  grant 表经 GC / 快照后仍保持；FS-13 已改为 grant/revoke 断言。
- 迁移：MFS8 拒挂 + `mfs.migrate` 的降级服务循环（显式操作，不自动改写）。
- 回归：FS-34（无 grant → `EPERM`）、FS-35（授权可读、非属主 grant → `EPERM`、
  自建文件属主 = `guest`）、FS-36（非属主 revoke → `EPERM`）、FS-37（`ENOENT`）；
  `cap-audit` 覆盖 `Identity` 能力；QEMU `REGRESS_EXIT=0`。

**对抗性安全探针（SEC-1..10，`user/hello` 以未绑定域运行）**

| 编号 | 攻击面 | 期望 |
| --- | --- | --- |
| SEC-1 | 主体伪造：新域自报身份 | `SYS_PRINCIPAL_INFO` 返回全 0，不是任何用户/系统主体 |
| SEC-2 | 身份提权：自绑 `system:init` | 无 `Identity` → `SYS_PRINCIPAL_BIND` 失败，之后仍未绑定 |
| SEC-3 | 身份枚举：查询别的域主体 | 无 `Identity` → `SYS_PRINCIPAL_OF` 失败 |
| SEC-4 | 卷管理：`MFS_STAT` | 无根目录 `ADMIN` → 拒绝 |
| SEC-5 | 卷管理：`MFS_SNAPLIST` | 拒绝（且不触碰目标卷） |
| SEC-6 | 路径绕过：父目录无 `TRAVERSE`、子文件有 `READ` | `EACCES`（可达性优先） |
| SEC-7 | 路径绕过：软链接指向无 `TRAVERSE` 目录 | `EACCES`（跟随链接不绕过） |
| SEC-8 | 删除提权：根目录下他人文件 | `EACCES`（无 `DELETE`、父目录无 `ADMIN`） |
| SEC-9 | 删除提权：有父目录 `WRITE` 但无 `DELETE` | `EACCES` |
| SEC-10 | 句柄伪造：直连 MFS 读 fd 0..7 | 全部失败（fd 归属按 `msg.from` 校验） |

首轮基线（加固前）实测 `1110011011`：SEC-4/SEC-5/SEC-8 被突破 —— 低权域能调用
`MFS_STAT`/`MFS_SNAPLIST`，并能凭根目录的 guest `ADMIN` 删除他人根级文件。加固后
`1111111111`，QEMU 回归输出 `app: SEC1..10 adversarial suite OK` 且 `REGRESS_EXIT=0`。

## 10. 已知残余风险与演进

- **`role:all` 仍含 `ADMIN`**：引导期给每个会话都带 `role:all`，所以登录用户（`user:1000`）
  在根目录上仍是卷管理员。这是「引导期所有人同一工作区」的过渡等价物；真正的账号/角色
  模型落地后应把 `ADMIN` 从公共角色移出，只授给明确的系统/管理角色。
- **`shell` 持有 `Identity`**：它目前是登录代理，能重绑本域主体（包括绑成 `system:init`）。
  信任边界因此包含 shell；`auth` 服务落地后应把绑定能力从 shell 收回。
- **fd 权利是打开时快照**：`revoke` 后已打开的 fd 仍保留当时权利（Unix 语义）；需要立即
  生效时要等计划中的 `revoke --now`（节点 generation）落地。
- **快照回滚会恢复旧 GRANT_TABLE**：回滚是整卷恢复，授权表随快照一起回到过去；已撤销的
  授权可能"复活"。这是备份/恢复语义，且回滚已被卷管理门禁限定为根目录管理员。
- 演进：主体集可扩展为可衰减的能力句柄（带 caveat 的 token），支持过期与路径前缀；
  `grant/revoke` 事件走独立审计通道；POSIX 层的 `chmod/chown` 只作为兼容前端。
