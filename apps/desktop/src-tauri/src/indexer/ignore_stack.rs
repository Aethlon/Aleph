use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use ignore::Match;
use parking_lot::Mutex;

use super::watcher::is_ignored_path_hardcoded;

/// Directory names that are unconditionally excluded from scanning and
/// watching, regardless of .gitignore contents. Build artifacts and VC
/// metadata can otherwise add millions of files to the index.
const UNCONDITIONAL_IGNORED_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    ".git",
    ".hg",
    ".svn",
    "vendor",
    "third_party",
    "thirdparty",
];

/// Case-insensitive check for artifact/VC directories, applied on every path
/// component so a .gitignore negation can never re-admit them.
pub fn is_unconditionally_ignored(path: &Path) -> bool {
    for component in path.components() {
        if let std::path::Component::Normal(name) = component {
            if let Some(name_str) = name.to_str() {
                let name_lower = name_str.to_lowercase();
                if UNCONDITIONAL_IGNORED_DIRS.contains(&name_lower.as_str()) {
                    return true;
                }
            }
        }
    }
    false
}

pub struct IgnoreStack {
    dirs: Vec<(PathBuf, Gitignore)>,
    exclude: Option<Gitignore>,
    global: Option<Gitignore>,
    haru_global: Option<Gitignore>,
}

impl IgnoreStack {
    pub fn for_root(root: &Path) -> Result<Arc<IgnoreStack>, String> {
        let home_ignore = haru_home_ignore_path();
        Self::for_root_with_global(root, home_ignore.as_deref())
    }

    fn for_root_with_global(
        root: &Path,
        home_ignore: Option<&Path>,
    ) -> Result<Arc<IgnoreStack>, String> {
        let root = crate::shell::strip_unc_prefix(root.to_path_buf());
        if !root.is_dir() {
            return Err(format!(
                "IgnoreStack root is not a directory: {}",
                root.display()
            ));
        }

        let mut dirs: Vec<(PathBuf, Gitignore)> = Vec::new();

        let haru_gi = root.join(".haru").join("index.ignore");
        if haru_gi.is_file() {
            dirs.push((root.clone(), build_haru_ignore(&root, &haru_gi)));
        }

        let root_gi = root.join(".gitignore");
        if root_gi.is_file() {
            dirs.push((root.clone(), build_gitignore(&root, &root_gi)));
        }

        let mut has_git = false;
        let mut ancestors: Vec<PathBuf> = Vec::new();
        if root.join(".git").exists() {
            has_git = true;
            ancestors.push(root.clone());
        } else {
            let mut cur = root.parent();
            while let Some(dir) = cur {
                if dir.join(".git").exists() {
                    has_git = true;
                    ancestors.push(dir.to_path_buf());
                    break;
                }
                ancestors.push(dir.to_path_buf());
                match dir.parent() {
                    Some(parent) => cur = Some(parent),
                    None => break,
                }
            }
        }

        let repo_root = if has_git {
            ancestors.last().cloned()
        } else {
            None
        };

        ancestors.reverse();
        for dir in &ancestors {
            if dir == &root {
                continue;
            }
            let gi = dir.join(".gitignore");
            if gi.is_file() {
                dirs.push((dir.clone(), build_gitignore(dir, &gi)));
            }
        }

        let exclude = repo_root.as_ref().and_then(|repo_root| {
            let ex = repo_root.join(".git").join("info").join("exclude");
            if ex.is_file() {
                Some(build_gitignore(repo_root, &ex))
            } else {
                None
            }
        });

        let global = if has_git {
            let mut builder = GitignoreBuilder::new(&root);
            let _ = builder.case_insensitive(true);
            let (gi, _err) = builder.build_global();
            if gi.is_empty() {
                None
            } else {
                Some(gi)
            }
        } else {
            None
        };

        let haru_global = home_ignore.map(|file| build_haru_ignore(&root, file));

        collect_nested_gitignores(&root, &mut dirs);

        dirs.sort_by(|a, b| b.0.components().count().cmp(&a.0.components().count()));

        Ok(Arc::new(IgnoreStack {
            dirs,
            exclude,
            global,
            haru_global,
        }))
    }

    pub fn is_ignored(&self, path: &Path) -> bool {
        self.is_ignored_typed(path, path.is_dir())
    }

    pub fn is_ignored_typed(&self, path: &Path, is_dir: bool) -> bool {
        let path = crate::shell::strip_unc_prefix(path.to_path_buf());
        if is_unconditionally_ignored(&path) {
            return true;
        }
        if self.git_ignored(&path, is_dir) {
            return true;
        }
        is_ignored_path_hardcoded(&path)
    }

    fn git_ignored(&self, path: &Path, is_dir: bool) -> bool {
        for (base, gi) in self.dirs.iter() {
            if !path.starts_with(base) {
                continue;
            }
            match gi.matched_path_or_any_parents(path, is_dir) {
                Match::Ignore(_) => return true,
                Match::Whitelist(_) => return false,
                Match::None => {}
            }
        }
        if let Some(exclude) = &self.exclude {
            match exclude.matched_path_or_any_parents(path, is_dir) {
                Match::Ignore(_) => return true,
                Match::Whitelist(_) => return false,
                Match::None => {}
            }
        }
        if let Some(haru_global) = &self.haru_global {
            if haru_global
                .matched_path_or_any_parents(path, is_dir)
                .is_ignore()
            {
                return true;
            }
        }
        if let Some(global) = &self.global {
            if global.matched_path_or_any_parents(path, is_dir).is_ignore() {
                return true;
            }
        }
        false
    }
}

fn build_haru_ignore(base: &Path, file: &Path) -> Gitignore {
    let mut builder = GitignoreBuilder::new(base);
    let _ = builder.case_insensitive(true);
    let Ok(content) = std::fs::read_to_string(file) else {
        return Gitignore::empty();
    };
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let _ = builder.add_line(None, line);
    }
    builder.build().unwrap_or_else(|_| Gitignore::empty())
}

fn haru_home_ignore_path() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    let path = PathBuf::from(home).join(".haru").join("index.ignore");
    path.is_file().then_some(path)
}

fn build_gitignore(base: &Path, file: &Path) -> Gitignore {
    let mut builder = GitignoreBuilder::new(base);
    let _ = builder.case_insensitive(true);
    let _ = builder.add(file);
    builder.build().unwrap_or_else(|_| Gitignore::empty())
}

fn collect_nested_gitignores(dir: &Path, out: &mut Vec<(PathBuf, Gitignore)>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_dir() {
            continue;
        }
        let path = entry.path();
        if is_unconditionally_ignored(&path) || is_ignored_path_hardcoded(&path) {
            continue;
        }
        let gi = path.join(".gitignore");
        if gi.is_file() {
            out.push((path.clone(), build_gitignore(&path, &gi)));
        }
        collect_nested_gitignores(&path, out);
    }
}

static CACHE: OnceLock<Mutex<HashMap<String, Arc<IgnoreStack>>>> = OnceLock::new();

pub fn get_ignore_stack(root: &str) -> Arc<IgnoreStack> {
    let key = normalize_root_key(root);
    let map = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock();
    if let Some(stack) = guard.get(&key) {
        return stack.clone();
    }
    let stack = match IgnoreStack::for_root(Path::new(&key)) {
        Ok(stack) => stack,
        Err(_) => Arc::new(IgnoreStack {
            dirs: Vec::new(),
            exclude: None,
            global: None,
            haru_global: None,
        }),
    };
    guard.insert(key, stack.clone());
    stack
}

pub fn invalidate(root: &str) {
    let key = normalize_root_key(root);
    if let Some(map) = CACHE.get() {
        map.lock().remove(&key);
    }
}

fn normalize_root_key(root: &str) -> String {
    let s = crate::shell::strip_unc_prefix(PathBuf::from(root))
        .to_string_lossy()
        .into_owned();
    if s.ends_with(':') {
        return s;
    }
    s.trim_end_matches(['/', '\\']).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_root(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("haru_ignore_stack_{}_{}", std::process::id(), name));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn root_gitignore_and_negation() {
        let root = temp_root("root_gitignore_and_negation");
        fs::write(root.join(".gitignore"), "out/\n!out/keep.txt\n*.log\n").unwrap();
        fs::create_dir_all(root.join("out")).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("out/keep.txt"), "x").unwrap();
        fs::write(root.join("out/drop.txt"), "x").unwrap();
        fs::write(root.join("src/main.rs"), "x").unwrap();
        fs::write(root.join("debug.log"), "x").unwrap();
        fs::write(root.join("src/trace.log"), "x").unwrap();

        let stack = IgnoreStack::for_root(&root).unwrap();
        assert!(!stack.is_ignored(&root.join("src/main.rs")));
        assert!(stack.is_ignored(&root.join("out")));
        assert!(stack.is_ignored(&root.join("out/drop.txt")));
        assert!(!stack.is_ignored(&root.join("out/keep.txt")));
        assert!(stack.is_ignored(&root.join("debug.log")));
        assert!(stack.is_ignored(&root.join("src/trace.log")));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn nested_gitignore_overrides_root() {
        let root = temp_root("nested_gitignore_overrides_root");
        fs::write(root.join(".gitignore"), "*.tmp\n").unwrap();
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("sub/.gitignore"), "!keep.tmp\n").unwrap();
        fs::write(root.join("sub/keep.tmp"), "x").unwrap();
        fs::write(root.join("sub/drop.tmp"), "x").unwrap();

        let stack = IgnoreStack::for_root(&root).unwrap();
        assert!(stack.is_ignored(&root.join("sub/drop.tmp")));
        assert!(!stack.is_ignored(&root.join("sub/keep.tmp")));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn hardcoded_list_still_applies() {
        let root = temp_root("hardcoded_list_still_applies");
        fs::write(root.join(".gitignore"), "!node_modules\n").unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::write(root.join("node_modules/pkg/index.js"), "x").unwrap();

        let stack = IgnoreStack::for_root(&root).unwrap();
        assert!(stack.is_ignored(&root.join("node_modules")));
        assert!(stack.is_ignored(&root.join("node_modules/pkg/index.js")));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cache_and_invalidate() {
        let root = temp_root("cache_and_invalidate");
        fs::write(root.join(".gitignore"), "first.txt\n").unwrap();
        fs::write(root.join("first.txt"), "x").unwrap();
        fs::write(root.join("second.txt"), "x").unwrap();
        let root_str = root.to_string_lossy().to_string();

        let stack = get_ignore_stack(&root_str);
        assert!(stack.is_ignored(&root.join("first.txt")));
        assert!(!stack.is_ignored(&root.join("second.txt")));

        fs::write(root.join(".gitignore"), "second.txt\n").unwrap();
        assert!(!stack.is_ignored(&root.join("second.txt")));

        invalidate(&root_str);
        let stack2 = get_ignore_stack(&root_str);
        assert!(stack2.is_ignored(&root.join("second.txt")));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn project_haru_ignore_excludes_path() {
        let root = temp_root("project_haru_ignore_excludes");
        fs::create_dir_all(root.join(".haru")).unwrap();
        fs::write(root.join(".haru/index.ignore"), "reference/\n*.tmp\n").unwrap();
        fs::create_dir_all(root.join("reference")).unwrap();
        fs::write(root.join("reference/readme.md"), "x").unwrap();
        fs::write(root.join("note.tmp"), "x").unwrap();
        fs::write(root.join("keep.rs"), "x").unwrap();

        let stack = IgnoreStack::for_root(&root).unwrap();
        assert!(stack.is_ignored(&root.join("reference")));
        assert!(stack.is_ignored(&root.join("reference/readme.md")));
        assert!(stack.is_ignored(&root.join("note.tmp")));
        assert!(!stack.is_ignored(&root.join("keep.rs")));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn global_haru_ignore_excludes_path() {
        let root = temp_root("global_haru_ignore_excludes");
        let home = temp_root("global_haru_ignore_home");
        fs::create_dir_all(home.join(".haru")).unwrap();
        let home_gi = home.join(".haru").join("index.ignore");
        fs::write(&home_gi, "docs/\n").unwrap();
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::write(root.join("docs/x.txt"), "x").unwrap();
        fs::write(root.join("keep.txt"), "x").unwrap();

        let stack = IgnoreStack::for_root_with_global(&root, Some(&home_gi)).unwrap();
        assert!(stack.is_ignored(&root.join("docs")));
        assert!(!stack.is_ignored(&root.join("keep.txt")));
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn haru_ignore_comments_and_blanks_skipped() {
        let root = temp_root("haru_ignore_comments_blanks");
        fs::create_dir_all(root.join(".haru")).unwrap();
        fs::write(
            root.join(".haru/index.ignore"),
            "# comment line\n\n   \n  refs/  \n# trailing comment\n",
        )
        .unwrap();
        fs::create_dir_all(root.join("refs")).unwrap();
        fs::write(root.join("refs/a.txt"), "x").unwrap();
        fs::write(root.join("keep.txt"), "x").unwrap();

        let stack = IgnoreStack::for_root(&root).unwrap();
        assert!(stack.is_ignored(&root.join("refs")));
        assert!(!stack.is_ignored(&root.join("keep.txt")));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn save_and_get_index_ignore_roundtrip() {
        let root = temp_root("save_get_index_ignore_roundtrip");
        let root_str = root.to_string_lossy().to_string();

        let fetched_missing =
            tauri::async_runtime::block_on(crate::indexer::get_index_ignore(root_str.clone()))
                .unwrap();
        assert_eq!(fetched_missing["exists"], serde_json::json!(false));
        assert_eq!(fetched_missing["content"], serde_json::json!(""));

        let saved = tauri::async_runtime::block_on(crate::indexer::save_index_ignore(
            root_str.clone(),
            "ref/\n".to_string(),
        ))
        .unwrap();
        assert_eq!(saved["ok"], serde_json::json!(true));
        assert!(root.join(".haru").join("index.ignore").is_file());

        let fetched =
            tauri::async_runtime::block_on(crate::indexer::get_index_ignore(root_str.clone()))
                .unwrap();
        assert_eq!(fetched["exists"], serde_json::json!(true));
        assert_eq!(fetched["content"], serde_json::json!("ref/\n"));

        fs::create_dir_all(root.join("ref")).unwrap();
        fs::write(root.join("ref/x.txt"), "x").unwrap();
        let stack = get_ignore_stack(&root_str);
        assert!(stack.is_ignored(&root.join("ref")));
        let _ = fs::remove_dir_all(&root);
    }
}
