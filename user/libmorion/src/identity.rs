//! 主体（Principal）与权利（Rights）的用户态约定。
//!
//! 内核只保存 `[primary, role0, role1, role2]` 四个不透明 `u64`，不理解它们的含义；
//! 语义由这里定义，并由身份服务（`auth`）/ 监督者 `init` 负责分配与绑定。
//! 设计见 `docs/design-identity.md`。
//!
//! 编码：高 8 位是类别，低 56 位是序号。选择类别分段而不是全局自增，是为了让
//! 「系统主体 / 服务主体 / 用户 / 角色 / 访客」在日志与授权表里一眼可辨。

/// 系统级主体（`system:init`、`system:store`）。
pub const CLASS_SYSTEM: u64 = 1;
/// 常驻服务主体（`service:<域号>`）。
pub const CLASS_SERVICE: u64 = 2;
/// 登录用户主体（`user:<account-id>`；序号由 auth 分配，不是 POSIX uid）。
pub const CLASS_USER: u64 = 3;
/// 角色主体（`role:<n>`；只是普通主体，不对应传统 gid）。
pub const CLASS_ROLE: u64 = 4;
/// 访客主体（匿名会话）。
pub const CLASS_GUEST: u64 = 5;
/// 迁移期兼容人格（`compat:<old-uid>`）。
///
/// **只由 MFS8 → MFS9 迁移产生**：它是普通主体，迁移后靠显式 grant 获得权利，
/// 没有 `uid 0` 特例，也没有隐式权威。新卷与新主体不使用这个类别。
pub const CLASS_COMPAT: u64 = 6;

const CLASS_SHIFT: u32 = 56;

const fn make(class: u64, ordinal: u64) -> u64 {
    (class << CLASS_SHIFT) | (ordinal & ((1 << CLASS_SHIFT) - 1))
}

/// 系统主体：监督者 `init`。
pub const SYSTEM_INIT: u64 = make(CLASS_SYSTEM, 1);
/// 系统主体：包存储（`/system/store`）。
pub const SYSTEM_STORE: u64 = make(CLASS_SYSTEM, 2);
/// 系统主体：卷属主（新建/迁移后根目录的 owner）。
///
/// 它只是属主主体，权利来自格式化时写入的显式 grant，**不是 root**。
pub const SYSTEM_VOLUME: u64 = make(CLASS_SYSTEM, 3);

/// 服务主体：按域号派生。服务重启（域号不变）后身份保持不变。
pub const fn service(domain: u64) -> u64 {
    make(CLASS_SERVICE, domain)
}

/// 用户主体：`id` 是 auth 分配的稳定账号序号，**不是 POSIX uid**；0 没有特殊含义。
pub const fn user(id: u64) -> u64 {
    make(CLASS_USER, id)
}

/// 角色主体：只是普通主体，不对应传统 gid。
pub const fn role(n: u64) -> u64 {
    make(CLASS_ROLE, n)
}

/// 迁移期兼容人格：把 MFS8 盘上的旧 `uid` 映射成一个普通主体。
///
/// 仅用于 `mfs.migrate`；迁移完成后它不是特殊身份，也不会被任何代码路径特判。
pub const fn compat(old_uid: u64) -> u64 {
    make(CLASS_COMPAT, old_uid)
}

/// 公共角色：所有会话都持有（用于 `/tmp`、`/system/store` 等公共路径）。
pub const ROLE_ALL: u64 = role(1);

/// 访客主体。
pub const GUEST: u64 = make(CLASS_GUEST, 1);

/// 权利位（与 MFS GRANT_TABLE 的 `rights: u32` 一致）。
pub const RIGHT_TRAVERSE: u32 = 1 << 0;
pub const RIGHT_READ: u32 = 1 << 1;
pub const RIGHT_WRITE: u32 = 1 << 2;
pub const RIGHT_CREATE: u32 = 1 << 3;
pub const RIGHT_DELETE: u32 = 1 << 4;
pub const RIGHT_EXEC: u32 = 1 << 5;
pub const RIGHT_ADMIN: u32 = 1 << 6;
pub const RIGHT_INHERIT: u32 = 1 << 7;

/// 属主默认权利：全部。
pub const RIGHTS_OWNER: u32 = RIGHT_TRAVERSE
    | RIGHT_READ
    | RIGHT_WRITE
    | RIGHT_CREATE
    | RIGHT_DELETE
    | RIGHT_EXEC
    | RIGHT_ADMIN
    | RIGHT_INHERIT;

/// 一个域的主体集合。
pub type PrincipalSet = [u64; 4];

/// 构造只有主主体的集合。
pub const fn only(primary: u64) -> PrincipalSet {
    [primary, 0, 0, 0]
}

/// 构造「主主体 + 角色」的集合（最多 3 个角色，多出的忽略）。
pub const fn with_roles(primary: u64, roles: &[u64]) -> PrincipalSet {
    let mut set = [primary, 0, 0, 0];
    let mut i = 0;
    while i < roles.len() && i < 3 {
        set[i + 1] = roles[i];
        i += 1;
    }
    set
}
