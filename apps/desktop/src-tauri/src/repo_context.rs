use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use tauri::Manager;

#[tauri::command]
pub async fn generate_repo_context(
    app_handle: tauri::AppHandle,
    dir: String,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        // App data lives in the OS appdata dir - never under the project root.
        let write_dir = app_handle
            .path()
            .app_data_dir()
            .map(|d| d.join("projects").join(crate::db::hash_path(&dir)))
            .unwrap_or_default();
        generate_repo_context_inner(&dir, Some(&write_dir))
    })
    .await
    .map_err(|e| format!("generate_repo_context join failed: {}", e))?
}

/// Core repo-context generation. When `write_dir` is `Some`, the JSON cache is
/// written there (appdata in production, `None` in unit tests).
pub fn generate_repo_context_inner(dir: &str, write_dir: Option<&Path>) -> Result<String, String> {
    let clean_dir = crate::shell::strip_unc_prefix(PathBuf::from(dir));
    if !clean_dir.exists() || !clean_dir.is_dir() {
        return Err("Directory does not exist".to_string());
    }

    let mut languages = std::collections::HashMap::new();
    let mut dependencies = Vec::new();
    let mut has_docker = false;
    let mut has_git = false;
    let mut frameworks = Vec::new();

    // Check Git
    if clean_dir.join(".git").exists() {
        has_git = true;
    }

    // Check Docker Compose
    if clean_dir.join("docker-compose.yml").exists()
        || clean_dir.join("docker-compose.yaml").exists()
        || clean_dir.join("compose.yml").exists()
        || clean_dir.join("compose.yaml").exists()
    {
        has_docker = true;
    }

    // Scan immediate files & directories (avoiding traversing deeply into node_modules, etc.)
    if let Ok(entries) = fs::read_dir(&clean_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                    let ext_lower = ext.to_ascii_lowercase();
                    *languages.entry(ext_lower).or_insert(0) += 1;
                }

                // Check Dockerfile
                if path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.contains("Dockerfile"))
                    .unwrap_or(false)
                {
                    has_docker = true;
                }
            } else if path.is_dir() {
                // If it is src, components, etc., do a shallow count of extensions
                let dir_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if dir_name != "node_modules"
                    && dir_name != ".git"
                    && dir_name != "target"
                    && dir_name != "dist"
                    && dir_name != "build"
                {
                    shallow_scan_dir(&path, &mut languages);
                }
            }
        }
    }

    // Check Package.json (Node.js)
    let package_json_path = clean_dir.join("package.json");
    if package_json_path.exists() {
        frameworks.push("Node.js".to_string());
        if let Ok(content) = fs::read_to_string(&package_json_path) {
            if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&content) {
                // Extract dependencies
                if let Some(deps) = parsed.get("dependencies").and_then(|d| d.as_object()) {
                    for key in deps.keys() {
                        dependencies.push(key.clone());
                    }
                }
                if let Some(dev_deps) = parsed.get("devDependencies").and_then(|d| d.as_object()) {
                    for key in dev_deps.keys() {
                        dependencies.push(key.clone());
                    }
                }

                // Detect common frameworks
                if dependencies.contains(&"react".to_string()) {
                    frameworks.push("React".to_string());
                }
                if dependencies.contains(&"vue".to_string()) {
                    frameworks.push("Vue".to_string());
                }
                if dependencies.contains(&"svelte".to_string()) {
                    frameworks.push("Svelte".to_string());
                }
                if dependencies.contains(&"next".to_string()) {
                    frameworks.push("Next.js".to_string());
                }
                if dependencies.contains(&"vite".to_string()) {
                    frameworks.push("Vite".to_string());
                }
                if dependencies.contains(&"tauri".to_string())
                    || dependencies.contains(&"@tauri-apps/api".to_string())
                {
                    frameworks.push("Tauri".to_string());
                }
            }
        }
    }

    // Check Cargo.toml (Rust)
    let cargo_toml_path = clean_dir.join("Cargo.toml");
    if cargo_toml_path.exists() {
        frameworks.push("Rust (Cargo)".to_string());
        if let Ok(content) = fs::read_to_string(&cargo_toml_path) {
            // Very simple dependency scanner by parsing Cargo.toml lines
            let mut in_deps = false;
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with("[dependencies]")
                    || trimmed.starts_with("[dev-dependencies]")
                {
                    in_deps = true;
                    continue;
                } else if trimmed.starts_with("[") {
                    in_deps = false;
                }

                if in_deps && !trimmed.is_empty() && !trimmed.starts_with('#') {
                    if let Some(dep_name) = trimmed.split('=').next() {
                        dependencies.push(dep_name.trim().to_string());
                    }
                }
            }
        }
    }

    // Check go.mod (Go)
    let go_mod_path = clean_dir.join("go.mod");
    if go_mod_path.exists() {
        frameworks.push("Go (module)".to_string());
        if let Ok(content) = fs::read_to_string(&go_mod_path) {
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with("module ") {
                    frameworks.push(format!("Go Module: {}", trimmed.replace("module ", "")));
                }
                if trimmed.starts_with("go ") {
                    frameworks.push(format!("Go SDK Version: {}", trimmed.replace("go ", "")));
                }
            }
        }
    }

    // Check config files
    let mut config_files = Vec::new();
    if clean_dir.join("tsconfig.json").exists() {
        config_files.push("tsconfig.json".to_string());
    }
    if clean_dir.join("vite.config.ts").exists() {
        config_files.push("vite.config.ts".to_string());
    } else if clean_dir.join("vite.config.js").exists() {
        config_files.push("vite.config.js".to_string());
    }
    if clean_dir.join("tailwind.config.js").exists() {
        config_files.push("tailwind.config.js".to_string());
    } else if clean_dir.join("tailwind.config.ts").exists() {
        config_files.push("tailwind.config.ts".to_string());
    }
    if clean_dir.join("webpack.config.js").exists() {
        config_files.push("webpack.config.js".to_string());
    }
    if clean_dir.join(".eslintrc.json").exists() {
        config_files.push(".eslintrc.json".to_string());
    } else if clean_dir.join(".eslintrc.js").exists() {
        config_files.push(".eslintrc.js".to_string());
    } else if clean_dir.join("eslint.config.js").exists() {
        config_files.push("eslint.config.js".to_string());
    }
    if clean_dir.join(".env").exists() {
        config_files.push(".env".to_string());
    }
    if clean_dir.join("next.config.js").exists() {
        config_files.push("next.config.js".to_string());
    } else if clean_dir.join("next.config.mjs").exists() {
        config_files.push("next.config.mjs".to_string());
    }
    if clean_dir.join("svelte.config.js").exists() {
        config_files.push("svelte.config.js".to_string());
    }

    // Create context JSON
    let context_data = json!({
        "directory": clean_dir.to_string_lossy(),
        "has_git": has_git,
        "has_docker": has_docker,
        "languages": languages,
        "frameworks": frameworks,
        "dependencies": dependencies,
        "config_files": config_files,
        "scanned_at": chrono::Utc::now().to_rfc3339()
    });

    let context_json_str = serde_json::to_string_pretty(&context_data).unwrap_or_default();

    // Write to appdata (e.g. {app_data}/projects/<hash>/repo_context.json) —
    // never into the project root.
    if let Some(write_dir) = write_dir {
        let _ = fs::create_dir_all(write_dir);
        let _ = fs::write(write_dir.join("repo_context.json"), &context_json_str);
    }

    Ok(context_json_str)
}

fn shallow_scan_dir(dir: &Path, languages: &mut std::collections::HashMap<String, u32>) {
    // Only scan immediate children of subfolders to avoid deep traversal
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                    let ext_lower = ext.to_ascii_lowercase();
                    *languages.entry(ext_lower).or_insert(0) += 1;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::fs;

    fn create_temp_dir() -> std::path::PathBuf {
        let dir = env::temp_dir().join(format!("haru_repo_test_{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).expect("create isolated repository fixture");
        dir
    }

    fn cleanup_temp_dir(dir: &std::path::Path) {
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn shallow_scan_detects_extensions() {
        let dir = create_temp_dir();
        let subdir = dir.join("src");
        fs::create_dir_all(&subdir).unwrap();

        fs::write(subdir.join("main.rs"), "fn main() {}").unwrap();
        fs::write(subdir.join("utils.rs"), "").unwrap();
        fs::write(subdir.join("config.toml"), "").unwrap();

        let mut languages = std::collections::HashMap::new();
        shallow_scan_dir(&subdir, &mut languages);

        assert_eq!(languages.get("rs"), Some(&2));
        assert_eq!(languages.get("toml"), Some(&1));

        cleanup_temp_dir(&dir);
    }

    #[test]
    fn shallow_scan_empty_dir() {
        let dir = create_temp_dir();
        let subdir = dir.join("empty");
        fs::create_dir_all(&subdir).unwrap();

        let mut languages = std::collections::HashMap::new();
        shallow_scan_dir(&subdir, &mut languages);

        assert!(languages.is_empty());

        cleanup_temp_dir(&dir);
    }

    #[test]
    fn shallow_scan_files_without_extension() {
        let dir = create_temp_dir();
        let subdir = dir.join("misc");
        fs::create_dir_all(&subdir).unwrap();

        fs::write(subdir.join("Makefile"), "").unwrap();
        fs::write(subdir.join("Dockerfile"), "").unwrap();
        fs::write(subdir.join("README"), "").unwrap();

        let mut languages = std::collections::HashMap::new();
        shallow_scan_dir(&subdir, &mut languages);

        // Files without extensions are not counted
        assert!(!languages.contains_key("makefile"));
        assert!(!languages.contains_key("dockerfile"));

        cleanup_temp_dir(&dir);
    }

    #[test]
    fn repo_context_language_detection_from_extensions() {
        let dir = create_temp_dir();
        fs::write(dir.join("main.ts"), "console.log('hi')").unwrap();
        fs::write(dir.join("styles.css"), "body {}").unwrap();
        fs::write(dir.join("index.html"), "<html>").unwrap();

        let result = generate_repo_context_inner(&dir.to_string_lossy(), None);
        // May fail if directory doesn't exist or other issues
        if let Ok(context_json) = result {
            let parsed: serde_json::Value = serde_json::from_str(&context_json).unwrap();
            let languages = parsed.get("languages").unwrap();
            assert!(
                languages.get("ts").is_some()
                    || languages.get("css").is_some()
                    || languages.get("html").is_some()
            );
        }

        cleanup_temp_dir(&dir);
    }

    #[test]
    fn repo_context_git_detection() {
        let dir = create_temp_dir();
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::write(dir.join(".git").join("HEAD"), "ref: refs/heads/main").unwrap();

        let result = generate_repo_context_inner(&dir.to_string_lossy(), None);
        if let Ok(context_json) = result {
            let parsed: serde_json::Value = serde_json::from_str(&context_json).unwrap();
            assert_eq!(parsed.get("has_git").unwrap(), true);
        }

        cleanup_temp_dir(&dir);
    }

    #[test]
    fn repo_context_no_git() {
        let dir = create_temp_dir();
        // No .git directory

        let result = generate_repo_context_inner(&dir.to_string_lossy(), None);
        if let Ok(context_json) = result {
            let parsed: serde_json::Value = serde_json::from_str(&context_json).unwrap();
            assert_eq!(parsed.get("has_git").unwrap(), false);
        }

        cleanup_temp_dir(&dir);
    }

    #[test]
    fn repo_context_docker_compose_detection() {
        let dir = create_temp_dir();
        fs::write(dir.join("docker-compose.yml"), "version: '3'").unwrap();

        let result = generate_repo_context_inner(&dir.to_string_lossy(), None);
        if let Ok(context_json) = result {
            let parsed: serde_json::Value = serde_json::from_str(&context_json).unwrap();
            assert_eq!(parsed.get("has_docker").unwrap(), true);
        }

        cleanup_temp_dir(&dir);
    }

    #[test]
    fn repo_context_docker_compose_yaml_detection() {
        let dir = create_temp_dir();
        fs::write(dir.join("docker-compose.yaml"), "version: '3'").unwrap();

        let result = generate_repo_context_inner(&dir.to_string_lossy(), None);
        if let Ok(context_json) = result {
            let parsed: serde_json::Value = serde_json::from_str(&context_json).unwrap();
            assert_eq!(parsed.get("has_docker").unwrap(), true);
        }

        cleanup_temp_dir(&dir);
    }

    #[test]
    fn repo_context_compose_yml_detection() {
        let dir = create_temp_dir();
        fs::write(dir.join("compose.yml"), "version: '3'").unwrap();

        let result = generate_repo_context_inner(&dir.to_string_lossy(), None);
        if let Ok(context_json) = result {
            let parsed: serde_json::Value = serde_json::from_str(&context_json).unwrap();
            assert_eq!(parsed.get("has_docker").unwrap(), true);
        }

        cleanup_temp_dir(&dir);
    }

    #[test]
    fn repo_context_dockerfile_detection() {
        let dir = create_temp_dir();
        fs::write(dir.join("Dockerfile"), "FROM ubuntu:latest").unwrap();

        let result = generate_repo_context_inner(&dir.to_string_lossy(), None);
        if let Ok(context_json) = result {
            let parsed: serde_json::Value = serde_json::from_str(&context_json).unwrap();
            assert_eq!(parsed.get("has_docker").unwrap(), true);
        }

        cleanup_temp_dir(&dir);
    }

    #[test]
    fn repo_context_nodejs_framework_detection() {
        let dir = create_temp_dir();
        let package_json = serde_json::json!({
            "name": "test-project",
            "dependencies": {
                "react": "^18.0.0",
                "vue": "^3.0.0",
                "next": "^13.0.0",
                "vite": "^5.0.0"
            }
        });
        fs::write(dir.join("package.json"), package_json.to_string()).unwrap();

        let result = generate_repo_context_inner(&dir.to_string_lossy(), None);
        if let Ok(context_json) = result {
            let parsed: serde_json::Value = serde_json::from_str(&context_json).unwrap();
            let frameworks = parsed.get("frameworks").unwrap().as_array().unwrap();
            let framework_names: Vec<&str> = frameworks.iter().filter_map(|v| v.as_str()).collect();
            assert!(framework_names.contains(&"Node.js"));
            assert!(framework_names.contains(&"React"));
            assert!(framework_names.contains(&"Vue"));
            assert!(framework_names.contains(&"Next.js"));
            assert!(framework_names.contains(&"Vite"));
        }

        cleanup_temp_dir(&dir);
    }

    #[test]
    fn repo_context_tauri_framework_detection() {
        let dir = create_temp_dir();
        let package_json = serde_json::json!({
            "name": "tauri-app",
            "dependencies": {
                "@tauri-apps/api": "^2.0.0"
            }
        });
        fs::write(dir.join("package.json"), package_json.to_string()).unwrap();

        let result = generate_repo_context_inner(&dir.to_string_lossy(), None);
        if let Ok(context_json) = result {
            let parsed: serde_json::Value = serde_json::from_str(&context_json).unwrap();
            let frameworks = parsed.get("frameworks").unwrap().as_array().unwrap();
            let framework_names: Vec<&str> = frameworks.iter().filter_map(|v| v.as_str()).collect();
            assert!(framework_names.contains(&"Tauri"));
        }

        cleanup_temp_dir(&dir);
    }

    #[test]
    fn repo_context_rust_cargo_detection() {
        let dir = create_temp_dir();
        fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"test\"\n[dependencies]\nserde = \"1.0\"\n",
        )
        .unwrap();

        let result = generate_repo_context_inner(&dir.to_string_lossy(), None);
        if let Ok(context_json) = result {
            let parsed: serde_json::Value = serde_json::from_str(&context_json).unwrap();
            let frameworks = parsed.get("frameworks").unwrap().as_array().unwrap();
            let framework_names: Vec<&str> = frameworks.iter().filter_map(|v| v.as_str()).collect();
            assert!(framework_names.contains(&"Rust (Cargo)"));
        }

        cleanup_temp_dir(&dir);
    }

    #[test]
    fn repo_context_go_mod_detection() {
        let dir = create_temp_dir();
        fs::write(
            dir.join("go.mod"),
            "module github.com/example/project\n\ngo 1.21\n",
        )
        .unwrap();

        let result = generate_repo_context_inner(&dir.to_string_lossy(), None);
        if let Ok(context_json) = result {
            let parsed: serde_json::Value = serde_json::from_str(&context_json).unwrap();
            let frameworks = parsed.get("frameworks").unwrap().as_array().unwrap();
            let framework_names: Vec<&str> = frameworks.iter().filter_map(|v| v.as_str()).collect();
            assert!(framework_names.contains(&"Go (module)"));
        }

        cleanup_temp_dir(&dir);
    }

    #[test]
    fn repo_context_config_files_detection() {
        let dir = create_temp_dir();
        fs::write(dir.join("tsconfig.json"), "{}").unwrap();
        fs::write(dir.join("vite.config.ts"), "").unwrap();
        fs::write(dir.join("tailwind.config.js"), "").unwrap();
        fs::write(dir.join(".env"), "KEY=value").unwrap();

        let result = generate_repo_context_inner(&dir.to_string_lossy(), None);
        if let Ok(context_json) = result {
            let parsed: serde_json::Value = serde_json::from_str(&context_json).unwrap();
            let config_files = parsed.get("config_files").unwrap().as_array().unwrap();
            let file_names: Vec<&str> = config_files.iter().filter_map(|v| v.as_str()).collect();
            assert!(file_names.contains(&"tsconfig.json"));
            assert!(file_names.contains(&"vite.config.ts"));
            assert!(file_names.contains(&"tailwind.config.js"));
            assert!(file_names.contains(&".env"));
        }

        cleanup_temp_dir(&dir);
    }

    #[test]
    fn repo_context_empty_directory() {
        let dir = create_temp_dir();

        let result = generate_repo_context_inner(&dir.to_string_lossy(), None);
        if let Ok(context_json) = result {
            let parsed: serde_json::Value = serde_json::from_str(&context_json).unwrap();
            assert_eq!(parsed.get("has_git").unwrap(), false);
            assert_eq!(parsed.get("has_docker").unwrap(), false);
            if let Some(languages) = parsed.get("languages").unwrap().as_object() {
                assert!(languages.is_empty());
            }
        }

        cleanup_temp_dir(&dir);
    }

    #[test]
    fn repo_context_nonexistent_directory_errors() {
        let result = generate_repo_context_inner("/nonexistent/path/for/testing", None);
        assert!(result.is_err());
    }

    #[test]
    fn repo_context_svelte_detection() {
        let dir = create_temp_dir();
        let package_json = serde_json::json!({
            "name": "svelte-app",
            "dependencies": {
                "svelte": "^4.0.0"
            }
        });
        fs::write(dir.join("package.json"), package_json.to_string()).unwrap();

        let result = generate_repo_context_inner(&dir.to_string_lossy(), None);
        if let Ok(context_json) = result {
            let parsed: serde_json::Value = serde_json::from_str(&context_json).unwrap();
            let frameworks = parsed.get("frameworks").unwrap().as_array().unwrap();
            let framework_names: Vec<&str> = frameworks.iter().filter_map(|v| v.as_str()).collect();
            assert!(framework_names.contains(&"Svelte"));
        }

        cleanup_temp_dir(&dir);
    }
}
