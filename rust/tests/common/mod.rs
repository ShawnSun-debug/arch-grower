//! 集成测试共用：环境变量的互斥保护。
//!
//! `std::env::set_var` 是**进程级全局状态**，而 cargo test 默认并行跑同一个
//! 测试二进制里的所有用例。多个用例各自动 `ARCH_SHADOW` / `ARCH_TODAY` 时
//! 会互相覆盖，表现为"单独跑能过、一起跑就挂"。
//!
//! 这里用一把进程内互斥锁把"设环境变量 → 跑逻辑 → 还原"这一段串起来。
//! 注意它只能跨线程互斥（同一测试二进制内有效），跨进程要靠 CI 的
//! `--test-threads=1`；对现在的失败已经够用。

use std::sync::{Mutex, MutexGuard, OnceLock};

/// 全局锁。被毒化（某用例持有锁时 panic）时照样放行——测试已经失败了，
/// 不要在恢复锁上再制造第二个错误。
fn lock() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 在持有环境变量锁的前提下执行一段逻辑；退出时还原被改动的变量。
///
/// 用法：
/// ```ignore
/// with_env(&[("ARCH_SHADOW", "on")], || {
///     // 这段里的环境变量是稳定的
/// });
/// ```
pub fn with_env<T>(vars: &[(&str, &str)], f: impl FnOnce() -> T) -> T {
    let _guard = lock();
    let previous: Vec<(String, Option<String>)> = vars
        .iter()
        .map(|(key, _)| ((*key).to_string(), std::env::var(key).ok()))
        .collect();
    for (key, value) in vars {
        std::env::set_var(key, value);
    }

    let result = f();

    for (key, old) in previous {
        match old {
            Some(value) => std::env::set_var(&key, value),
            None => std::env::remove_var(&key),
        }
    }
    result
}

/// 在当前测试进程里独占环境变量，直到 guard 被丢弃。
///
/// 适合一个用例里连续做多件事、中途不需要还原的场景。
pub struct EnvGuard {
    _guard: MutexGuard<'static, ()>,
    previous: Vec<(String, Option<String>)>,
}

impl EnvGuard {
    pub fn new(vars: &[(&str, &str)]) -> Self {
        let guard = lock();
        let previous = vars
            .iter()
            .map(|(key, _)| ((*key).to_string(), std::env::var(key).ok()))
            .collect();
        for (key, value) in vars {
            std::env::set_var(key, value);
        }
        Self {
            _guard: guard,
            previous,
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, old) in std::mem::take(&mut self.previous) {
            match old {
                Some(value) => std::env::set_var(&key, value),
                None => std::env::remove_var(&key),
            }
        }
    }
}
