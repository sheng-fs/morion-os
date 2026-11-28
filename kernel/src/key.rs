//! 键盘按键队列 (G4)
//!
//! 键盘域 (`kbd_srv`) 把 scancode 解码成一个字节后经 `SYS_KEY_PUSH` 推进队列; 消费方
//! (`gfx_srv` 的屏幕控制台) 经 `SYS_KEY_READ` **阻塞取**一个字节。
//!
//! 内核在这里**不做任何解释** —— 可打印字符、退格、回车都只是一个字节。行编辑、回显、
//! 行历史全在用户态, 这正是 G4「把输入搬出内核」的意思: 内核终端自此只剩输出。
//!
//! 队列满时**丢弃新键** (交互输入绝不阻塞内核)。

use crate::scheduler::{wake_one, KEY_WAIT};
use spin::Mutex;

/// 环形队列容量 (字节): 够兜住一次打字突发。
const QUEUE_LEN: usize = 64;

/// 按键环形队列 (纯数据结构, 便于单独单测)。
struct KeyQueue {
    buf: [u8; QUEUE_LEN],
    /// 最老字节的下标。
    head: usize,
    /// 下一个写入位置的下标。
    tail: usize,
    /// 当前字节数 (≤ `QUEUE_LEN`)。
    count: usize,
}

impl KeyQueue {
    const fn new() -> KeyQueue {
        KeyQueue {
            buf: [0; QUEUE_LEN],
            head: 0,
            tail: 0,
            count: 0,
        }
    }

    /// 推入一个字节; 队列已满时**丢掉最老的键**，保证新按下的键（回车 / Ctrl+C）
    /// 永远能进队列 —— 否则等待期间用户按的 Ctrl+C 会被静默丢弃，卡住的调用
    /// 永远等不到取消信号。
    fn push(&mut self, c: u8) {
        if self.count >= QUEUE_LEN {
            self.pop();
        }
        self.buf[self.tail] = c;
        self.tail = (self.tail + 1) % QUEUE_LEN;
        self.count += 1;
    }

    /// 取走最老的字节; 空队列返回 `None`。
    fn pop(&mut self) -> Option<u8> {
        if self.count == 0 {
            return None;
        }
        let c = self.buf[self.head];
        self.head = (self.head + 1) % QUEUE_LEN;
        self.count -= 1;
        Some(c)
    }

    /// 取出队列里的 Ctrl+C（`0x03`）。
    ///
    /// 找到则返回 `true`，且**清空整个队列**：取消意味着"放弃等待期间的一切输入"，
    /// 用户卡住时乱按的键不应在恢复后串进下一行命令；找不到则原样放回，返回 `false`。
    fn take_cancel(&mut self) -> bool {
        let mut tmp = [0u8; QUEUE_LEN];
        let mut n = 0usize;
        let mut found = false;
        while let Some(c) = self.pop() {
            if c == 0x03 && !found {
                found = true;
            } else {
                tmp[n] = c;
                n += 1;
            }
        }
        if found {
            return true;
        }
        for &c in &tmp[..n] {
            self.push(c);
        }
        false
    }
}

static QUEUE: Mutex<KeyQueue> = Mutex::new(KeyQueue::new());

/// 推进一个按键字节 (`SYS_KEY_PUSH`), 并唤醒阻塞在 [`KEY_WAIT`] 上的取键者。
pub fn push(c: u8) {
    QUEUE.lock().push(c);
    wake_one(KEY_WAIT);
}

/// 取走一个按键字节 (`SYS_KEY_READ`); 队列为空返回 `None`, 由调用方自行阻塞。
pub fn pop() -> Option<u8> {
    QUEUE.lock().pop()
}

/// 从队列里**取出** Ctrl+C（`0x03`）；找到返回 `true`，同时**清空队列**。
///
/// 供可中断的同步 IPC (`SYS_CALL_CANCELABLE`) 使用：用户在等一个卡住的服务时按
/// Ctrl+C，就是「放弃这次调用」。取消即作废等待期间按下的所有键，恢复后提示符
/// 是干净的，不会把卡住时乱敲的字符串进下一行命令。
pub fn take_cancel() -> bool {
    QUEUE.lock().take_cancel()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pops_in_fifo_order() {
        let mut q = KeyQueue::new();
        assert_eq!(q.pop(), None);
        q.push(b'a');
        q.push(b'b');
        assert_eq!(q.pop(), Some(b'a'));
        assert_eq!(q.pop(), Some(b'b'));
        assert_eq!(q.pop(), None);
    }

    #[test]
    fn drops_oldest_key_when_full() {
        let mut q = KeyQueue::new();
        for i in 0..QUEUE_LEN as u8 {
            q.push(i);
        }
        q.push(0xFF); // 满: 丢最老的, 新键必须进队列 (回车/Ctrl+C 不能被吞)
        assert_eq!(q.count, QUEUE_LEN);
        let mut first = None;
        let mut last = None;
        while let Some(c) = q.pop() {
            if first.is_none() {
                first = Some(c);
            }
            last = Some(c);
        }
        assert_eq!(first, Some(1)); // 0 被挤掉
        assert_eq!(last, Some(0xFF)); // 最新按下的键在
    }

    /// 跨越环形缓冲末尾的读写顺序必须正确。
    #[test]
    fn wraps_around_the_ring() {
        let mut q = KeyQueue::new();
        for i in 0..40u8 {
            q.push(i);
        }
        for i in 0..40u8 {
            assert_eq!(q.pop(), Some(i));
        }
        // head = tail = 40: 再填满会跨过缓冲末尾回绕。
        for i in 0..QUEUE_LEN as u8 {
            q.push(i);
        }
        for i in 0..QUEUE_LEN as u8 {
            assert_eq!(q.pop(), Some(i));
        }
    }

    /// Ctrl+C 取消：清空整个队列（卡住时乱按的键不应串进下一行命令）。
    #[test]
    fn take_cancel_clears_queue() {
        let mut q = KeyQueue::new();
        for &c in b"ab\x03cd" {
            q.push(c);
        }
        assert!(q.take_cancel());
        assert_eq!(q.pop(), None, "取消后队列应为空");
        assert!(!q.take_cancel(), "队列里没有第二个 Ctrl+C");
        assert_eq!(q.pop(), None);
    }

    /// 没有 Ctrl+C 时 take_cancel 不丢任何键。
    #[test]
    fn take_cancel_preserves_queue_without_ctrl_c() {
        let mut q = KeyQueue::new();
        for &c in b"abcd" {
            q.push(c);
        }
        assert!(!q.take_cancel());
        assert_eq!(q.pop(), Some(b'a'));
        assert_eq!(q.pop(), Some(b'b'));
        assert_eq!(q.pop(), Some(b'c'));
        assert_eq!(q.pop(), Some(b'd'));
        assert_eq!(q.pop(), None);
    }
}
