use std::path::Path;

#[derive(Debug, Clone)]
pub struct ParsedSymbol {
    pub name: String,
    pub kind: String, // "class", "function", "component", "struct", "enum", "interface", "hook", "method", "trait"
    pub line: usize,
    pub col: usize,
    pub end_line: usize,
    pub end_col: usize,
    pub ast_kind: String,
    pub container: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ParsedImport {
    pub source: String,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct ParsedFile {
    pub language: String,
    pub symbols: Vec<ParsedSymbol>,
    pub imports: Vec<ParsedImport>,
    pub summary: String,
}

pub fn parse_file(path: &Path, content: &str) -> ParsedFile {
    let filename = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();

    let language = match ext.as_str() {
        "rs" => "rust",
        "ts" | "tsx" => "typescript",
        "js" | "jsx" => "javascript",
        "py" => "python",
        "go" => "go",
        "java" => "java",
        "c" | "h" => "c",
        "cpp" | "cc" | "cxx" | "hpp" | "hxx" => "cpp",
        "cs" => "csharp",
        "kt" | "kts" => "kotlin",
        "sh" | "bash" | "zsh" => "shell",
        "json" => "json",
        "md" => "markdown",
        _ => "text",
    };

    let (symbols, imports) = match language {
        "rust" => parse_rust(content),
        "typescript" | "javascript" => parse_js_ts(content),
        "python" => parse_python(content),
        "go" => parse_go(content),
        "java" => parse_java(content),
        "c" | "cpp" => parse_c_cpp(content),
        "csharp" => parse_csharp(content),
        "kotlin" => parse_kotlin(content),
        "shell" => parse_shell(content),
        _ => (Vec::new(), Vec::new()),
    };

    let summary = generate_file_summary(filename, language, &symbols, &imports);

    ParsedFile {
        language: language.to_string(),
        symbols,
        imports,
        summary,
    }
}

fn map_ast_kind(kind: &str) -> String {
    match kind {
        "struct" => "Struct".to_string(),
        "enum" => "Enum".to_string(),
        "trait" => "Trait".to_string(),
        "class" => "Class".to_string(),
        "interface" => "Interface".to_string(),
        "hook" => "Hook".to_string(),
        "component" => "Component".to_string(),
        "function" => "Function".to_string(),
        "method" => "Method".to_string(),
        "route" => "Route".to_string(),
        other => {
            let mut c = other.chars();
            match c.next() {
                None => "Unknown".to_string(),
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
            }
        }
    }
}

fn find_matching_brace(content: &str, start_line: usize, start_col: usize) -> (usize, usize) {
    let mut current_line = 1;
    let mut current_col = 1;
    let mut chars = content.char_indices().peekable();

    let mut start_idx = None;
    while let Some(&(idx, ch)) = chars.peek() {
        if current_line == start_line && current_col >= start_col {
            start_idx = Some(idx);
            break;
        }
        chars.next();
        if ch == '\n' {
            current_line += 1;
            current_col = 1;
        } else {
            current_col += 1;
        }
    }

    let start_idx = match start_idx {
        Some(idx) => idx,
        None => return (start_line, start_col),
    };

    let mut open_brace_idx = None;
    let mut brace_line = start_line;
    let mut brace_col = current_col;

    for (idx, ch) in content[start_idx..].char_indices() {
        let abs_idx = start_idx + idx;
        if ch == '{' {
            open_brace_idx = Some(abs_idx);
            break;
        }
        if ch == '\n' {
            brace_line += 1;
            brace_col = 1;
        } else {
            brace_col += 1;
        }
    }

    let open_brace_idx = match open_brace_idx {
        Some(idx) => idx,
        None => {
            let end_line = start_line;
            let mut end_col = start_col;
            for ch in content[start_idx..].chars() {
                if ch == '\n' {
                    break;
                }
                end_col += 1;
            }
            return (end_line, end_col);
        }
    };

    let mut brace_count = 0;
    let mut end_line = brace_line;
    let mut end_col = brace_col;
    let mut in_string = false;
    let mut string_char = ' ';
    let mut in_line_comment = false;
    let mut in_block_comment = false;
    let mut escape = false;

    let mut chars_iter = content[open_brace_idx..].char_indices();
    while let Some((_idx, ch)) = chars_iter.next() {
        if escape {
            escape = false;
            if ch == '\n' {
                end_line += 1;
                end_col = 1;
            } else {
                end_col += 1;
            }
            continue;
        }

        if in_line_comment {
            if ch == '\n' {
                in_line_comment = false;
                end_line += 1;
                end_col = 1;
            }
            continue;
        }

        if in_block_comment {
            if ch == '*' {
                if let Some((_, '/')) = chars_iter.clone().next() {
                    chars_iter.next();
                    in_block_comment = false;
                    end_col += 2;
                    continue;
                }
            }
            if ch == '\n' {
                end_line += 1;
                end_col = 1;
            } else {
                end_col += 1;
            }
            continue;
        }

        if in_string {
            if ch == '\\' {
                escape = true;
            } else if ch == string_char {
                in_string = false;
            }
            if ch == '\n' {
                end_line += 1;
                end_col = 1;
            } else {
                end_col += 1;
            }
            continue;
        }

        if ch == '/' {
            if let Some((_, '/')) = chars_iter.clone().next() {
                chars_iter.next();
                in_line_comment = true;
                continue;
            } else if let Some((_, '*')) = chars_iter.clone().next() {
                chars_iter.next();
                in_block_comment = true;
                continue;
            }
        }

        if ch == '"' || ch == '\'' || ch == '`' {
            in_string = true;
            string_char = ch;
            end_col += 1;
            continue;
        }

        if ch == '{' {
            brace_count += 1;
        } else if ch == '}' {
            brace_count -= 1;
            if brace_count == 0 {
                return (end_line, end_col + 1);
            }
        }

        if ch == '\n' {
            end_line += 1;
            end_col = 1;
        } else {
            end_col += 1;
        }
    }

    (end_line, end_col)
}

fn find_python_block_end(content: &str, start_line: usize) -> (usize, usize) {
    let lines: Vec<&str> = content.lines().collect();
    if start_line > lines.len() {
        return (start_line, 1);
    }

    let def_line = lines[start_line - 1];
    let def_indent = def_line.len() - def_line.trim_start().len();

    let mut end_line = start_line;
    let mut end_col = def_line.len() + 1;

    for (i, line) in lines.iter().enumerate().skip(start_line) {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            end_line = i + 1;
            end_col = line.len() + 1;
            continue;
        }

        let indent = line.len() - line.trim_start().len();
        if indent > def_indent {
            end_line = i + 1;
            end_col = line.len() + 1;
        } else {
            break;
        }
    }

    (end_line, end_col)
}

fn parse_rust(content: &str) -> (Vec<ParsedSymbol>, Vec<ParsedImport>) {
    let mut symbols = Vec::new();
    let mut imports = Vec::new();
    let mut current_impl: Option<String> = None;

    for (line_idx, line) in content.lines().enumerate() {
        let line_num = line_idx + 1;
        let trimmed = line.trim();
        if trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.is_empty() {
            continue;
        }

        // Parse imports (use declarations)
        if trimmed.starts_with("use ") || trimmed.starts_with("pub use ") {
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            if let Some(path) = parts.last() {
                let clean_path = path.trim_end_matches(';');
                imports.push(ParsedImport {
                    source: clean_path.to_string(),
                    name: clean_path.split("::").last().unwrap_or("").to_string(),
                });
            }
        }

        // Parse struct, enum, trait, impl definitions
        if let Some(idx) = trimmed.find("struct ") {
            let name_part = &trimmed[idx + 7..];
            let name = name_part
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .next()
                .unwrap_or("");
            if !name.is_empty() {
                let col = idx + 8;
                let (end_line, end_col) = find_matching_brace(content, line_num, col);
                let kind = "struct".to_string();
                let ast_kind = map_ast_kind(&kind);
                symbols.push(ParsedSymbol {
                    name: name.to_string(),
                    kind,
                    line: line_num,
                    col,
                    end_line,
                    end_col,
                    ast_kind,
                    container: None,
                });
            }
        } else if let Some(idx) = trimmed.find("enum ") {
            let name_part = &trimmed[idx + 5..];
            let name = name_part
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .next()
                .unwrap_or("");
            if !name.is_empty() {
                let col = idx + 6;
                let (end_line, end_col) = find_matching_brace(content, line_num, col);
                let kind = "enum".to_string();
                let ast_kind = map_ast_kind(&kind);
                symbols.push(ParsedSymbol {
                    name: name.to_string(),
                    kind,
                    line: line_num,
                    col,
                    end_line,
                    end_col,
                    ast_kind,
                    container: None,
                });
            }
        } else if let Some(idx) = trimmed.find("trait ") {
            let name_part = &trimmed[idx + 6..];
            let name = name_part
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .next()
                .unwrap_or("");
            if !name.is_empty() {
                let col = idx + 7;
                let (end_line, end_col) = find_matching_brace(content, line_num, col);
                let kind = "trait".to_string();
                let ast_kind = map_ast_kind(&kind);
                symbols.push(ParsedSymbol {
                    name: name.to_string(),
                    kind,
                    line: line_num,
                    col,
                    end_line,
                    end_col,
                    ast_kind,
                    container: None,
                });
            }
        } else if let Some(idx) = trimmed.find("impl ") {
            let name_part = &trimmed[idx + 5..];
            let name = name_part
                .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '<' && c != '>')
                .next()
                .unwrap_or("");
            if !name.is_empty() {
                current_impl = Some(name.to_string());
            }
        } else if let Some(idx) = trimmed.find("fn ") {
            let name_part = &trimmed[idx + 3..];
            let name = name_part
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .next()
                .unwrap_or("");
            if !name.is_empty() {
                let col = idx + 4;
                let (end_line, end_col) = find_matching_brace(content, line_num, col);
                let kind = if current_impl.is_some() {
                    "method"
                } else {
                    "function"
                };
                let ast_kind = map_ast_kind(kind);
                symbols.push(ParsedSymbol {
                    name: name.to_string(),
                    kind: kind.to_string(),
                    line: line_num,
                    col,
                    end_line,
                    end_col,
                    ast_kind,
                    container: current_impl.clone(),
                });
            }
        }

        // Close impl block tracker roughly (checking for closing brace on first col, simple heuristic)
        if line.starts_with('}') {
            current_impl = None;
        }
    }

    (symbols, imports)
}

fn parse_js_ts(content: &str) -> (Vec<ParsedSymbol>, Vec<ParsedImport>) {
    let mut symbols = Vec::new();
    let mut imports = Vec::new();

    for (line_idx, line) in content.lines().enumerate() {
        let line_num = line_idx + 1;
        let trimmed = line.trim();
        if trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.is_empty() {
            continue;
        }

        // Parse ES6 imports: import { A, B } from './C' or import D from 'E'
        if trimmed.starts_with("import ") {
            if let Some(from_idx) = trimmed.rfind("from ") {
                let source_part = trimmed[from_idx + 5..]
                    .trim()
                    .trim_matches(|c| c == '\'' || c == '"' || c == ';');
                let import_names = trimmed[7..from_idx].trim();
                let clean_names: Vec<String> =
                    if import_names.starts_with('{') && import_names.ends_with('}') {
                        import_names[1..import_names.len() - 1]
                            .split(',')
                            .map(|s| s.trim().to_string())
                            .collect()
                    } else {
                        vec![import_names.to_string()]
                    };

                for name in clean_names {
                    if !name.is_empty() {
                        imports.push(ParsedImport {
                            source: source_part.to_string(),
                            name,
                        });
                    }
                }
            }
        }

        // Class parsing
        if let Some(idx) = trimmed.find("class ") {
            let name_part = &trimmed[idx + 6..];
            let name = name_part
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .next()
                .unwrap_or("");
            if !name.is_empty() {
                let col = idx + 7;
                let (end_line, end_col) = find_matching_brace(content, line_num, col);
                let kind = "class".to_string();
                let ast_kind = map_ast_kind(&kind);
                symbols.push(ParsedSymbol {
                    name: name.to_string(),
                    kind,
                    line: line_num,
                    col,
                    end_line,
                    end_col,
                    ast_kind,
                    container: None,
                });
            }
        }
        // Interface parsing
        else if let Some(idx) = trimmed.find("interface ") {
            let name_part = &trimmed[idx + 10..];
            let name = name_part
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .next()
                .unwrap_or("");
            if !name.is_empty() {
                let col = idx + 11;
                let (end_line, end_col) = find_matching_brace(content, line_num, col);
                let kind = "interface".to_string();
                let ast_kind = map_ast_kind(&kind);
                symbols.push(ParsedSymbol {
                    name: name.to_string(),
                    kind,
                    line: line_num,
                    col,
                    end_line,
                    end_col,
                    ast_kind,
                    container: None,
                });
            }
        }
        // React custom hooks or functions
        else if let Some(idx) = trimmed.find("function ") {
            let name_part = &trimmed[idx + 9..];
            let name = name_part
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .next()
                .unwrap_or("");
            if !name.is_empty() {
                let col = idx + 10;
                let (end_line, end_col) = find_matching_brace(content, line_num, col);
                let kind = if name.starts_with("use") {
                    "hook"
                } else if name
                    .chars()
                    .next()
                    .map(|c| c.is_uppercase())
                    .unwrap_or(false)
                {
                    "component"
                } else {
                    "function"
                };
                let ast_kind = map_ast_kind(kind);
                symbols.push(ParsedSymbol {
                    name: name.to_string(),
                    kind: kind.to_string(),
                    line: line_num,
                    col,
                    end_line,
                    end_col,
                    ast_kind,
                    container: None,
                });
            }
        }
        // Arrow functions like: const MyComponent = () => { ... }
        else if (trimmed.starts_with("const ")
            || trimmed.starts_with("let ")
            || trimmed.starts_with("export const "))
            && trimmed.contains("=>")
        {
            let parts: Vec<&str> = trimmed.split('=').collect();
            if let Some(decl) = parts.first() {
                let decl_trimmed = decl.trim();
                let name = decl_trimmed.split_whitespace().last().unwrap_or("");
                if !name.is_empty() {
                    let kind = if name.starts_with("use") {
                        "hook"
                    } else if name
                        .chars()
                        .next()
                        .map(|c| c.is_uppercase())
                        .unwrap_or(false)
                    {
                        "component"
                    } else {
                        "function"
                    };
                    let col = trimmed.find(name).unwrap_or(0) + 1;
                    let (end_line, end_col) = find_matching_brace(content, line_num, col);
                    let ast_kind = map_ast_kind(kind);
                    symbols.push(ParsedSymbol {
                        name: name.to_string(),
                        kind: kind.to_string(),
                        line: line_num,
                        col,
                        end_line,
                        end_col,
                        ast_kind,
                        container: None,
                    });
                }
            }
        }
    }

    (symbols, imports)
}

fn parse_python(content: &str) -> (Vec<ParsedSymbol>, Vec<ParsedImport>) {
    let mut symbols = Vec::new();
    let mut imports = Vec::new();
    let mut current_class: Option<String> = None;

    for (line_idx, line) in content.lines().enumerate() {
        let line_num = line_idx + 1;
        let trimmed = line.trim();
        if trimmed.starts_with('#') || trimmed.is_empty() {
            continue;
        }

        // Imports
        if trimmed.starts_with("import ") {
            let source = trimmed.strip_prefix("import ").unwrap_or("").trim();
            imports.push(ParsedImport {
                source: source.to_string(),
                name: source.split('.').next_back().unwrap_or("").to_string(),
            });
        } else if trimmed.starts_with("from ") {
            if let Some(import_idx) = trimmed.find(" import ") {
                let source = trimmed[5..import_idx].trim().to_string();
                let names = trimmed[import_idx + 8..].trim();
                for name in names.split(',') {
                    let name_trimmed = name.trim();
                    if !name_trimmed.is_empty() {
                        imports.push(ParsedImport {
                            source: source.clone(),
                            name: name_trimmed.to_string(),
                        });
                    }
                }
            }
        }

        // Classes
        if trimmed.starts_with("class ") {
            let name_part = trimmed.strip_prefix("class ").unwrap_or("");
            let name = name_part
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .next()
                .unwrap_or("");
            if !name.is_empty() {
                current_class = Some(name.to_string());
                let col = line.find(name).unwrap_or(0) + 1;
                let (end_line, end_col) = find_python_block_end(content, line_num);
                let kind = "class".to_string();
                let ast_kind = map_ast_kind(&kind);
                symbols.push(ParsedSymbol {
                    name: name.to_string(),
                    kind,
                    line: line_num,
                    col,
                    end_line,
                    end_col,
                    ast_kind,
                    container: None,
                });
            }
        }
        // Functions / methods
        else if trimmed.starts_with("def ") {
            let name_part = trimmed.strip_prefix("def ").unwrap_or("");
            let name = name_part
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .next()
                .unwrap_or("");
            if !name.is_empty() {
                let col = line.find(name).unwrap_or(0) + 1;
                let (end_line, end_col) = find_python_block_end(content, line_num);
                let kind = if current_class.is_some() {
                    "method"
                } else {
                    "function"
                };
                let ast_kind = map_ast_kind(kind);
                symbols.push(ParsedSymbol {
                    name: name.to_string(),
                    kind: kind.to_string(),
                    line: line_num,
                    col,
                    end_line,
                    end_col,
                    ast_kind,
                    container: current_class.clone(),
                });
            }
        }

        // Simple indentation-based heuristic to close class tracking
        if !line.starts_with(' ')
            && !line.starts_with('\t')
            && !trimmed.starts_with("class ")
            && !trimmed.starts_with("def ")
        {
            current_class = None;
        }
    }

    (symbols, imports)
}

fn parse_go(content: &str) -> (Vec<ParsedSymbol>, Vec<ParsedImport>) {
    let mut symbols = Vec::new();
    let mut imports = Vec::new();
    let mut in_import_block = false;

    for (line_idx, line) in content.lines().enumerate() {
        let line_num = line_idx + 1;
        let trimmed = line.trim();
        if trimmed.starts_with("//") || trimmed.is_empty() {
            continue;
        }

        // Imports
        if trimmed == "import (" {
            in_import_block = true;
            continue;
        }
        if in_import_block && trimmed == ")" {
            in_import_block = false;
            continue;
        }

        if in_import_block {
            let clean_import = trimmed.trim_matches('"');
            imports.push(ParsedImport {
                source: clean_import.to_string(),
                name: clean_import
                    .split('/')
                    .next_back()
                    .unwrap_or("")
                    .to_string(),
            });
        } else if trimmed.starts_with("import ") {
            let clean_import = trimmed
                .strip_prefix("import ")
                .unwrap_or("")
                .trim()
                .trim_matches('"');
            imports.push(ParsedImport {
                source: clean_import.to_string(),
                name: clean_import
                    .split('/')
                    .next_back()
                    .unwrap_or("")
                    .to_string(),
            });
        }

        // Struct & Interface types
        if trimmed.starts_with("type ") {
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            if parts.len() >= 3 {
                let name = parts[1];
                let kind = parts[2];
                if kind == "struct" || kind == "interface" {
                    let col = line.find(name).unwrap_or(0) + 1;
                    let (end_line, end_col) = find_matching_brace(content, line_num, col);
                    let symbol_kind = kind.to_string();
                    let ast_kind = map_ast_kind(&symbol_kind);
                    symbols.push(ParsedSymbol {
                        name: name.to_string(),
                        kind: symbol_kind,
                        line: line_num,
                        col,
                        end_line,
                        end_col,
                        ast_kind,
                        container: None,
                    });
                }
            }
        }

        // Functions and methods
        if trimmed.starts_with("func ") {
            let name_part = trimmed.strip_prefix("func ").unwrap_or("");
            if name_part.starts_with('(') {
                // Method with receiver, e.g., func (s *Service) Start()
                if let Some(close_paren) = name_part.find(')') {
                    let method_part = &name_part[close_paren + 1..].trim();
                    let name = method_part
                        .split(|c: char| !c.is_alphanumeric() && c != '_')
                        .next()
                        .unwrap_or("");

                    // Receiver type extraction
                    let rx_part = &name_part[1..close_paren];
                    let rx_parts: Vec<&str> = rx_part.split_whitespace().collect();
                    let rx_type = rx_parts
                        .last()
                        .copied()
                        .unwrap_or("")
                        .trim_start_matches('*');

                    if !name.is_empty() {
                        let col = line.find(name).unwrap_or(0) + 1;
                        let (end_line, end_col) = find_matching_brace(content, line_num, col);
                        let kind = "method";
                        let ast_kind = map_ast_kind(kind);
                        symbols.push(ParsedSymbol {
                            name: name.to_string(),
                            kind: kind.to_string(),
                            line: line_num,
                            col,
                            end_line,
                            end_col,
                            ast_kind,
                            container: Some(rx_type.to_string()),
                        });
                    }
                }
            } else {
                // Regular function
                let name = name_part
                    .split(|c: char| !c.is_alphanumeric() && c != '_')
                    .next()
                    .unwrap_or("");
                if !name.is_empty() {
                    let col = line.find(name).unwrap_or(0) + 1;
                    let (end_line, end_col) = find_matching_brace(content, line_num, col);
                    let kind = "function";
                    let ast_kind = map_ast_kind(kind);
                    symbols.push(ParsedSymbol {
                        name: name.to_string(),
                        kind: kind.to_string(),
                        line: line_num,
                        col,
                        end_line,
                        end_col,
                        ast_kind,
                        container: None,
                    });
                }
            }
        }
    }

    (symbols, imports)
}

fn parse_java(content: &str) -> (Vec<ParsedSymbol>, Vec<ParsedImport>) {
    let mut symbols = Vec::new();
    let mut imports = Vec::new();
    let mut current_class: Option<String> = None;

    for (line_idx, line) in content.lines().enumerate() {
        let line_num = line_idx + 1;
        let trimmed = line.trim();
        if trimmed.starts_with("//")
            || trimmed.starts_with("/*")
            || trimmed.starts_with('*')
            || trimmed.is_empty()
        {
            continue;
        }

        if trimmed.starts_with("import ") {
            let import_str = trimmed.strip_prefix("import ").unwrap_or("").trim();
            let clean_import = import_str
                .strip_prefix("static ")
                .unwrap_or(import_str)
                .trim_end_matches(';')
                .trim();
            if !clean_import.is_empty() {
                let name = clean_import
                    .split('.')
                    .next_back()
                    .unwrap_or("")
                    .to_string();
                imports.push(ParsedImport {
                    source: clean_import.to_string(),
                    name,
                });
            }
        }

        if let Some(idx) = trimmed
            .find("class ")
            .or_else(|| trimmed.find("interface "))
            .or_else(|| trimmed.find("enum "))
            .or_else(|| trimmed.find("record "))
        {
            let (kind, keyword_len) = if trimmed[idx..].starts_with("class ") {
                ("class", 6)
            } else if trimmed[idx..].starts_with("interface ") {
                ("interface", 10)
            } else if trimmed[idx..].starts_with("enum ") {
                ("enum", 5)
            } else {
                ("struct", 7)
            };

            let name_part = &trimmed[idx + keyword_len..];
            let name = name_part
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .next()
                .unwrap_or("");
            if !name.is_empty() {
                current_class = Some(name.to_string());
                let col = idx + keyword_len + 1;
                let (end_line, end_col) = find_matching_brace(content, line_num, col);
                let ast_kind = map_ast_kind(kind);
                symbols.push(ParsedSymbol {
                    name: name.to_string(),
                    kind: kind.to_string(),
                    line: line_num,
                    col,
                    end_line,
                    end_col,
                    ast_kind,
                    container: None,
                });
            }
        } else if trimmed.contains('(')
            && trimmed.contains(')')
            && (trimmed.starts_with("public ")
                || trimmed.starts_with("private ")
                || trimmed.starts_with("protected ")
                || trimmed.starts_with("static "))
            && !trimmed.contains("new ")
            && !trimmed.contains("=")
            && !trimmed.starts_with("import ")
            && !trimmed.starts_with("package ")
        {
            if let Some(paren_idx) = trimmed.find('(') {
                let before_paren = trimmed[..paren_idx].trim();
                let name = before_paren.split_whitespace().last().unwrap_or("");
                let clean_name = name
                    .split(|c: char| !c.is_alphanumeric() && c != '_')
                    .next()
                    .unwrap_or("");
                if !clean_name.is_empty()
                    && clean_name != "class"
                    && clean_name != "interface"
                    && clean_name != "if"
                    && clean_name != "while"
                    && clean_name != "for"
                    && clean_name != "switch"
                {
                    let col = trimmed.find(clean_name).unwrap_or(0) + 1;
                    let (end_line, end_col) = find_matching_brace(content, line_num, col);
                    let kind = "method";
                    let ast_kind = map_ast_kind(kind);
                    symbols.push(ParsedSymbol {
                        name: clean_name.to_string(),
                        kind: kind.to_string(),
                        line: line_num,
                        col,
                        end_line,
                        end_col,
                        ast_kind,
                        container: current_class.clone(),
                    });
                }
            }
        }
    }

    (symbols, imports)
}

fn parse_c_cpp(content: &str) -> (Vec<ParsedSymbol>, Vec<ParsedImport>) {
    let mut symbols = Vec::new();
    let mut imports = Vec::new();

    for (line_idx, line) in content.lines().enumerate() {
        let line_num = line_idx + 1;
        let trimmed = line.trim();
        if trimmed.starts_with("//")
            || trimmed.starts_with("/*")
            || trimmed.starts_with('*')
            || trimmed.is_empty()
        {
            continue;
        }

        if trimmed.starts_with("#include ") {
            let source = trimmed
                .strip_prefix("#include ")
                .unwrap_or("")
                .trim()
                .trim_matches(|c| c == '<' || c == '>' || c == '"');
            imports.push(ParsedImport {
                source: source.to_string(),
                name: source.split('/').next_back().unwrap_or("").to_string(),
            });
        }

        if let Some(idx) = trimmed
            .find("struct ")
            .or_else(|| trimmed.find("class "))
            .or_else(|| trimmed.find("enum "))
        {
            let (kind, len) = if trimmed[idx..].starts_with("struct ") {
                ("struct", 7)
            } else if trimmed[idx..].starts_with("class ") {
                ("class", 6)
            } else {
                ("enum", 5)
            };
            let name_part = &trimmed[idx + len..];
            let name = name_part
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .next()
                .unwrap_or("");
            if !name.is_empty() {
                let col = idx + len + 1;
                let (end_line, end_col) = find_matching_brace(content, line_num, col);
                let ast_kind = map_ast_kind(kind);
                symbols.push(ParsedSymbol {
                    name: name.to_string(),
                    kind: kind.to_string(),
                    line: line_num,
                    col,
                    end_line,
                    end_col,
                    ast_kind,
                    container: None,
                });
            }
        } else if trimmed.contains('(')
            && trimmed.contains(')')
            && !trimmed.starts_with('#')
            && !trimmed.contains("=")
        {
            if let Some(paren_idx) = trimmed.find('(') {
                let before_paren = trimmed[..paren_idx].trim();
                let name = before_paren
                    .split_whitespace()
                    .last()
                    .unwrap_or("")
                    .trim_start_matches('*');
                let clean_name = name
                    .split(|c: char| !c.is_alphanumeric() && c != '_')
                    .next()
                    .unwrap_or("");
                if !clean_name.is_empty()
                    && clean_name != "if"
                    && clean_name != "while"
                    && clean_name != "for"
                    && clean_name != "switch"
                {
                    let col = trimmed.find(clean_name).unwrap_or(0) + 1;
                    let (end_line, end_col) = find_matching_brace(content, line_num, col);
                    let kind = "function";
                    let ast_kind = map_ast_kind(kind);
                    symbols.push(ParsedSymbol {
                        name: clean_name.to_string(),
                        kind: kind.to_string(),
                        line: line_num,
                        col,
                        end_line,
                        end_col,
                        ast_kind,
                        container: None,
                    });
                }
            }
        }
    }

    (symbols, imports)
}

fn parse_csharp(content: &str) -> (Vec<ParsedSymbol>, Vec<ParsedImport>) {
    let mut symbols = Vec::new();
    let mut imports = Vec::new();
    let mut current_class: Option<String> = None;

    for (line_idx, line) in content.lines().enumerate() {
        let line_num = line_idx + 1;
        let trimmed = line.trim();
        if trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.is_empty() {
            continue;
        }

        if trimmed.starts_with("using ") {
            let source = trimmed
                .strip_prefix("using ")
                .unwrap_or("")
                .trim_end_matches(';')
                .trim();
            if !source.is_empty() && !source.starts_with('(') {
                let name = source.split('.').next_back().unwrap_or("").to_string();
                imports.push(ParsedImport {
                    source: source.to_string(),
                    name,
                });
            }
        }

        if let Some(idx) = trimmed
            .find("class ")
            .or_else(|| trimmed.find("interface "))
            .or_else(|| trimmed.find("struct "))
            .or_else(|| trimmed.find("enum "))
        {
            let (kind, len) = if trimmed[idx..].starts_with("class ") {
                ("class", 6)
            } else if trimmed[idx..].starts_with("interface ") {
                ("interface", 10)
            } else if trimmed[idx..].starts_with("struct ") {
                ("struct", 7)
            } else {
                ("enum", 5)
            };
            let name_part = &trimmed[idx + len..];
            let name = name_part
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .next()
                .unwrap_or("");
            if !name.is_empty() {
                current_class = Some(name.to_string());
                let col = idx + len + 1;
                let (end_line, end_col) = find_matching_brace(content, line_num, col);
                let ast_kind = map_ast_kind(kind);
                symbols.push(ParsedSymbol {
                    name: name.to_string(),
                    kind: kind.to_string(),
                    line: line_num,
                    col,
                    end_line,
                    end_col,
                    ast_kind,
                    container: None,
                });
            }
        } else if trimmed.contains('(')
            && trimmed.contains(')')
            && (trimmed.starts_with("public ")
                || trimmed.starts_with("private ")
                || trimmed.starts_with("protected ")
                || trimmed.starts_with("internal "))
        {
            if let Some(paren_idx) = trimmed.find('(') {
                let before_paren = trimmed[..paren_idx].trim();
                let name = before_paren.split_whitespace().last().unwrap_or("");
                let clean_name = name
                    .split(|c: char| !c.is_alphanumeric() && c != '_')
                    .next()
                    .unwrap_or("");
                if !clean_name.is_empty()
                    && clean_name != "class"
                    && clean_name != "interface"
                    && clean_name != "if"
                {
                    let col = trimmed.find(clean_name).unwrap_or(0) + 1;
                    let (end_line, end_col) = find_matching_brace(content, line_num, col);
                    let kind = "method";
                    let ast_kind = map_ast_kind(kind);
                    symbols.push(ParsedSymbol {
                        name: clean_name.to_string(),
                        kind: kind.to_string(),
                        line: line_num,
                        col,
                        end_line,
                        end_col,
                        ast_kind,
                        container: current_class.clone(),
                    });
                }
            }
        }
    }

    (symbols, imports)
}

fn parse_kotlin(content: &str) -> (Vec<ParsedSymbol>, Vec<ParsedImport>) {
    let mut symbols = Vec::new();
    let mut imports = Vec::new();
    let mut current_class: Option<String> = None;

    for (line_idx, line) in content.lines().enumerate() {
        let line_num = line_idx + 1;
        let trimmed = line.trim();
        if trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.is_empty() {
            continue;
        }

        if trimmed.starts_with("import ") {
            let source = trimmed.strip_prefix("import ").unwrap_or("").trim();
            if !source.is_empty() {
                let name = source.split('.').next_back().unwrap_or("").to_string();
                imports.push(ParsedImport {
                    source: source.to_string(),
                    name,
                });
            }
        }

        if let Some(idx) = trimmed
            .find("class ")
            .or_else(|| trimmed.find("interface "))
            .or_else(|| trimmed.find("object "))
        {
            let (kind, len) = if trimmed[idx..].starts_with("class ") {
                ("class", 6)
            } else if trimmed[idx..].starts_with("interface ") {
                ("interface", 10)
            } else {
                ("class", 7)
            };
            let name_part = &trimmed[idx + len..];
            let name = name_part
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .next()
                .unwrap_or("");
            if !name.is_empty() {
                current_class = Some(name.to_string());
                let col = idx + len + 1;
                let (end_line, end_col) = find_matching_brace(content, line_num, col);
                let ast_kind = map_ast_kind(kind);
                symbols.push(ParsedSymbol {
                    name: name.to_string(),
                    kind: kind.to_string(),
                    line: line_num,
                    col,
                    end_line,
                    end_col,
                    ast_kind,
                    container: None,
                });
            }
        } else if trimmed.starts_with("fun ") || trimmed.contains(" fun ") {
            let idx = trimmed.find("fun ").unwrap_or(0);
            let name_part = &trimmed[idx + 4..];
            let name = name_part
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .next()
                .unwrap_or("");
            if !name.is_empty() {
                let col = idx + 5;
                let (end_line, end_col) = find_matching_brace(content, line_num, col);
                let kind = if current_class.is_some() {
                    "method"
                } else {
                    "function"
                };
                let ast_kind = map_ast_kind(kind);
                symbols.push(ParsedSymbol {
                    name: name.to_string(),
                    kind: kind.to_string(),
                    line: line_num,
                    col,
                    end_line,
                    end_col,
                    ast_kind,
                    container: current_class.clone(),
                });
            }
        }
    }

    (symbols, imports)
}

fn parse_shell(content: &str) -> (Vec<ParsedSymbol>, Vec<ParsedImport>) {
    let mut symbols = Vec::new();
    let imports = Vec::new();

    for (line_idx, line) in content.lines().enumerate() {
        let line_num = line_idx + 1;
        let trimmed = line.trim();
        if trimmed.starts_with('#') || trimmed.is_empty() {
            continue;
        }

        if trimmed.starts_with("function ") || (trimmed.contains("()") && !trimmed.contains("=")) {
            let name_part = trimmed.strip_prefix("function ").unwrap_or(trimmed);
            let name = name_part
                .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
                .next()
                .unwrap_or("");
            if !name.is_empty() {
                let col = line.find(name).unwrap_or(0) + 1;
                let (end_line, end_col) = find_matching_brace(content, line_num, col);
                let kind = "function";
                let ast_kind = map_ast_kind(kind);
                symbols.push(ParsedSymbol {
                    name: name.to_string(),
                    kind: kind.to_string(),
                    line: line_num,
                    col,
                    end_line,
                    end_col,
                    ast_kind,
                    container: None,
                });
            }
        }
    }

    (symbols, imports)
}

fn generate_file_summary(
    filename: &str,
    language: &str,
    symbols: &[ParsedSymbol],
    imports: &[ParsedImport],
) -> String {
    let mut parts = Vec::new();
    parts.push(format!("This is a {} file named '{}'.", language, filename));

    if !imports.is_empty() {
        let count = imports.len();
        let list: Vec<String> = imports.iter().take(5).map(|i| i.name.clone()).collect();
        let display = list.join(", ");
        if count > 5 {
            parts.push(format!(
                "It imports {} packages/modules, including {}.",
                count, display
            ));
        } else {
            parts.push(format!("It imports packages/modules: {}.", display));
        }
    }

    if !symbols.is_empty() {
        let classes: Vec<&ParsedSymbol> = symbols.iter().filter(|s| s.kind == "class").collect();
        let structs: Vec<&ParsedSymbol> = symbols.iter().filter(|s| s.kind == "struct").collect();
        let funcs: Vec<&ParsedSymbol> = symbols.iter().filter(|s| s.kind == "function").collect();
        let components: Vec<&ParsedSymbol> =
            symbols.iter().filter(|s| s.kind == "component").collect();
        let hooks: Vec<&ParsedSymbol> = symbols.iter().filter(|s| s.kind == "hook").collect();

        if !classes.is_empty() {
            parts.push(format!(
                "It defines classes: {}.",
                classes
                    .iter()
                    .map(|s| s.name.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !structs.is_empty() {
            parts.push(format!(
                "It defines structs: {}.",
                structs
                    .iter()
                    .map(|s| s.name.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !components.is_empty() {
            parts.push(format!(
                "It defines React components: {}.",
                components
                    .iter()
                    .map(|s| s.name.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !hooks.is_empty() {
            parts.push(format!(
                "It defines React hooks: {}.",
                hooks
                    .iter()
                    .map(|s| s.name.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !funcs.is_empty() {
            let names: Vec<String> = funcs.iter().take(8).map(|s| s.name.clone()).collect();
            parts.push(format!("It contains functions: {}.", names.join(", ")));
        }
    } else {
        parts.push("It does not export or define any primary code symbols.".to_string());
    }

    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn test_rust_parsing() {
        let content = r#"
            use std::path::PathBuf;
            use tauri::Manager;

            pub struct MyStruct {
                val: u32
            }

            impl MyStruct {
                pub fn new() -> Self {
                    MyStruct { val: 0 }
                }
            }
        "#;
        let path = PathBuf::from("src/test.rs");
        let parsed = parse_file(&path, content);

        assert_eq!(parsed.language, "rust");
        assert_eq!(parsed.imports.len(), 2);
        assert_eq!(parsed.symbols[0].name, "MyStruct");
        assert_eq!(parsed.symbols[0].kind, "struct");
        assert_eq!(parsed.symbols[1].name, "new");
        assert_eq!(parsed.symbols[1].kind, "method");
        assert_eq!(parsed.symbols[1].container, Some("MyStruct".to_string()));
    }

    #[test]
    fn test_typescript_parsing() {
        let content = r#"
            import { useState, useEffect } from 'react';
            import { useStore } from './store';

            export function Sidebar() {
                return null;
            }

            const useMyHook = () => {
                return 42;
            };

            const formatString = (val: string) => {
                return val.trim();
            };
        "#;
        let path = PathBuf::from("src/Sidebar.tsx");
        let parsed = parse_file(&path, content);

        assert_eq!(parsed.language, "typescript");
        assert_eq!(parsed.imports.len(), 3);

        let component = parsed.symbols.iter().find(|s| s.name == "Sidebar").unwrap();
        assert_eq!(component.kind, "component");

        let hook = parsed
            .symbols
            .iter()
            .find(|s| s.name == "useMyHook")
            .unwrap();
        assert_eq!(hook.kind, "hook");

        let func = parsed
            .symbols
            .iter()
            .find(|s| s.name == "formatString")
            .unwrap();
        assert_eq!(func.kind, "function");
    }

    #[test]
    fn test_python_parsing() {
        let content = r#"
import os
from datetime import datetime

def read_rows(path):
    return []

class DataLoader:
    def __init__(self, path):
        self.path = path

    def load_data(self):
        return read_rows(self.path)
"#;
        let path = PathBuf::from("src/loader.py");
        let parsed = parse_file(&path, content);

        assert_eq!(parsed.language, "python");
        assert_eq!(parsed.imports.len(), 2);

        let loader = parsed
            .symbols
            .iter()
            .find(|s| s.name == "DataLoader")
            .unwrap();
        assert_eq!(loader.kind, "class");

        let init = parsed
            .symbols
            .iter()
            .find(|s| s.name == "__init__")
            .unwrap();
        assert_eq!(init.kind, "method");
        assert_eq!(init.container, Some("DataLoader".to_string()));

        let load = parsed
            .symbols
            .iter()
            .find(|s| s.name == "load_data")
            .unwrap();
        assert_eq!(load.kind, "method");
        assert_eq!(load.container, Some("DataLoader".to_string()));

        let read = parsed
            .symbols
            .iter()
            .find(|s| s.name == "read_rows")
            .unwrap();
        assert_eq!(read.kind, "function");
        assert_eq!(read.container, None);
    }
}
