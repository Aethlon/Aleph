use crate::git::GitStatus;

pub fn fast_status(dir: &str) -> Option<GitStatus> {
    use git2::{Repository, StatusOptions, StatusShow};

    let repo = Repository::discover(dir).ok()?;

    let mut s = GitStatus::default();

    if let Ok(head) = repo.head() {
        if head.is_branch() {
            s.branch = head.shorthand().map(|b| b.to_string());
        } else {
            s.branch = Some("HEAD".to_string());
        }
        if let Some(target) = head.target() {
            s.head = Some(format!("{}", target).chars().take(7).collect());
        }
    }

    if let Ok(local_oid) = repo.refname_to_id("HEAD") {
        if let Ok(branch_ref) = repo.head() {
            if let Some(local_name) = branch_ref.shorthand() {
                let upstream_name = format!("{}@{{u}}", local_name);
                if let Ok(upstream_oid) = repo.refname_to_id(&upstream_name).or_else(|_| {
                    repo.find_branch(local_name, git2::BranchType::Local)
                        .and_then(|b| b.upstream())
                        .and_then(|u| u.into_reference().resolve())
                        .and_then(|r| {
                            r.target()
                                .ok_or_else(|| git2::Error::from_str("no upstream target"))
                        })
                }) {
                    if let Ok((ahead, behind)) = repo.graph_ahead_behind(local_oid, upstream_oid) {
                        s.ahead = ahead as i32;
                        s.behind = behind as i32;
                    }
                }
            }
        }
    }

    let mut opts = StatusOptions::new();
    opts.show(StatusShow::IndexAndWorkdir)
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .renames_head_to_index(false)
        .renames_index_to_workdir(false);

    let statuses = repo.statuses(Some(&mut opts)).ok()?;

    for entry in statuses.iter() {
        let st = entry.status();

        if st.is_conflicted() {
            s.changed += 1;
            s.conflicted += 1;
            continue;
        }

        let mut counted = false;

        let staged_bits = git2::Status::INDEX_NEW
            | git2::Status::INDEX_MODIFIED
            | git2::Status::INDEX_DELETED
            | git2::Status::INDEX_RENAMED
            | git2::Status::INDEX_TYPECHANGE;
        if st.intersects(staged_bits) {
            s.staged += 1;
            counted = true;
        }

        let modified_bits = git2::Status::WT_MODIFIED
            | git2::Status::WT_DELETED
            | git2::Status::WT_RENAMED
            | git2::Status::WT_TYPECHANGE;
        if st.intersects(modified_bits) {
            s.modified += 1;
            counted = true;
        }

        if st.is_wt_new() {
            s.untracked += 1;
            counted = true;
        }

        if counted {
            s.changed += 1;
        }
    }

    Some(s)
}

pub fn fast_is_repo(dir: &str) -> bool {
    git2::Repository::discover(dir).is_ok()
}
