//! No name value is written outside `src/names.rs`: a rename changes one file.
use std::path::Path;

/// The string literals of the program code of `source`: comments and
/// `#[cfg(test)]` items are left out. Each comes with its line and the code
/// just before it.
fn literals(source: &str) -> Vec<(usize, String, String)> {
    let text: Vec<char> = source.chars().collect();
    let mut found = Vec::new();
    let (mut at, mut line, mut depth) = (0, 1, 0usize);
    // The depth at which a `#[cfg(test)]` item began.
    let mut test: Option<usize> = None;
    let mut code = String::new();
    while at < text.len() {
        let c = text[at];
        let next = text.get(at + 1).copied().unwrap_or(' ');
        if c == '/' && next == '/' {
            while at < text.len() && text[at] != '\n' {
                at += 1;
            }
            continue;
        }
        if c == '/' && next == '*' {
            while at + 1 < text.len() && !(text[at] == '*' && text[at + 1] == '/') {
                line += usize::from(text[at] == '\n');
                at += 1;
            }
            at += 2;
            continue;
        }
        let word_before = at > 0 && (text[at - 1].is_alphanumeric() || text[at - 1] == '_');
        let hashes = text[at + 1..].iter().take_while(|&&c| c == '#').count();
        let raw = c == 'r' && !word_before && text.get(at + 1 + hashes) == Some(&'"');
        if c == '"' || raw {
            let start = line;
            let mut value = String::new();
            at += if raw { hashes + 2 } else { 1 };
            while at < text.len() {
                if text[at] == '"'
                    && (!raw || text[at + 1..].iter().take(hashes).all(|&c| c == '#'))
                {
                    at += if raw { hashes + 1 } else { 1 };
                    break;
                }
                if text[at] == '\\' && !raw {
                    value.push(text[at]);
                    at += 1;
                }
                line += usize::from(text[at] == '\n');
                value.push(text[at]);
                at += 1;
            }
            if test.is_none() {
                found.push((start, value, code.trim_end().to_owned()));
            }
            continue;
        }
        // A char literal, so that `'"'` and `'{'` are not read as code.
        if c == '\'' && (next == '\\' || text.get(at + 2) == Some(&'\'')) {
            at += 2;
            while at < text.len() && text[at] != '\'' {
                at += 1;
            }
            at += 1;
            continue;
        }
        line += usize::from(c == '\n');
        code.push(c);
        if code.ends_with("#[cfg(test)]") && test.is_none() {
            test = Some(depth);
        }
        match c {
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if test == Some(depth) {
                    test = None;
                }
            }
            ';' if test == Some(depth) => test = None,
            _ => {}
        }
        at += 1;
    }
    found
}

/// MCP tool names and protocol fields (`hangar_…`, `hangard_protocol`) change
/// where they are defined, with the switch of the names.
fn without_identifiers(value: &str) -> String {
    let mut rest = value.to_lowercase();
    for prefix in ["hangar_", "hangard_"] {
        rest = rest.replace(prefix, "");
    }
    rest
}

fn check(dir: &Path, wrong: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            check(&path, wrong);
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if name == "names.rs" || name.ends_with("_tests.rs") || !name.ends_with(".rs") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        for (line, value, before) in literals(&source) {
            // Thread names are internal and change in Rename 9 (docs/rename.md, 2.7).
            if !before.ends_with(".name(") && without_identifiers(&value).contains("hangar") {
                wrong.push(format!("{}:{line}: {value:?}", path.display()));
            }
        }
    }
}

#[test]
fn the_scan_reads_code_and_skips_comments_and_tests() {
    let source = "// \"no\"\nfn f() { g('\"', \"a\") }\n#[cfg(test)]\nmod t { const X: &str = \"b\"; }\n#[cfg(test)]\nuse x;\nconst Y: &str = r#\"c\"d\"#;";
    let values: Vec<String> = literals(source).into_iter().map(|l| l.1).collect();
    assert_eq!(values, ["a", "c\"d"]);
}

#[test]
fn every_name_value_is_in_the_names_module() {
    let mut wrong = Vec::new();
    check(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut wrong,
    );
    wrong.sort();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
