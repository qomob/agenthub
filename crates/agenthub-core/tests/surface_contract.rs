//! Surface guards: keep the engine layer clean and the public command surface
//! (Tauri commands + CLI commands) in sync with one generated catalog.
//!
//! - `agenthub-core` must stay free of Tauri and HTTP client dependencies.
//! - Every `#[tauri::command]` must be registered in `generate_handler!`, and
//!   every command body must stay a thin `state.run*` wrapper.
//! - `docs/contract/COMMAND-CATALOG.md` is generated from the source enums and
//!   command attributes; drift fails the test. Regenerate with:
//!   `UPDATE_CONTRACT_CATALOG=1 ./scripts/cargo.sh test -p agenthub-core --test surface_contract`

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("resolve repo root")
}

fn core_crate_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}

const FORBIDDEN_CRATES: &[&str] = &[
    "tauri",
    "tauri-build",
    "reqwest",
    "hyper",
    "ureq",
    "curl",
    "isahc",
    "surf",
    "awc",
];

#[test]
fn core_has_no_tauri_or_http_client_dependency() {
    let manifest = fs::read_to_string(core_crate_dir().join("Cargo.toml")).expect("read core Cargo.toml");
    let mut section = String::new();
    for line in manifest.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = trimmed.to_string();
            continue;
        }
        if !matches!(
            section.as_str(),
            "[dependencies]" | "[dev-dependencies]" | "[build-dependencies]"
        ) {
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let dep_name = trimmed
            .split(['=', '.'])
            .next()
            .unwrap_or("")
            .trim();
        assert!(
            !FORBIDDEN_CRATES.contains(&dep_name),
            "agenthub-core must not depend on `{dep_name}` (found in {section}): \
             the engine is Tauri-free and has no network client"
        );
    }

    let mut files = Vec::new();
    collect_rs_files(&core_crate_dir().join("src"), &mut files);
    assert!(!files.is_empty(), "core src should not be empty");
    for file in files {
        let text = fs::read_to_string(&file).expect("read core source");
        for needle in ["use tauri", "tauri::", "extern crate tauri", "reqwest::", "hyper::", "ureq::"] {
            assert!(
                !text.contains(needle),
                "{} must not reference `{needle}`: the core engine stays Tauri-free and offline",
                file.display()
            );
        }
    }
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir).unwrap_or_else(|err| panic!("read {}: {err}", dir.display()));
    for entry in entries {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

/// Parse Tauri command attribute declarations and their bodies from lib.rs.
/// Returns `(defined names in source order, registered handler names in source
/// order, map of name -> body text)`.
fn parse_tauri_surface(
    source: &str,
) -> (Vec<String>, Vec<String>, Vec<(String, String)>) {
    let lines: Vec<&str> = source.lines().collect();
    let mut defined = Vec::new();
    let mut bodies: Vec<(String, String)> = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        if !lines[index].trim_start().starts_with("#[tauri::command") {
            index += 1;
            continue;
        }
        let attr_index = index;
        let mut fn_index = None;
        let mut name = None;
        let mut cursor = index + 1;
        while cursor < lines.len() {
            let trimmed = lines[cursor].trim();
            if let Some(pos) = trimmed.find("fn ") {
                let prefix = trimmed[..pos].trim();
                if prefix.is_empty() || prefix == "pub" || prefix == "async" || prefix == "pub async" {
                    let rest = &trimmed[pos + 3..];
                    let ident: String = rest
                        .chars()
                        .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
                        .collect();
                    if !ident.is_empty() {
                        name = Some(ident);
                        fn_index = Some(cursor);
                        break;
                    }
                }
            }
            if trimmed.starts_with("fn ") || trimmed.starts_with("pub fn ") {
                break;
            }
            cursor += 1;
        }
        let name = name.unwrap_or_else(|| panic!("command attribute without fn at line {}", attr_index + 1));
        let fn_index = fn_index.expect("fn index");
        defined.push(name.clone());

        // Body spans from the attribute to the next command attribute or `pub fn run`.
        let mut end = fn_index + 1;
        while end < lines.len() {
            let trimmed = lines[end].trim_start();
            if trimmed.starts_with("#[tauri::command") || trimmed.starts_with("pub fn run(") {
                break;
            }
            end += 1;
        }
        bodies.push((name, lines[attr_index..end].join("\n")));
        index = end;
    }

    let marker = "tauri::generate_handler![";
    let start = source
        .find(marker)
        .expect("lib.rs must contain tauri::generate_handler![")
        + marker.len();
    let rest = &source[start..];
    let end = rest.find(']').expect("close generate_handler![");
    let registered: Vec<String> = rest[..end]
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect();
    (defined, registered, bodies)
}

#[test]
fn tauri_commands_are_registered_thin_and_cataloged() {
    let lib_path = repo_root().join("src-tauri/src/lib.rs");
    let source = fs::read_to_string(&lib_path).expect("read src-tauri/src/lib.rs");
    let (defined, registered, bodies) = parse_tauri_surface(&source);

    assert!(!defined.is_empty(), "lib.rs must define tauri commands");
    let defined_set: BTreeSet<&String> = defined.iter().collect();
    let registered_set: BTreeSet<&String> = registered.iter().collect();
    let unregistered: Vec<&String> = defined_set.difference(&registered_set).copied().collect();
    let undefined: Vec<&String> = registered_set.difference(&defined_set).copied().collect();
    assert!(
        unregistered.is_empty() && undefined.is_empty(),
        "Tauri command registration drift: unregistered={unregistered:?}, undefined={undefined:?}"
    );
    assert_eq!(
        defined.len(),
        defined_set.len(),
        "duplicate #[tauri::command] definitions: {defined:?}"
    );
    assert_eq!(
        registered.len(),
        registered_set.len(),
        "duplicate entries in generate_handler!: {registered:?}"
    );
    for (name, body) in &bodies {
        assert!(
            body.contains("state.run"),
            "Tauri command `{name}` must be a thin wrapper calling state.run / run_api / run_api_mut"
        );
    }
    assert!(
        bodies
            .iter()
            .any(|(name, _)| name == "operations_approve")
            && bodies
                .iter()
                .find(|(name, _)| name == "operations_approve")
                .map(|(_, body)| body.contains("CallerRole::Gui"))
                .unwrap_or(false),
        "operations_approve must pass CallerRole::Gui"
    );
    assert!(
        bodies
            .iter()
            .find(|(name, _)| name == "operations_apply_approved")
            .map(|(_, body)| body.contains("CallerRole::Gui"))
            .unwrap_or(false),
        "operations_apply_approved must pass CallerRole::Gui"
    );

    let catalog = render_catalog(&defined, &cli_leaf_commands(&cli_source()));
    check_catalog(&catalog);
}

fn cli_source() -> String {
    fs::read_to_string(repo_root().join("crates/agenthub-cli/src/main.rs"))
        .expect("read crates/agenthub-cli/src/main.rs")
}

/// Remove line/block comments and string literal contents so brace counting
/// and keyword scanning only see real code.
fn strip_code(line: &str, in_block_comment: &mut bool) -> String {
    let mut out = String::with_capacity(line.len());
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    let mut in_string = false;
    let mut escaped = false;
    while i < chars.len() {
        let ch = chars[i];
        if *in_block_comment {
            if ch == '*' && chars.get(i + 1) == Some(&'/') {
                *in_block_comment = false;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            out.push(' ');
            i += 1;
            continue;
        }
        if ch == '/' && chars.get(i + 1) == Some(&'/') {
            break;
        }
        if ch == '/' && chars.get(i + 1) == Some(&'*') {
            *in_block_comment = true;
            i += 2;
            continue;
        }
        if ch == '"' {
            in_string = true;
            out.push(' ');
            i += 1;
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn find_enum_block<'a>(source: &'a str, name: &str) -> &'a str {
    let marker = format!("enum {name} {{");
    let start = source
        .find(&marker)
        .unwrap_or_else(|| panic!("enum {name} not found in source"))
        + marker.len();
    let rest = &source[start..];
    let mut depth = 1i32;
    let mut in_block = false;
    let mut offset = 0usize;
    for line in rest.split_inclusive('\n') {
        let stripped = strip_code(line, &mut in_block);
        depth += stripped.matches('{').count() as i32;
        depth -= stripped.matches('}').count() as i32;
        offset += line.len();
        if depth <= 0 {
            return &rest[..offset - line.len()];
        }
    }
    panic!("enum {name} has unbalanced braces");
}

fn enum_variants(source: &str, name: &str) -> Vec<String> {
    let block = find_enum_block(source, name);
    let mut variants = Vec::new();
    let mut depth = 0i32;
    let mut in_block = false;
    for line in block.lines() {
        let stripped = strip_code(line, &mut in_block);
        let trimmed = stripped.trim();
        if depth == 0 && !trimmed.is_empty() && !trimmed.starts_with("#[") {
            let ident: String = trimmed
                .chars()
                .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
                .collect();
            if ident
                .chars()
                .next()
                .map(|ch| ch.is_ascii_uppercase())
                .unwrap_or(false)
            {
                variants.push(ident);
            }
        }
        depth += stripped.matches('{').count() as i32;
        depth -= stripped.matches('}').count() as i32;
    }
    variants
}

/// Top-level `Commands` variants with the subcommand enum type when the variant
/// carries `#[command(subcommand)] command: XCommand`.
fn top_level_commands(source: &str) -> Vec<(String, Option<String>)> {
    let block = find_enum_block(source, "Commands");
    let mut result: Vec<(String, Option<String>)> = Vec::new();
    let mut depth = 0i32;
    let mut in_block = false;
    let mut current: Option<usize> = None;
    for line in block.lines() {
        let stripped = strip_code(line, &mut in_block);
        let trimmed = stripped.trim();
        if depth == 0 && !trimmed.is_empty() && !trimmed.starts_with("#[") {
            let ident: String = trimmed
                .chars()
                .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
                .collect();
            if ident
                .chars()
                .next()
                .map(|ch| ch.is_ascii_uppercase())
                .unwrap_or(false)
            {
                result.push((ident, None));
                current = Some(result.len() - 1);
            }
        } else if depth > 0 {
            if let Some(index) = current {
                if let Some(rest) = trimmed.strip_prefix("command:") {
                    let ty: String = rest
                        .trim()
                        .trim_end_matches(',')
                        .chars()
                        .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
                        .collect();
                    if !ty.is_empty() {
                        result[index].1 = Some(ty);
                    }
                }
            }
        }
        depth += stripped.matches('{').count() as i32;
        depth -= stripped.matches('}').count() as i32;
        if depth == 0 {
            current = None;
        }
    }
    result
}

fn kebab_case(name: &str) -> String {
    let mut out = String::new();
    for (index, ch) in name.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if index > 0 {
                out.push('-');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

fn cli_leaf_commands(source: &str) -> Vec<String> {
    let mut leaves = Vec::new();
    for (top, sub_enum) in top_level_commands(source) {
        let top_kebab = kebab_case(&top);
        match sub_enum {
            Some(sub_enum) => {
                let subs = enum_variants(source, &sub_enum);
                assert!(!subs.is_empty(), "subcommand enum {sub_enum} has no variants");
                for sub in subs {
                    leaves.push(format!("agenthub {top_kebab} {}", kebab_case(&sub)));
                }
            }
            None => leaves.push(format!("agenthub {top_kebab}")),
        }
    }
    leaves
}

#[test]
fn cli_commands_are_parsed_and_cataloged() {
    let source = cli_source();
    let leaves = cli_leaf_commands(&source);
    let top = top_level_commands(&source);
    assert!(top.len() >= 10, "CLI should expose its top-level commands: {top:?}");
    assert!(leaves.iter().any(|cmd| cmd == "agenthub operations approve"));
    assert!(leaves.iter().any(|cmd| cmd == "agenthub operations apply"));
    assert!(leaves.iter().any(|cmd| cmd == "agenthub mcp serve"));
    assert!(leaves.iter().any(|cmd| cmd == "agenthub collab bootstrap"));
    assert!(leaves.iter().any(|cmd| cmd == "agenthub collab register-mcp"));
    let (defined, _, _) = parse_tauri_surface(
        &fs::read_to_string(repo_root().join("src-tauri/src/lib.rs")).expect("read lib.rs"),
    );
    check_catalog(&render_catalog(&defined, &leaves));
}

fn render_catalog(tauri: &[String], cli: &[String]) -> String {
    let mut out = String::new();
    out.push_str("# 命令面目录（自动生成）\n\n");
    out.push_str("> 由 `crates/agenthub-core/tests/surface_contract.rs` 生成并校验；不要手改。\n");
    out.push_str("> 重新生成：`UPDATE_CONTRACT_CATALOG=1 ./scripts/cargo.sh test -p agenthub-core --test surface_contract`\n\n");
    out.push_str(&format!(
        "## Tauri 命令（`src-tauri/src/lib.rs`，{} 个）\n\n",
        tauri.len()
    ));
    for name in tauri {
        out.push_str(&format!("- `{name}`\n"));
    }
    out.push_str(&format!(
        "\n## CLI 命令（`crates/agenthub-cli/src/main.rs`，{} 个）\n\n",
        cli.len()
    ));
    for name in cli {
        out.push_str(&format!("- `{name}`\n"));
    }
    out
}

fn check_catalog(expected: &str) {
    // Two tests verify the same generated catalog; serialize the read/write so
    // `UPDATE_CONTRACT_CATALOG=1` cannot race with itself.
    static CATALOG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = CATALOG_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let path = repo_root().join("docs/contract/COMMAND-CATALOG.md");
    if std::env::var("UPDATE_CONTRACT_CATALOG").as_deref() == Ok("1") {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create docs/contract");
        }
        fs::write(&path, expected).expect("write COMMAND-CATALOG.md");
        return;
    }
    let actual = fs::read_to_string(&path).unwrap_or_else(|err| {
        panic!(
            "missing {}: {err}\nrun: UPDATE_CONTRACT_CATALOG=1 ./scripts/cargo.sh test -p agenthub-core --test surface_contract",
            path.display()
        )
    });
    assert_eq!(
        actual, expected,
        "{} drifted from the source command surface; regenerate with:\n  UPDATE_CONTRACT_CATALOG=1 ./scripts/cargo.sh test -p agenthub-core --test surface_contract",
        path.display()
    );
}
