//! B 类：增量同步。四道门禁的顺序不能改：
//! 身份 → 脱敏 → 痕迹 → 远端比对，然后 add / commit / push / 校验。

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::gates;
use crate::tool::{repo_slug, Finish, Out, Tools};

pub struct Args {
    pub repo: String,
    pub message: Option<String>,
    pub message_file: Option<String>,
    pub skip_gates: bool,
    pub allow_fetch_sync: bool,
    pub no_fetch: bool,
    pub dry_run: bool,
    pub wait_ci: bool,
    pub ci_timeout_sec: u64,
    pub remote: String,
    pub branch: String,
    pub git: Option<String>,
    pub gh: Option<String>,
}

pub fn run(a: Args) {
    let repo = PathBuf::from(&a.repo);
    let tools = Tools::new(a.git.as_deref(), a.gh.as_deref());

    if !repo.exists() {
        Finish::failed("sync", &format!("repo path not found: {}", a.repo)).emit();
    }
    let git = |args: &[&str]| tools.git_in(&repo, args);

    if !git(&["rev-parse", "--git-dir"]).ok() {
        Finish::failed("sync", &format!("not a git repository: {}", a.repo)).emit();
    }

    let branch = if a.branch.is_empty() {
        git(&["rev-parse", "--abbrev-ref", "HEAD"]).trimmed()
    } else {
        a.branch.clone()
    };
    let mut sha = if git(&["rev-parse", "--verify", "--quiet", "HEAD"]).ok() {
        git(&["rev-parse", "--short", "HEAD"]).trimmed()
    } else {
        "-".to_string()
    };

    // 半途状态：并发或上次没收拾干净
    let git_dir = git(&["rev-parse", "--git-dir"]).trimmed();
    let git_dir = if git_dir.is_empty() {
        repo.join(".git")
    } else {
        repo.join(&git_dir)
    };
    for marker in ["rebase-merge", "rebase-apply", "MERGE_HEAD", "index.lock"] {
        if git_dir.join(marker).exists() {
            Finish::blocked(
                "sync",
                &sha,
                "n/a",
                &format!("git operation in progress ({marker}); finish or abort it first"),
            )
            .emit();
        }
    }

    // 门禁 1：提交身份
    let user_name = git(&["config", "--local", "user.name"]).trimmed();
    let user_mail = git(&["config", "--local", "user.email"]).trimmed();
    if user_name.is_empty() || user_mail.is_empty() {
        Finish::blocked(
            "sync",
            &sha,
            "n/a",
            "repo-local user.name/user.email is empty; set them before committing",
        )
        .emit();
    }

    // 门禁 2、3：脱敏 + 痕迹
    if !a.skip_gates {
        let files: Vec<String> = git(&[
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .lines();

        let hits = gates::desensitize(&repo, &files, true);
        if !hits.is_empty() {
            println!("--- desensitize gate ---");
            for h in &hits {
                println!("  {h}");
            }
            Finish::blocked(
                "sync",
                &sha,
                "n/a",
                &format!(
                    "desensitize gate hit {} item(s); fix them, or rerun with --skip-gates after a human review",
                    hits.len()
                ),
            )
            .emit();
        }

        let (count, report) = gates::trace_report(&repo, &files, false);
        if count > 0 {
            println!("--- trace gate (candidates only, judge each one) ---");
            println!("{report}");
            Finish::blocked(
                "sync",
                &sha,
                "n/a",
                "trace scan found candidates; judge them by hand (the scanner never edits)",
            )
            .emit();
        }
    }

    // 门禁 4：先 fetch，再和远端比
    let mut remote_state = "n/a";
    let mut ahead = 0;
    let mut behind = 0;
    if !a.no_fetch {
        let _ = git(&["fetch", &a.remote, &branch]);
        let rf = format!("{}/{}", a.remote, branch);
        if git(&["rev-parse", "--verify", "--quiet", &rf]).ok() {
            let counts = git(&[
                "rev-list",
                "--left-right",
                "--count",
                &format!("HEAD...{rf}"),
            ])
            .trimmed();
            let parts: Vec<&str> = counts.split_whitespace().collect();
            if parts.len() >= 2 {
                ahead = parts[0].parse().unwrap_or(0);
                behind = parts[1].parse().unwrap_or(0);
            }
            remote_state = if behind > 0 && ahead > 0 {
                "diverged"
            } else if behind > 0 {
                "behind"
            } else if ahead > 0 {
                "ahead"
            } else {
                "in-sync"
            };

            if remote_state == "behind" {
                if a.allow_fetch_sync {
                    if !git(&["merge", "--ff-only", &rf]).ok() {
                        Finish::blocked(
                            "sync",
                            &sha,
                            "behind",
                            "fast-forward failed; sync by hand (section B.2 of SKILL.md)",
                        )
                        .emit();
                    }
                    sha = git(&["rev-parse", "--short", "HEAD"]).trimmed();
                    remote_state = "in-sync";
                    behind = 0;
                } else {
                    Finish::blocked(
                        "sync",
                        &sha,
                        "behind",
                        &format!("remote is {behind} commit(s) ahead; rerun with --allow-fetch-sync or sync by hand"),
                    )
                    .emit();
                }
            }
            if remote_state == "diverged" {
                Finish::blocked(
                    "sync",
                    &sha,
                    "diverged",
                    &format!("diverged: local {ahead} / remote {behind}; a human must choose the merge before any push"),
                )
                .emit();
            }
        }
    }

    let pending = git(&["status", "--porcelain"]);
    let has_pending = !pending.text.trim().is_empty();

    if a.dry_run {
        println!("--- dry run ---");
        if has_pending {
            print!("{}", pending.text);
        } else {
            println!("  (no local change)");
        }
        let note = if !has_pending && remote_state == "in-sync" {
            "dry run: already in sync"
        } else if has_pending {
            "dry run: local changes detected, no commit and no push performed"
        } else {
            "dry run: nothing would be committed"
        };
        Finish::ok("sync", &sha, remote_state, note).emit();
    }

    if !git(&["add", "-A"]).ok() {
        Finish::failed("sync", "git add failed").emit();
    }
    let staged = git(&["diff", "--cached", "--name-only"]);
    let has_staged = !staged.text.trim().is_empty();

    if has_staged {
        let commit: Out = match (&a.message_file, &a.message) {
            (Some(f), _) => {
                if !PathBuf::from(f).exists() {
                    Finish::failed("sync", &format!("message file not found: {f}")).emit();
                }
                git(&["commit", "-q", "-F", f])
            }
            (None, Some(m)) => git(&["commit", "-q", "-m", m]),
            (None, None) => {
                Finish::blocked(
                    "sync",
                    &sha,
                    remote_state,
                    "changes are staged but no --message / --message-file was given; refusing to invent a commit message",
                )
                .emit();
            }
        };
        if !commit.ok() {
            Finish::failed("sync", &format!("git commit failed: {}", commit.trimmed())).emit();
        }
        sha = git(&["rev-parse", "--short", "HEAD"]).trimmed();
    }

    if !has_staged && remote_state == "in-sync" {
        // 幂等：没有改动、远端也一致，不伪造提交
        Finish::new(
            "nothing-to-push",
            "sync",
            &sha,
            "in-sync",
            "working tree clean and remote already matches HEAD",
        )
        .emit();
    }

    // push：本机网络偶发 reset，重试一次
    let mut pushed = false;
    for attempt in 1..=2 {
        let out = git(&["push", &a.remote, &branch]);
        if !out.text.trim().is_empty() {
            print!("{}", out.text);
        }
        if out.ok() {
            pushed = true;
            break;
        }
        if attempt < 2 {
            println!("push failed, retrying once (network reset is common on this host)");
            std::thread::sleep(Duration::from_secs(3));
        }
    }
    if !pushed {
        Finish::failed("sync", "git push failed after 2 attempts").emit();
    }

    // 校验：别只信「命令没报错」
    let local_full = git(&["rev-parse", "HEAD"]).trimmed();
    let remote_line = git(&["ls-remote", "--heads", &a.remote, &branch]).trimmed();
    let remote_full = remote_line
        .split_whitespace()
        .next()
        .filter(|s| s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit()))
        .unwrap_or("")
        .to_string();
    if remote_full != local_full {
        Finish::failed(
            "sync",
            &format!("push reported success but remote head ({remote_full}) != local head ({local_full})"),
        )
        .emit();
    }

    let mut note = "pushed and verified against ls-remote".to_string();

    if a.wait_ci {
        let url = git(&["remote", "get-url", &a.remote]).trimmed();
        match repo_slug(&url) {
            None => note = format!("{note}; CI=unknown (no github.com remote)"),
            Some(slug) => {
                let deadline = Instant::now() + Duration::from_secs(a.ci_timeout_sec);
                let mut ci = "pending".to_string();
                while Instant::now() < deadline {
                    let raw = tools.gh_in(
                        None,
                        &[
                            "run", "list", "--repo", &slug, "--limit", "3", "--json",
                            "headSha,status,conclusion",
                        ],
                    );
                    // 只认本次提交的运行：刚推上去时「最新一次」往往还是上一笔
                    if let Some(state) = ci_state_of(&raw.text, &local_full) {
                        ci = state;
                        break;
                    }
                    std::thread::sleep(Duration::from_secs(10));
                }
                if ci == "pending" {
                    ci = "pending (timeout waiting for a run of this commit)".to_string();
                }
                note = format!("{note}; CI={ci}");
            }
        }
    }

    Finish::ok("sync", &sha, "in-sync", &note).emit();
}

fn ci_state_of(text: &str, head: &str) -> Option<String> {
    let start = text.find('[')?;
    let end = text.rfind(']')?;
    let v: serde_json::Value = serde_json::from_str(&text[start..=end]).ok()?;
    for run in v.as_array()? {
        let sha = run.get("headSha").and_then(|s| s.as_str()).unwrap_or("");
        if sha == head {
            let conclusion = run.get("conclusion").and_then(|s| s.as_str()).unwrap_or("");
            if !conclusion.is_empty() && conclusion != "null" {
                return Some(conclusion.to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ci_state_only_matches_own_commit() {
        let raw = r#"[
            {"headSha":"aaaa","status":"completed","conclusion":"success"},
            {"headSha":"bbbb","status":"in_progress","conclusion":null}
        ]"#;
        assert_eq!(ci_state_of(raw, "aaaa").as_deref(), Some("success"));
        assert_eq!(ci_state_of(raw, "bbbb"), None);
        assert_eq!(ci_state_of(raw, "cccc"), None);
        assert_eq!(ci_state_of("not json", "aaaa"), None);
    }
}
