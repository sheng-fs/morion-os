//! 热插拔事件契约。
//!
//! 设备管理器把"设备出现 / 移除"作为事件投递给驱动监督者；驱动只关心事件，不直接
//! 轮询总线。队列是固定容量、无堆分配，溢出时保留最新事件（旧事件被丢弃）—— 热插拔
//! 场景下"最后一次状态"比"完整历史"更重要。

use crate::device::DeviceInfo;

/// 一条设备事件。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeviceEvent {
    /// 新设备出现（或驱动重新绑定）。
    Added(DeviceInfo),
    /// 设备移除（或驱动解绑）。
    Removed(DeviceInfo),
}

impl DeviceEvent {
    /// 事件涉及的设备。
    pub fn device(&self) -> &DeviceInfo {
        match self {
            DeviceEvent::Added(d) | DeviceEvent::Removed(d) => d,
        }
    }
}

/// 固定容量事件队列。
#[derive(Clone, Copy)]
pub struct DeviceEventQueue<const N: usize> {
    slots: [Option<DeviceEvent>; N],
    head: usize,
    len: usize,
}

impl<const N: usize> DeviceEventQueue<N> {
    /// 空队列。
    pub const fn new() -> Self {
        Self {
            slots: [None; N],
            head: 0,
            len: 0,
        }
    }

    /// 当前事件数。
    pub fn len(&self) -> usize {
        self.len
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 投递一条事件；队列满时丢弃最旧的一条，保留最新状态。
    pub fn push(&mut self, event: DeviceEvent) {
        if N == 0 {
            return;
        }
        if self.len < N {
            let idx = (self.head + self.len) % N;
            self.slots[idx] = Some(event);
            self.len += 1;
        } else {
            self.slots[self.head] = Some(event);
            self.head = (self.head + 1) % N;
        }
    }

    /// 取出一条事件（FIFO）。
    pub fn pop(&mut self) -> Option<DeviceEvent> {
        if self.len == 0 {
            return None;
        }
        let event = self.slots[self.head];
        self.slots[self.head] = None;
        self.head = (self.head + 1) % N;
        self.len -= 1;
        event
    }
}

impl<const N: usize> Default for DeviceEventQueue<N> {
    fn default() -> Self {
        Self::new()
    }
}
