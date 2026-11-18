//! 驱动 manifest 与 ABI 版本契约。
//!
//! 驱动注册表（[`Registry`](crate::registry::Registry)）只描述"谁认领哪台设备"；本模块
//! 补上**可持久化 / 可跨进程传递**的 manifest 与 ABI 版本。设备管理器与 `init` 用同一
//! 份结构做准入：ABI 不匹配的驱动不进入注册表，也不被监督启动。
//!
//! ABI 版本是**整数**而不是字符串：比较是常数时间，且不会出现"v1.2.3 的语义差异"这类
//! 无法自动判定的问题。破坏性变更必须递增版本；新增可选字段不递增。

use crate::device::{Class, DeviceInfo};
use crate::registry::DriverDescriptor;

/// 当前驱动 ABI 版本。
pub const DRIVER_ABI_VERSION: u16 = 1;

/// 一份驱动 manifest —— 驱动域在注册表里登记自己的最小信息。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DriverManifest {
    /// manifest 自述的 ABI 版本；必须与宿主 [`DRIVER_ABI_VERSION`] 相等。
    pub abi_version: u16,
    /// 驱动标识（日志 / 诊断用，不参与设备匹配）。
    pub id: &'static str,
    /// 功能类。
    pub class: Class,
    /// 注册优先级：越大越优先（厂商驱动覆盖通用驱动）。
    pub priority: u8,
    /// 期望的 PCI 厂商号（0 = 不限制）。
    pub vendor_id: u16,
    /// 期望的 PCI 设备号（0 = 不限制）。
    pub device_id: u16,
}

impl DriverManifest {
    /// 用当前 ABI 版本构造 manifest。
    pub const fn new(
        id: &'static str,
        class: Class,
        priority: u8,
        vendor_id: u16,
        device_id: u16,
    ) -> Self {
        Self {
            abi_version: DRIVER_ABI_VERSION,
            id,
            class,
            priority,
            vendor_id,
            device_id,
        }
    }

    /// 宿主 ABI 是否兼容本 manifest。
    pub fn compatible_with(&self, host_abi: u16) -> bool {
        self.abi_version == host_abi
    }

    /// 转成注册表条目；`matches` 是额外的设备判定函数。
    pub fn descriptor(&self, matches: fn(&DeviceInfo) -> bool) -> DriverDescriptor {
        DriverDescriptor {
            id: self.id,
            class: self.class,
            priority: self.priority,
            vendor_id: self.vendor_id,
            device_id: self.device_id,
            matches,
        }
    }
}

/// 一份驱动的**准入结果**：设备管理器在启动驱动域之前做一次。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ManifestAdmission {
    /// ABI 匹配，可以启动。
    Accepted,
    /// manifest 的 ABI 与宿主不匹配。
    AbiMismatch { driver: u16, host: u16 },
}

impl DriverManifest {
    /// 准入检查。
    pub fn admit(&self, host_abi: u16) -> ManifestAdmission {
        if self.compatible_with(host_abi) {
            ManifestAdmission::Accepted
        } else {
            ManifestAdmission::AbiMismatch {
                driver: self.abi_version,
                host: host_abi,
            }
        }
    }
}
