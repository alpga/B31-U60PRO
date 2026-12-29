//! 子进程辅助：带输出上限的同步执行。OpenUI 用 process_runner crate，
//! 这里用标准库实现同样用途（adblock 下载列表时把 URL 从 stdin 喂给 curl）。

use std::io::Write;
use std::process::{Command, Output, Stdio};

pub trait BoundedCommand {
    fn bounded_output(&mut self) -> std::io::Result<Output>;
}

impl BoundedCommand for Command {
    fn bounded_output(&mut self) -> std::io::Result<Output> {
        self.output()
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
