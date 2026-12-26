//! 后台阻塞任务线程池：把同步 I/O 移到后台线程，避免阻塞 UI。
//!
//! `submit` 立即返回；结果由调用方写入共享队列，主循环 `poll` 取回。
//! 默认 4 个 worker（`ZEN_TASK_WORKERS` 覆盖）。

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;

type Job = Box<dyn FnOnce() + Send + 'static>;

struct TaskQueue {
    jobs: Mutex<VecDeque<Job>>,
    wake: Condvar,
}

/// 固定 worker 数的阻塞任务池。
pub struct TaskPool {
    queue: Arc<TaskQueue>,
}

impl TaskPool {
    /// 创建线程池：`workers` 个后台线程，名字前缀 `name`。
    pub fn new(name: &str, workers: usize) -> Self {
        let workers = workers.max(1);
        let queue = Arc::new(TaskQueue {
            jobs: Mutex::new(VecDeque::new()),
            wake: Condvar::new(),
        });
        for index in 0..workers {
            let queue = Arc::clone(&queue);
            let _ = thread::Builder::new()
                .name(format!("{name}-{index}"))
                .spawn(move || loop {
                    let job = {
                        let mut guard = match queue.jobs.lock() {
                            Ok(guard) => guard,
                            Err(_) => return,
                        };
                        loop {
                            if let Some(job) = guard.pop_front() {
                                break job;
                            }
                            guard = match queue.wake.wait(guard) {
                                Ok(guard) => guard,
                                Err(_) => return,
                            };
                        }
                    };
                    job();
                });
        }
        Self { queue }
    }

    /// 提交一个后台任务（立即返回，不阻塞调用线程）。
    pub fn submit(&self, job: impl FnOnce() + Send + 'static) {
        if let Ok(mut guard) = self.queue.jobs.lock() {
            guard.push_back(Box::new(job));
            self.queue.wake.notify_one();
        }
    }
}

/// 共享的阻塞 I/O 任务池（进程内单例）。
///
/// 默认 4 线程，可用 `ZEN_TASK_WORKERS`（1..=16）覆盖。
pub fn shared() -> &'static TaskPool {
    static POOL: OnceLock<TaskPool> = OnceLock::new();
    POOL.get_or_init(|| {
        let workers = std::env::var("ZEN_TASK_WORKERS")
            .ok()
            .and_then(|value| value.trim().parse::<usize>().ok())
            .filter(|n| *n > 0 && *n <= 16)
            .unwrap_or(4);
        TaskPool::new("lx-task", workers)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn submitted_job_runs_off_caller_thread() {
        let pool = TaskPool::new("task-test", 2);
        let caller = thread::current().id();
        let (tx, rx) = mpsc::channel();
        pool.submit(move || {
            let _ = tx.send(thread::current().id() != caller);
        });
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)),
            Ok(true),
            "任务应在后台线程执行"
        );
    }

    #[test]
    fn submit_returns_immediately_even_if_jobs_block() {
        let pool = TaskPool::new("task-test-block", 1);
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let (done_tx, done_rx) = mpsc::channel::<u32>();
        pool.submit(move || {
            let _ = gate_rx.recv_timeout(Duration::from_secs(2));
            let _ = done_tx.send(7);
        });
        // 提交第二个任务：submit 自身不能阻塞（即使唯一 worker 正被第一个任务占住）。
        let start = std::time::Instant::now();
        pool.submit(|| {});
        assert!(
            start.elapsed() < Duration::from_millis(200),
            "submit 应立即返回"
        );
        let _ = gate_tx.send(());
        assert_eq!(done_rx.recv_timeout(Duration::from_secs(2)), Ok(7));
    }

    #[test]
    fn shared_pool_reuses_same_instance() {
        let a = shared() as *const TaskPool;
        let b = shared() as *const TaskPool;
        assert_eq!(a, b);
    }
}
