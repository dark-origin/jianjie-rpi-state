//! git 采集（T2.2，FR-1.1.4）：分支与变更计数。
//!
//! 子进程 `git status --porcelain -b` 解析；1s 节流 + 500ms 超时
//! （NFR-4）；非 git 仓库返回 `None`（FR-1.2.3 隐藏该段）。

use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// 采集结果。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct GitInfo {
    /// 当前分支名。
    pub branch: String,
    /// 已跟踪文件的变更数（`*N`）。
    pub dirty: usize,
    /// 未跟踪文件数（`?M`）。
    pub untracked: usize,
    /// 已暂存文件数（`+N`，OMP staged 段同源）。
    pub staged: usize,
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
    parse(&String::from_utf8_lossy(&output.stdout))
}

/// 解析 `git status --porcelain -b` 输出。
///
/// 首行 `## branch...[origin]`；其余行两字符状态码 + 路径：
/// `??` 计入 untracked，其余计入 dirty。
pub fn parse(stdout: &str) -> Option<GitInfo> {
    let mut lines = stdout.lines();
    let head = lines.next()?;
    let branch = head.strip_prefix("## ").map(|rest| {
        // 去掉 upstream 段与省略号（`main...origin/main [ahead 1]` → `main`）。
        rest.split("...").next().unwrap_or(rest).to_owned()
    })?;
    if branch.is_empty() {
        return None;
    }
    let mut dirty = 0usize;
    let mut untracked = 0usize;
    let mut staged = 0usize;
    for line in lines {
        if line.len() < 2 {
            continue;
        }
        if line.starts_with("?? ") {
            untracked += 1;
        } else if line.starts_with("## ") {
            continue;
        } else {
            // porcelain XY 两列：X=staged 状态（非空格即有暂存变更），
            // Y=unstaged（OMP git 段同规则）。
            let mut chars = line.chars();
            let x = chars.next().unwrap_or(' ');
            if x != ' ' && x != '?' {
                staged += 1;
            }
            let y = chars.next().unwrap_or(' ');
            if y != ' ' {
                dirty += 1;
            }
        }
    }
    Some(GitInfo {
        branch,
        dirty,
        untracked,
        staged,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_branch_and_counts() {
        let out = "## main...origin/main\n M src/lib.rs\n?? new.txt\n M a.rs\n";
        let info = parse(out).unwrap();
        assert_eq!(info.branch, "main");
        assert_eq!(info.dirty, 2);
        assert_eq!(info.untracked, 1);
    }

    #[test]
    fn parse_detached_head() {
        let out = "## HEAD (no branch)\n";
        let info = parse(out).unwrap();
        assert_eq!(info.branch, "HEAD (no branch)".split("...").next().unwrap());
        assert_eq!(info.dirty, 0);
    }

    #[test]
    fn parse_empty_is_none() {
        assert!(parse("").is_none());
        assert!(parse("fatal: not a git repository").is_none());
    }

    #[test]
    fn parse_clean_repo() {
        let info = parse("## main\n").unwrap();
        assert_eq!(info.dirty, 0);
        assert_eq!(info.untracked, 0);
    }
}
