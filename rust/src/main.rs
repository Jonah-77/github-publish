//! ghpub —— github-publish 的 Rust 版。四个子命令对应原来的四份脚本。

mod check;
mod gates;
mod issue;
mod publish;
mod tool;

use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use tool::Tools;

#[derive(Parser)]
#[command(name = "ghpub", version, about = "GitHub 推送通道：核查 / 同步 / 提 issue / 痕迹扫描")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// R 类：只读核查，不改任何状态
    Check {
        #[arg(long)]
        repo: String,
        #[arg(long, default_value = "origin")]
        remote: String,
        #[arg(long, default_value = "")]
        branch: String,
        #[arg(long)]
        git: Option<String>,
        #[arg(long)]
        gh: Option<String>,
    },
    /// B 类：增量同步（四道门禁 + 提交 + 推送 + 校验）
    Publish {
        #[arg(long)]
        repo: String,
        #[arg(long)]
        message: Option<String>,
        #[arg(long)]
        message_file: Option<String>,
        #[arg(long)]
        skip_gates: bool,
        #[arg(long)]
        allow_fetch_sync: bool,
        #[arg(long)]
        no_fetch: bool,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        wait_ci: bool,
        #[arg(long, default_value_t = 120)]
        ci_timeout: u64,
        #[arg(long, default_value = "origin")]
        remote: String,
        #[arg(long, default_value = "")]
        branch: String,
        #[arg(long)]
        git: Option<String>,
        #[arg(long)]
        gh: Option<String>,
    },
    /// 痕迹扫描：只列候选，不改文件
    ScanTraces {
        #[arg(default_value = ".")]
        repo: String,
        #[arg(long)]
        quiet: bool,
        #[arg(long)]
        git: Option<String>,
    },
    /// I 类：给别人的仓库提 issue（脱敏后才发）
    Issue {
        #[arg(long)]
        repo: String,
        #[arg(long)]
        title: String,
        #[arg(long)]
        body: Option<String>,
        #[arg(long)]
        body_file: Option<String>,
        #[arg(long = "label")]
        labels: Vec<String>,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        force: bool,
        #[arg(long = "deny-list")]
        deny_list: Vec<String>,
        #[arg(long)]
        git: Option<String>,
        #[arg(long)]
        gh: Option<String>,
    },
}

fn main() {
    match Cli::parse().cmd {
        Cmd::Check {
            repo,
            remote,
            branch,
            git,
            gh,
        } => check::run(check::Args {
            repo,
            remote,
            branch,
            git,
            gh,
        }),
        Cmd::Publish {
            repo,
            message,
            message_file,
            skip_gates,
            allow_fetch_sync,
            no_fetch,
            dry_run,
            wait_ci,
            ci_timeout,
            remote,
            branch,
            git,
            gh,
        } => publish::run(publish::Args {
            repo,
            message,
            message_file,
            skip_gates,
            allow_fetch_sync,
            no_fetch,
            dry_run,
            wait_ci,
            ci_timeout_sec: ci_timeout,
            remote,
            branch,
            git,
            gh,
        }),
        Cmd::ScanTraces { repo, quiet, git } => {
            let root = PathBuf::from(&repo);
            if !root.exists() {
                eprintln!("repo path not found: {repo}");
                std::process::exit(1);
            }
            let tools = Tools::new(git.as_deref(), None);
            let files = list_files(&root, &tools);
            let (count, report) = gates::trace_report(&root, &files, quiet);
            println!("{report}");
            std::process::exit(if count == 0 { 0 } else { 2 });
        }
        Cmd::Issue {
            repo,
            title,
            body,
            body_file,
            labels,
            dry_run,
            force,
            deny_list,
            git,
            gh,
        } => issue::run(issue::Args {
            repo,
            title,
            body,
            body_file,
            labels,
            dry_run,
            force,
            deny_list,
            git,
            gh,
        }),
    }
}

/// 在 git 仓库里只扫被跟踪的文件；不是 git 仓库才退回递归。
fn list_files(root: &Path, tools: &Tools) -> Vec<String> {
    let out = tools.git_in(root, &["ls-files"]);
    if out.ok() {
        return out.lines();
    }
    let mut acc = Vec::new();
    walk(root, root, &mut acc);
    acc
}

fn walk(root: &Path, dir: &Path, acc: &mut Vec<String>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name == ".git" || name == "target" || name == "node_modules" {
            continue;
        }
        if path.is_dir() {
            walk(root, &path, acc);
        } else if let Ok(rel) = path.strip_prefix(root) {
            acc.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}
