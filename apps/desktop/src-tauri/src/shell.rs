use std::path::PathBuf;

/// Remove Windows extended-path prefix `\\?\` returned by canonicalize().
pub fn strip_unc_prefix(path: PathBuf) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(stripped) = s.strip_prefix(r"\\?\") {
        PathBuf::from(stripped.to_string())
    } else {
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_unc_normal_path() {
        let input = PathBuf::from(r"C:\Users\test\projects");
        let result = strip_unc_prefix(input);
        assert_eq!(result.to_string_lossy(), r"C:\Users\test\projects");
    }

    #[test]
    fn strip_unc_with_prefix() {
        let input = PathBuf::from(r"\\?\C:\Users\test\projects");
        let result = strip_unc_prefix(input);
        assert_eq!(result.to_string_lossy(), r"C:\Users\test\projects");
    }

    #[test]
    fn strip_unc_forward_slash_path() {
        let input = PathBuf::from(r"C:/Users/test");
        let result = strip_unc_prefix(input);
        assert_eq!(result.to_string_lossy(), r"C:/Users/test");
    }

    #[test]
    fn strip_unc_empty_path() {
        let input = PathBuf::from("");
        let result = strip_unc_prefix(input);
        assert_eq!(result.to_string_lossy(), "");
    }

    #[test]
    fn strip_unc_relative_path() {
        let input = PathBuf::from(r"relative\path");
        let result = strip_unc_prefix(input);
        assert_eq!(result.to_string_lossy(), r"relative\path");
    }

    #[test]
    fn strip_unc_root_path() {
        let input = PathBuf::from(r"C:\");
        let result = strip_unc_prefix(input);
        assert_eq!(result.to_string_lossy(), r"C:\");
    }

    #[test]
    fn strip_unc_double_unc_prefix() {
        let input = PathBuf::from(r"\\?\D:\data");
        let result = strip_unc_prefix(input);
        assert_eq!(result.to_string_lossy(), r"D:\data");
    }

    #[test]
    fn strip_unc_network_unc_path() {
        // A normal network UNC path should not be stripped
        let input = PathBuf::from(r"\\server\share\folder");
        let result = strip_unc_prefix(input);
        assert_eq!(result.to_string_lossy(), r"\\server\share\folder");
    }
}
