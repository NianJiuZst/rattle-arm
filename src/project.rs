use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectConfig {
    pub name: String,
    pub version: String,
    pub entry: PathBuf,
    pub opt: bool,
    pub root_dir: PathBuf,
}

/// Parses a minimal `rattle.toml` project manifest.
pub fn load_manifest(path: &Path) -> Result<ProjectConfig, String> {
    let content = std::fs::read_to_string(path)
        .map_err(|e| format!("failed to read '{}': {e}", path.display()))?;

    let root_dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    let mut section = String::new();
    let mut saw_package = false;
    let mut name: Option<String> = None;
    let mut version: Option<String> = None;
    let mut entry: Option<PathBuf> = None;
    let mut opt = false;

    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_string();
            if section == "package" {
                saw_package = true;
            }
            continue;
        }
        let Some((raw_key, raw_val)) = line.split_once('=') else {
            return Err(format!(
                "{}:{}: expected `key = value` in manifest",
                path.display(),
                line_no
            ));
        };
        let key = raw_key.trim();
        let val = raw_val.trim();

        match (section.as_str(), key) {
            ("package", "name") => {
                let s = parse_toml_string(val, path, line_no)?;
                if s.is_empty() {
                    return Err(format!(
                        "{}:{}: package `name` cannot be empty",
                        path.display(),
                        line_no
                    ));
                }
                name = Some(s);
            }
            ("package", "version") => {
                let s = parse_toml_string(val, path, line_no)?;
                if s.is_empty() {
                    return Err(format!(
                        "{}:{}: package `version` cannot be empty",
                        path.display(),
                        line_no
                    ));
                }
                version = Some(s);
            }
            ("package", "entry") => {
                let s = parse_toml_string(val, path, line_no)?;
                if s.is_empty() {
                    return Err(format!(
                        "{}:{}: package `entry` cannot be empty",
                        path.display(),
                        line_no
                    ));
                }
                entry = Some(PathBuf::from(s));
            }
            ("package" | "build", "opt") => {
                opt = parse_toml_bool(val, path, line_no)?;
            }
            _ => {}
        }
    }

    if !saw_package {
        return Err(format!(
            "{}: missing `[package]` section in manifest",
            path.display()
        ));
    }
    let name = name.ok_or_else(|| {
        format!(
            "{}: missing required `name` field in `[package]`",
            path.display()
        )
    })?;
    let version = version.ok_or_else(|| {
        format!(
            "{}: missing required `version` field in `[package]`",
            path.display()
        )
    })?;

    Ok(ProjectConfig {
        name,
        version,
        entry: entry.unwrap_or_else(|| PathBuf::from("src/main.rt")),
        opt,
        root_dir,
    })
}

/// Walks up parent directories from `start_dir` looking for `rattle.toml`.
pub fn discover_project(start_dir: &Path) -> Option<ProjectConfig> {
    let start = if start_dir.is_file() {
        start_dir.parent()?
    } else {
        start_dir
    };
    let mut current = Some(start);
    while let Some(dir) = current {
        let candidate = dir.join("rattle.toml");
        if candidate.is_file() {
            return load_manifest(&candidate).ok();
        }
        current = dir.parent();
    }
    None
}

/// Scaffolds a new verified Rattle-ARM project under `<parent_dir>/<name>/`.
pub fn scaffold_new_project(parent_dir: &Path, name: &str) -> Result<PathBuf, String> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(format!(
            "invalid project name '{name}': must be non-empty ASCII alphanumeric, '-', or '_'"
        ));
    }

    let root = parent_dir.join(name);
    if root.exists() {
        return Err(format!("destination '{}' already exists", root.display()));
    }

    let src_dir = root.join("src");
    std::fs::create_dir_all(&src_dir)
        .map_err(|e| format!("failed to create '{}': {e}", src_dir.display()))?;

    let manifest = format!(
        "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nentry = \"src/main.rt\"\nopt = false\n"
    );
    write_project_file(&root.join("rattle.toml"), &manifest)?;

    let gitignore = format!("/{name}\n*.o\n*.s\n*.cert.json\n");
    write_project_file(&root.join(".gitignore"), &gitignore)?;

    let math_ext_src = format!(
        "// Verified helper module for {name}.\n\n\
         #[total]\n\
         pub fn bounded_add(a: i64, b: i64, limit: i64) -> i64\n\
         \x20   requires {{ a >= 0 && b >= 0 && limit >= 0 }}\n\
         \x20   ensures {{ result >= 0 && result <= limit }}\n\
         {{\n\
         \x20   let sum = a + b;\n\
         \x20   if sum > limit {{\n\
         \x20       limit\n\
         \x20   }} else {{\n\
         \x20       sum\n\
         \x20   }}\n\
         }}\n\n\
         #[test]\n\
         fn test_bounded_add() {{\n\
         \x20   assert_eq_i64(bounded_add(3, 4, 10), 7);\n\
         \x20   assert_eq_i64(bounded_add(8, 5, 10), 10);\n\
         }}\n"
    );
    write_project_file(&src_dir.join("math_ext.rt"), &math_ext_src)?;

    let main_src = format!(
        "// Entry point for {name}.\n\n\
         mod math_ext;\n\n\
         use std::math::clamp_i64;\n\
         use std::slice::sum_i64;\n\n\
         fn main() {{\n\
         \x20   let data: [i64; 4] = [4, 8, 15, 16];\n\
         \x20   let total = sum_i64(&data);\n\
         \x20   let clamped = clamp_i64(total, 0, 40);\n\
         \x20   let capped = math_ext::bounded_add(clamped, 12, 50);\n\
         \x20   println_i64(total);\n\
         \x20   println_i64(clamped);\n\
         \x20   println_i64(capped);\n\
         }}\n\n\
         #[test]\n\
         fn test_pipeline() {{\n\
         \x20   let data: [i64; 4] = [4, 8, 15, 16];\n\
         \x20   let total = sum_i64(&data);\n\
         \x20   assert_eq_i64(total, 43);\n\
         \x20   assert_eq_i64(clamp_i64(total, 0, 40), 40);\n\
         \x20   assert_eq_i64(math_ext::bounded_add(40, 12, 50), 50);\n\
         }}\n"
    );
    write_project_file(&src_dir.join("main.rt"), &main_src)?;

    Ok(root)
}

fn write_project_file(path: &Path, content: &str) -> Result<(), String> {
    std::fs::write(path, content).map_err(|e| format!("failed to write '{}': {e}", path.display()))
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_string = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
        } else if ch == '"' {
            in_string = true;
        } else if ch == '#' {
            return &line[..idx];
        }
    }
    line
}

fn parse_toml_string(val: &str, path: &Path, line_no: usize) -> Result<String, String> {
    let bytes = val.as_bytes();
    if bytes.len() < 2 || bytes[0] != b'"' || bytes[bytes.len() - 1] != b'"' {
        return Err(format!(
            "{}:{}: expected quoted string value, found `{val}`",
            path.display(),
            line_no
        ));
    }
    let inner = &val[1..val.len() - 1];
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(other) => {
                    return Err(format!(
                        "{}:{}: unsupported escape `\\{other}` in manifest string",
                        path.display(),
                        line_no
                    ));
                }
                None => {
                    return Err(format!(
                        "{}:{}: unterminated escape sequence in manifest string",
                        path.display(),
                        line_no
                    ));
                }
            }
        } else if ch == '"' {
            return Err(format!(
                "{}:{}: unexpected unescaped quote in manifest string",
                path.display(),
                line_no
            ));
        } else {
            out.push(ch);
        }
    }
    Ok(out)
}

fn parse_toml_bool(val: &str, path: &Path, line_no: usize) -> Result<bool, String> {
    match val {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!(
            "{}:{}: expected boolean `true` or `false`, found `{val}`",
            path.display(),
            line_no
        )),
    }
}
