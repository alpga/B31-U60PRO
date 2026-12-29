//! 子进程辅助：带输出上限与超时的同步执行。OpenUI 用 process_runner crate，
//! 这里用标准库实现同样用途（adblock 下载列表、egress/wifi_uplink 网络脚本）。

use std::io::{Read, Write};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

pub trait BoundedCommand {
    fn bounded_output(&mut self) -> std::io::Result<Output>;
}

impl BoundedCommand for Command {
    fn bounded_output(&mut self) -> std::io::Result<Output> {
        // Same guard as OpenUI's process_runner::output: a stuck iptables or
        // init.d script must never hold a gate permit forever.
        output(self, None, Duration::from_secs(15), 64 * 1024)
    }
}

/// 运行命令并把 `stdin` 喂给它，返回完整输出（超时由命令自身的 `-m` 等参数兜底）。
pub fn output_with_stdin(cmd: &mut Command, stdin: &[u8]) -> std::io::Result<Output> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut pipe) = child.stdin.take() {
        let data = stdin.to_vec();
        std::thread::spawn(move || {
            let _ = pipe.write_all(&data);
        });
    }
    child.wait_with_output()
}

/// 运行命令，可选写入 stdin，超过 `timeout` 杀掉子进程，stdout/stderr 各最多保留 `limit` 字节。
/// 对应 OpenUI 的 `process_runner::output(&mut cmd, stdin, timeout, limit)`。
pub fn output(
    cmd: &mut Command,
    stdin: Option<&[u8]>,
    timeout: Duration,
    limit: usize,
) -> std::io::Result<Output> {
    let mut child = cmd
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    if let (Some(data), Some(mut pipe)) = (stdin, child.stdin.take()) {
        let data = data.to_vec();
        std::thread::spawn(move || {
            let _ = pipe.write_all(&data);
        });
    }

    let read_limited = |pipe: Option<Box<dyn Read + Send>>| -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut pipe) = pipe {
                let mut chunk = [0u8; 8192];
                loop {
                    match pipe.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let room = limit.saturating_sub(buf.len());
                            if room == 0 {
                                break;
                            }
                            let take = n.min(room);
                            buf.extend_from_slice(&chunk[..take]);
                        }
                    }
                }
            }
            buf
        })
    };
    let stdout_thread = read_limited(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let stderr_thread = read_limited(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "command timed out",
                    ));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    };

    let stdout = stdout_thread.join().unwrap_or_default();
    let stderr = stderr_thread.join().unwrap_or_default();
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}
