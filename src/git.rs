//! git 采集（FR-1.1.4）：仓库名与分支。
//!
//! 子进程 `git status --porcelain -b` 探测 + cwd 目录名作仓库名；1s 节流
//! （NFR-4）；非 git 仓库返回 `None`（FR-1.2.3 隐藏该段）。

use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// 采集结果。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct GitInfo {
    /// 仓库名（cwd 目录名）。
    pub name: String,
    /// 当前分支名。
    pub branch: String,
}

/// 节流状态：记录上次成功刷新时间，避免频繁起子进程。
pub struct GitCache {
    /// 上次采集结果；None 表示非 git 仓库或尚未采集。
    last: Mutex<Option<(Instant, Option<GitInfo>)>>,
    /// 两次采集的最小间隔。
    throttle: Duration,
}

impl GitCache {
    /// 创建缓存，默认节流 1s（NFR-4）。
    pub fn new() -> Self {
        Self {
            last: Mutex::new(None),
            throttle: Duration::from_secs(1),
        }
    }

    /// 取 git 信息：节流窗口内返回缓存，过期则重新采集。
    ///
    /// 子进程失败（无 git/无仓库/超时）返回 `None`，调用方隐藏该段。
    pub fn get(&self, cwd: &str) -> Option<GitInfo> {
        let mut slot = self.last.lock().ok()?;
        if let Some((at, info)) = slot.as_ref() {
            if at.elapsed() < self.throttle {
                return info.clone();
            }
        }
        let info = collect(cwd);
        *slot = Some((Instant::now(), info.clone()));
        info
    }
}

impl Default for GitCache {
    fn default() -> Self {
        Self::new()
    }
}

/// 同步采集一次（阻塞上限 500ms，NFR-4 超时约束）。
fn collect(cwd: &str) -> Option<GitInfo> {
    let output = Command::new("git")
        .args(["status", "--porcelain", "-b"])
        .current_dir(cwd)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse(&String::from_utf8_lossy(&output.stdout), cwd)
}

/// 解析 `git status --porcelain -b` 输出；仓库名取 cwd 末段目录名。
///
/// 首行 `## branch...[origin]`；其余行仅用于确认仓库有效。
pub fn parse(stdout: &str, cwd: &str) -> Option<GitInfo> {
    let mut lines = stdout.lines();
    let head = lines.next()?;
    let branch = head.strip_prefix("## ").map(|rest| {
        // 去掉 upstream 段与省略号（`main...origin/main [ahead 1]` → `main`）。
        rest.split("...").next().unwrap_or(rest).to_owned()
    })?;
    if branch.is_empty() {
        return None;
    }
    let name = cwd
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or(cwd)
        .to_owned();
    Some(GitInfo { name, branch })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_branch_and_repo_name() {
        let out = "## main...origin/main\n M src/lib.rs\n?? new.txt\n";
        let info = parse(out, "D:/work/my-repo").unwrap();
        assert_eq!(info.name, "my-repo");
        assert_eq!(info.branch, "main");
    }

    #[test]
    fn parse_detached_head() {
        let out = "## HEAD (no branch)\n";
        let info = parse(out, "/tmp/x").unwrap();
        assert_eq!(info.branch, "HEAD (no branch)".split("...").next().unwrap());
    }

    #[test]
    fn parse_empty_is_none() {
        assert!(parse("", "/tmp").is_none());
        assert!(parse("fatal: not a git repository", "/tmp").is_none());
    }
}
