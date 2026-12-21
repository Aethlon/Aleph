//! Changed-file test mapping.
//!
//! Name-based on purpose: it is cheap, deterministic and useful without an
//! index. The impact report combines it with VANTA's dependency ranking.

fn normalized(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches("./").to_string()
}

fn file_stem(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, _)) => stem.to_string(),
        None => name.to_string(),
    }
}

/// Whether a path is itself a test file.
pub fn is_test_path(path: &str) -> bool {
    let lower = normalized(path).to_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    lower.contains("/tests/")
        || lower.contains("/__tests__/")
        || lower.starts_with("tests/")
        || lower.contains(".test.")
        || lower.contains(".spec.")
        || lower.contains("_test.")
        || name.starts_with("test_")
        || name.starts_with("spec_")
}

fn module_name(path: &str) -> String {
    let stem = file_stem(path);
    if matches!(stem.as_str(), "mod" | "index" | "lib" | "main" | "__init__") {
        let parent = path.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
        file_stem(parent)
    } else {
        stem
    }
}

fn same_dir(a: &str, b: &str) -> bool {
    let dir = |path: &str| path.rsplit_once('/').map(|(p, _)| p.to_string());
    dir(a) == dir(b)
}

/// Candidate test files for a changed source file, best match first.
pub fn related_tests(changed: &str, candidates: &[String]) -> Vec<String> {
    let changed = normalized(changed);
    if is_test_path(&changed) {
        return Vec::new();
    }
    let stem = module_name(&changed);
    if stem.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(i32, String)> = candidates
        .iter()
        .filter_map(|candidate| {
            let candidate = normalized(candidate);
            if candidate == changed || !is_test_path(&candidate) {
                return None;
            }
            let cstem = file_stem(&candidate);
            let mut score = 0;
            if cstem == stem || cstem == format!("{stem}_test") || cstem == format!("test_{stem}") {
                score += 3;
            } else if cstem.contains(&stem) {
                score += 2;
            } else if candidate.contains(&stem) {
                score += 1;
            }
            if score > 0 && same_dir(&changed, &candidate) {
                score += 1;
            }
            (score > 0).then_some((score, candidate))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, path)| path).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidates(paths: &[&str]) -> Vec<String> {
        paths.iter().map(|path| path.to_string()).collect()
    }

    #[test]
    fn rust_unit_and_integration_tests_are_found() {
        let found = related_tests(
            "src/auth.rs",
            &candidates(&[
                "src/auth_test.rs",
                "tests/auth.rs",
                "src/db_test.rs",
                "src/auth.ts",
            ]),
        );
        assert_eq!(found, vec!["src/auth_test.rs", "tests/auth.rs"]);
    }

    #[test]
    fn typescript_test_files_match_by_stem() {
        let found = related_tests(
            "src/components/Button.tsx",
            &candidates(&[
                "src/components/Button.test.tsx",
                "src/components/Input.test.tsx",
            ]),
        );
        assert_eq!(found, vec!["src/components/Button.test.tsx"]);
    }

    #[test]
    fn python_test_prefixes_match() {
        let found = related_tests(
            "app/services/billing.py",
            &candidates(&["tests/test_billing.py", "tests/test_auth.py"]),
        );
        assert_eq!(found, vec!["tests/test_billing.py"]);
    }

    #[test]
    fn index_files_use_their_directory_name() {
        let found = related_tests(
            "src/session/index.ts",
            &candidates(&["src/session/session.test.ts"]),
        );
        assert_eq!(found, vec!["src/session/session.test.ts"]);
    }

    #[test]
    fn a_test_file_maps_to_nothing_and_unrelated_files_are_dropped() {
        assert!(related_tests("src/auth_test.rs", &candidates(&["src/auth_test.rs"])).is_empty());
        assert!(related_tests("src/auth.rs", &candidates(&["src/db_test.rs"])).is_empty());
    }

    #[test]
    fn same_directory_breaks_ties() {
        let found = related_tests(
            "src/auth.rs",
            &candidates(&["other/auth_test.rs", "src/auth_test.rs"]),
        );
        assert_eq!(found[0], "src/auth_test.rs");
    }
}
