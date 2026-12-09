//! I 类：给别人的仓库提 issue。写之前先脱敏，命中就停。
//! 对外输出是 issue 版四行：STATUS / CLASS=issue / URL / NOTE。

use std::path::{Path, PathBuf};

use fancy_regex::Regex;

use crate::tool::{emit_issue, repo_slug, Tools};

pub struct Args {
    pub repo: String,
    pub title: String,
    pub body_file: Option<String>,
    pub body: Option<String>,
    pub labels: Vec<String>,
    pub dry_run: bool,
    pub force: bool,
    pub deny_list: Vec<String>,
    pub git: Option<String>,
    pub gh: Option<String>,
}

const RULES: &[(&str, &str)] = &[
    ("windows-abs-path", r"[A-Za-z]:\\"),
    ("windows-user-path", r"Users\\"),
    ("unc-path", r"\\\\[^\\\s]+\\"),
    ("github-token", r"gh[pous]_[A-Za-z0-9]{10,}"),
    ("github-pat", r"github_pat_[A-Za-z0-9_]{20,}"),
    ("email", r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}"),
    ("cn-mobile", r"(?<!\d)1[3-9]\d{9}(?!\d)"),
    ("private-key", r"BEGIN (RSA|OPENSSH|EC) PRIVATE KEY"),
];

pub fn sanitize(text: &str, deny_list: &[String]) -> Vec<String> {
    let mut hits = Vec::new();
    for (name, pat) in RULES {
        if let Ok(re) = Regex::new(pat) {
            if re.is_match(text).unwrap_or(false) {
                hits.push((*name).to_string());
            }
        }
    }
    // 本机用户名 / 机器名；两字符以内太容易误伤普通单词，跳过
    for var in ["USERNAME", "COMPUTERNAME"] {
        if let Ok(v) = std::env::var(var) {
            if v.chars().count() > 2 && text.to_lowercase().contains(&v.to_lowercase()) {
                hits.push(format!("env-{}", var.to_lowercase()));
            }
        }
    }
    for item in deny_list {
        if item.chars().count() > 1 && text.to_lowercase().contains(&item.to_lowercase()) {
            hits.push(format!("denylist:{item}"));
        }
    }
    hits.sort();
    hits.dedup();
    hits
}

pub fn run(a: Args) {
    let repo = PathBuf::from(&a.repo);
    let tools = Tools::new(a.git.as_deref(), a.gh.as_deref());

    let body = match (&a.body_file, &a.body) {
        (Some(f), _) => match std::fs::read_to_string(Path::new(f)) {
            Ok(t) => t,
            Err(_) => emit_issue("failed", "-", &format!("body file not found: {f}")),
        },
        (None, Some(b)) => b.clone(),
        (None, None) => emit_issue("blocked", "-", "no --body / --body-file given"),
    };
    if a.title.trim().is_empty() {
        emit_issue("blocked", "-", "title is empty");
    }
    if !repo.exists() {
        emit_issue("failed", "-", &format!("repo path not found: {}", a.repo));
    }

    let url = tools.git_in(&repo, &["remote", "get-url", "origin"]).trimmed();
    let slug = match repo_slug(&url) {
        Some(s) => s,
        None => emit_issue("failed", "-", "origin is not a github.com repository"),
    };

    // 标题和正文都过一遍：标题里塞路径一样会漏
    let haystack = format!("{}\n{}", a.title, body);
    let hits = sanitize(&haystack, &a.deny_list);
    if !hits.is_empty() && !a.force {
        println!("--- sanitize gate ---");
        for h in &hits {
            println!("  {h}");
        }
        emit_issue(
            "blocked",
            "-",
            &format!(
                "issue text contains {} sensitive pattern(s); rewrite them, or pass --force after a human review",
                hits.len()
            ),
        );
    }

    if a.dry_run {
        println!("--- dry run: title ---");
        println!("{}", a.title);
        println!("--- dry run: body ---");
        println!("{body}");
        emit_issue("dry-run", "-", "dry run: nothing posted");
    }

    // 正文走临时文件，避免引号 / 换行在命令行里被吃掉
    let tmp = std::env::temp_dir().join(format!("gh-issue-{}.md", std::process::id()));
    if std::fs::write(&tmp, &body).is_err() {
        emit_issue("failed", "-", "cannot write temp body file");
    }

    let tmp_s = tmp.to_string_lossy().to_string();
    let label_arg = a.labels.join(",");
    let mut cmd: Vec<&str> = vec![
        "issue", "create", "--repo", &slug, "--title", &a.title, "--body-file", &tmp_s,
    ];
    if !a.labels.is_empty() {
        cmd.push("--label");
        cmd.push(&label_arg);
    }

    let res = tools.gh_in(None, &cmd);
    let _ = std::fs::remove_file(&tmp);
    if res.ok() {
        let line = res.text.trim();
        let issue_url = line
            .lines()
            .find(|l| l.contains("github.com/"))
            .unwrap_or("")
            .trim()
            .to_string();
        emit_issue(
            "ok",
            if issue_url.is_empty() { line } else { &issue_url },
            "issue created",
        );
    }

    // gh 报错不代表没发出去：先按标题查重，再走 REST 兜底
    let search = tools.gh_in(
        None,
        &[
            "issue", "list", "--repo", &slug, "--state", "all", "--search",
            &format!("in:title \"{}\"", a.title), "--json", "number,title",
        ],
    );
    if let Some(items) = parse_array(&search.text) {
        for item in items {
            let t = item.get("title").and_then(|s| s.as_str()).unwrap_or("");
            if t == a.title {
                let n = item.get("number").and_then(|x| x.as_i64()).unwrap_or(0);
                emit_issue(
                    "ok",
                    &format!("https://github.com/{slug}/issues/{n}"),
                    "issue already exists (dedupe by title)",
                );
            }
        }
    }

    let fallback = tools.gh_in(
        None,
        &[
            "api",
            "--method",
            "POST",
            &format!("repos/{slug}/issues"),
            "-f",
            &format!("title={}", a.title),
            "-f",
            &format!("body={body}"),
        ],
    );
    if fallback.ok() {
        if let Some(v) = parse_object(&fallback.text) {
            if let Some(u) = v.get("html_url").and_then(|s| s.as_str()) {
                emit_issue("ok", u, "issue created via REST fallback");
            }
        }
        emit_issue("ok", "-", "issue created via REST fallback");
    }

    println!("{}", res.text.trim());
    println!("{}", fallback.text.trim());
    emit_issue("failed", "-", "gh issue create failed and the REST fallback also failed");
}

fn parse_array(text: &str) -> Option<Vec<serde_json::Value>> {
    let start = text.find('[')?;
    let end = text.rfind(']')?;
    serde_json::from_str::<serde_json::Value>(&text[start..=end])
        .ok()?
        .as_array()
        .cloned()
}

fn parse_object(text: &str) -> Option<serde_json::Value> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    serde_json::from_str(&text[start..=end]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_catches_paths_tokens_and_mobiles() {
        let phone = format!("138{}", "00138000");
        let hits = sanitize(
            &format!("repo at D:\\Work\\x and token ghp_abcdefghijklmnop and phone {phone}"),
            &[],
        );
        assert!(hits.contains(&"windows-abs-path".to_string()));
        assert!(hits.contains(&"github-token".to_string()));
        assert!(hits.contains(&"cn-mobile".to_string()));
    }

    #[test]
    fn sanitize_leaves_plain_issue_text_alone() {
        let hits = sanitize("Windows 11 crashes when the tray icon is right-clicked.", &[]);
        assert!(hits.is_empty(), "{hits:?}");
    }

    #[test]
    fn sanitize_honours_deny_list() {
        let hits = sanitize("please ask acme-internal about it", &["acme-internal".to_string()]);
        assert!(hits.iter().any(|h| h.starts_with("denylist:")));
    }
}
