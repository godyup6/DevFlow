use crate::{Error, Result};
use devflow_host::git_command as command;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};
use uuid::Uuid;

fn output(result: Output) -> Result<Vec<u8>> {
    if !result.status.success() {
        let message = String::from_utf8_lossy(&result.stderr);
        return Err(Error::invalid(format!("Git 操作失败：{}", message.trim())));
    }
    Ok(result.stdout)
}

pub(super) fn text(data: Vec<u8>) -> Result<String> {
    let data = String::from_utf8(data).map_err(|_| Error::invalid("Git 路径需要使用 UTF-8"))?;
    Ok(data.trim_end_matches(['\r', '\n']).to_owned())
}

pub(super) fn bytes(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    output(command(root)?.args(args).output()?)
}

pub(super) fn git(root: &Path, args: &[&str]) -> Result<String> {
    text(bytes(root, args)?)
}

#[cfg(target_os = "macos")]
pub(super) fn share_checkout(repository: &Path, root: &Path) -> Option<u64> {
    use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};

    if repository.metadata().ok()?.dev() != root.metadata().ok()?.dev() {
        return None;
    }
    let files = bytes(root, &["ls-files", "-z"]).ok()?;
    let scratch = format!(".devflow-clone-{}", Uuid::new_v4());
    let mut total = 0;
    for name in files.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        let relative = Path::new(std::ffi::OsStr::from_bytes(name));
        if !relative
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            continue;
        }
        let target = root.join(relative);
        match devflow_host::share_checkout_file(
            &repository.join(relative),
            &target,
            &target.with_file_name(&scratch),
        ) {
            Ok(size) => total += size,
            Err(e) if e.kind() == std::io::ErrorKind::Unsupported => break,
            Err(_) => continue,
        }
    }
    (total > 0).then_some(total)
}

pub(super) fn check_root(root: &Path) -> Result<()> {
    let actual = git(root, &["rev-parse", "--show-toplevel"])?;
    if devflow_host::canonicalize(actual)? != root {
        return Err(Error::invalid("Git 工作区路径已更换，请核对工程绑定"));
    }
    Ok(())
}

pub(super) fn common(root: &Path) -> Result<PathBuf> {
    let path = git(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    Ok(devflow_host::canonicalize(path)?)
}

pub(super) fn resolve(root: &Path, branch: &str) -> Result<String> {
    let name = format!("refs/heads/{branch}");
    git(root, &["check-ref-format", &name])
        .and_then(|_| {
            git(
                root,
                &["rev-parse", "--verify", &format!("{name}^{{commit}}")],
            )
        })
        .map_err(|_| Error::invalid(format!("请先确认本地分支「{branch}」存在且已有初始提交")))
}

pub(super) fn stage_head(root: &Path, reference: &str) -> Result<Option<String>> {
    check_root(root)?;
    if reference
        .strip_prefix("refs/devflow/integrations/")
        .and_then(|id| Uuid::parse_str(id).ok())
        .is_none()
    {
        return Err(Error::Stale);
    }
    let result = command(root)?
        .args(["rev-parse", "--verify", "--quiet", reference])
        .output()?;
    if result.status.code() == Some(1) {
        return Ok(None);
    }
    text(output(result)?).map(Some)
}

// Replay an accepted subtree only inside a freshly detached worktree. Leave
// Git's unmerged index intact so capture cannot publish unresolved conflicts.
pub(super) fn apply_incoming(root: &Path, base: &str, tip: &str) -> Result<Vec<String>> {
    let tree = git(root, &["rev-parse", &format!("{tip}^{{tree}}")])?;
    let delta = snapshot(root, base, &tree, "DevFlow · 子工作流增量")?;
    if delta == base {
        return Ok(vec![]);
    }
    let result = command(root)?
        .args(["cherry-pick", "--no-commit", &delta])
        .output()?;
    if result.status.success() {
        return Ok(vec![]);
    }
    let paths = git(
        root,
        &["diff", "--name-only", "--diff-filter=U", "-z", "--"],
    )?;
    if paths.is_empty() {
        output(result)?;
    }
    Ok(paths.split_terminator('\0').map(str::to_owned).collect())
}

pub(super) fn head(root: &Path, branch: &str) -> Result<String> {
    check_root(root)?;
    if git(root, &["symbolic-ref", "-q", "HEAD"]).ok().as_deref()
        != Some(&format!("refs/heads/{branch}"))
    {
        return Err(Error::invalid(format!(
            "请在 {} 切换至目标分支「{branch}」",
            root.display()
        )));
    }
    let dir = PathBuf::from(git(root, &["rev-parse", "--absolute-git-dir"])?);
    if [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-apply",
        "rebase-merge",
        "sequencer",
        "index.lock",
    ]
    .iter()
    .any(|name| dir.join(name).exists())
        || !bytes(
            root,
            &[
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=all",
                "--ignore-submodules=none",
            ],
        )?
        .is_empty()
    {
        return Err(Error::invalid(format!(
            "{} 有本地修改或进行中的 Git 操作，请处理后再试",
            root.display()
        )));
    }
    resolve(root, branch)
}

pub(super) fn ancestor(repo: &Path, old: &str, new: &str) -> Result<()> {
    if old != new
        && !command(repo)?
            .args(["merge-base", "--is-ancestor", old, new])
            .status()?
            .success()
    {
        return Err(Error::invalid(
            "分支历史已变化，无法确认原提交，请先核对基线",
        ));
    }
    Ok(())
}

// Read the working tree into a disposable index. Neither the user's staged
// changes nor the Agent's index are altered, even on a failed submission.
pub(super) fn tree(root: &Path) -> Result<String> {
    let index = std::env::temp_dir().join(format!("devflow-{}.index", Uuid::new_v4()));
    let run = |args: &[&str]| -> Result<String> {
        text(output(
            command(root)?
                .env("GIT_INDEX_FILE", &index)
                .args(args)
                .output()?,
        )?)
    };
    let result = (|| {
        if !bytes(root, &["ls-files", "-u", "-z"])?.is_empty() {
            return Err(Error::invalid("隔离目录中存在未解决的合并冲突"));
        }
        // Include tracked files force-added despite ignore rules.
        let staged = git(root, &["write-tree"])?;
        run(&["read-tree", &staged])?;
        run(&["add", "-A", "--", "."])?;
        run(&["write-tree"])
    })();
    let _ = fs::remove_file(index);
    result
}

// Compare against a fresh index so skip-worktree flags and ignore rules
// cannot conceal local files. No untracked content is added to the repository.
pub(super) fn matches_snapshot(root: &Path, commit: &str) -> Result<bool> {
    let index = std::env::temp_dir().join(format!("devflow-{}.index", Uuid::new_v4()));
    let run = |args: &[&str]| -> Result<Vec<u8>> {
        output(
            command(root)?
                .env("GIT_INDEX_FILE", &index)
                .args(args)
                .output()?,
        )
    };
    let result = (|| {
        run(&["read-tree", commit])?;
        Ok(run(&["ls-files", "--others", "-z"])?.is_empty()
            && run(&[
                "diff",
                "--name-only",
                "--no-ext-diff",
                "--no-textconv",
                "--ignore-submodules=none",
                "-z",
                "--",
            ])?
            .is_empty())
    })();
    let _ = fs::remove_file(index);
    result
}

pub(super) fn snapshot(repo: &Path, parent: &str, tree: &str, message: &str) -> Result<String> {
    if git(repo, &["rev-parse", &format!("{parent}^{{tree}}")])? == tree {
        return Ok(parent.to_owned());
    }
    text(output(
        command(repo)?
            .env("GIT_AUTHOR_NAME", "DevFlow")
            .env("GIT_AUTHOR_EMAIL", "devflow@localhost")
            .env("GIT_COMMITTER_NAME", "DevFlow")
            .env("GIT_COMMITTER_EMAIL", "devflow@localhost")
            .args(["commit-tree", tree, "-p", parent, "-m", message])
            .output()?,
    )?)
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Delivery {
    commit_message: String,
    author: String,
    committer: String,
}

// Let Git resolve repository, worktree and conditional settings. The process
// launching DevFlow may itself be running inside an unrelated Git operation.
fn identity(repo: &Path, role: &str, commit: &mut Command) -> Result<String> {
    let name = format!("GIT_{role}_NAME");
    let email = format!("GIT_{role}_EMAIL");
    let date = format!("GIT_{role}_DATE");
    let result = command(repo)?
        .env_remove(&name)
        .env_remove(&email)
        .env_remove(&date)
        .env_remove("EMAIL")
        .args([
            "-c",
            "user.useConfigOnly=true",
            "var",
            &format!("GIT_{role}_IDENT"),
        ])
        .output()?;
    let invalid = || {
        Error::invalid(format!(
            "{} 缺少有效的 Git 身份，请在该仓库配置 git config user.name 和 git config user.email 后重新验收",
            repo.display()
        ))
    };
    if !result.status.success() {
        return Err(invalid());
    }
    let raw = text(result.stdout)?;
    let (person, address) = raw.rsplit_once(" <").ok_or_else(invalid)?;
    let (address, _) = address.split_once('>').ok_or_else(invalid)?;
    if person.trim().is_empty() || address.trim().is_empty() {
        return Err(invalid());
    }
    commit
        .env(name, person)
        .env(email, address)
        .env_remove(date);
    Ok(format!("{person} <{address}>"))
}

pub(super) fn deliver(
    repo: &Path,
    parent: &str,
    tree: &str,
    message: &str,
    checked: Option<&str>,
) -> Result<(String, Option<Delivery>)> {
    if git(repo, &["rev-parse", &format!("{parent}^{{tree}}")])? == tree {
        return Ok((parent.into(), None));
    }
    let mut cmd = command(repo)?;
    let delivery = Delivery {
        commit_message: message.into(),
        author: identity(repo, "AUTHOR", &mut cmd)?,
        committer: identity(repo, "COMMITTER", &mut cmd)?,
    };
    // Reuse the exact independently tested commit, including its timestamps.
    // Older trials may still refer to an internal snapshot or bot commit.
    if let Some(id) = checked {
        let metadata = git(
            repo,
            &[
                "log",
                "-1",
                "--format=%an <%ae>%x00%cn <%ce>%x00%B",
                id,
                "--",
            ],
        )?;
        if metadata == format!("{}\0{}\0{message}", delivery.author, delivery.committer) {
            return Ok((id.into(), Some(delivery)));
        }
    }
    let id = text(output(
        cmd.args(["commit-tree", tree, "-p", parent, "-m", message])
            .output()?,
    )?)?;
    Ok((id, Some(delivery)))
}

// Use explicit three-way bases. A reverse transition merges the old tree
// with the current tip using the node's own result as the common ancestor.
pub(super) fn merge(repo: &Path, tip: &str, base: &str, change: &str) -> Result<String> {
    if tip == base {
        return git(repo, &["rev-parse", &format!("{change}^{{tree}}")]);
    }
    let result = command(repo)?
        .args([
            "merge-tree",
            "--write-tree",
            "--name-only",
            &format!("--merge-base={base}"),
            tip,
            change,
        ])
        .output()?;
    if result.status.code() == Some(1) {
        let message = String::from_utf8_lossy(&result.stdout)
            .lines()
            .skip(1)
            .take(12)
            .collect::<Vec<_>>()
            .join("\n");
        return Err(Error::invalid(format!(
            "试集成出现冲突，请在隔离目录中适配后重新提交\n{message}"
        )));
    }
    let tree = text(output(result)?)?;
    Ok(tree.lines().next().ok_or(Error::Stale)?.to_owned())
}
