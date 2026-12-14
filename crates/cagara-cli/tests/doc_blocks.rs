//! The reference documents, compiled.
//!
//! `CAGARA.md` and the README both show complete programs. A prose reference
//! can drift from the compiler silently; a *compiled* one cannot. These tests
//! extract the tagged blocks and run the real binary over each one, so a stale
//! example fails CI rather than a reader.
//!
//! The tests are deliberately about the binary's exit code, and for the
//! README also about the SQL it prints: the blocks are examples of valid
//! programs, and a block whose SQL no longer matches the prose is just as
//! stale as one that does not compile.

use std::path::Path;
use std::process::{Command, Output};

/// Every ```` ```cagara ```` block in `src`, in document order.
///
/// The fence is matched at line starts, and the closing fence is the next line
/// that starts with three backticks. That is enough for these files: no example
/// contains a nested fence.
fn cagara_blocks(src: &str) -> Vec<String> {
    fenced_blocks(src, "cagara")
}

/// Every ```` ```sql ```` block in `src`, in document order.
fn sql_blocks(src: &str) -> Vec<String> {
    fenced_blocks(src, "sql")
}

fn fenced_blocks(src: &str, language: &str) -> Vec<String> {
    let open = format!("```{language}");
    let mut blocks = Vec::new();
    let mut current: Option<Vec<&str>> = None;
    for line in src.lines() {
        match current.as_mut() {
            Some(body) if line.starts_with("```") => {
                blocks.push(body.join("\n"));
                current = None;
            }
            Some(body) => body.push(line),
            None if line == open => current = Some(Vec::new()),
            None => {}
        }
    }
    assert!(
        current.is_none(),
        "a ```{language} block is unterminated in the source"
    );
    blocks
}

use cagara_testkit::repo_root;

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

/// Compile every block as its own file, with a message naming the document and
/// block so a failure is actionable.
fn compile_blocks(label: &str, blocks: &[String]) {
    let dir = tempfile::Builder::new()
        .prefix("cagara-doc-blocks-")
        .tempdir()
        .expect("create temp dir");
    provision_data(dir.path());

    for (i, block) in blocks.iter().enumerate() {
        let file = dir.path().join(format!("block-{i:02}.cagara"));
        std::fs::write(&file, block).expect("write block");
        let out = run_block(&file, block);
        assert!(
            out.status.success(),
            "{label} block {} does not compile:\n{}\n--- source ---\n{}",
            i + 1,
            String::from_utf8_lossy(&out.stderr),
            block
        );
    }
}

/// Copy the tiny data files a documented example reads into the scratch
/// directory it is compiled in.
///
/// A block is compiled from a temporary directory, so `csv "data/ids.csv"` in
/// `CAGARA.md` needs the file beside it. The fixtures live under
/// `tests/doc-data`, with their directory shape, so an example can name a path
/// the way a project would.
fn provision_data(dir: &Path) {
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).expect("create data directory");
        for entry in std::fs::read_dir(from).expect("read doc-data") {
            let entry = entry.expect("read doc-data entry");
            let target = to.join(entry.file_name());
            if entry.file_type().expect("file type").is_dir() {
                copy(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), &target).expect("copy data fixture");
            }
        }
    }
    copy(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/doc-data"),
        dir,
    );
}

fn run(file: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cagara"))
        .arg(file)
        .output()
        .expect("run cagara")
}

/// Compile a documented block, in bind mode when it uses a parameter.
///
/// A `(param "name" : t)` example has no values until a run supplies them, so it
/// is checked in the mode that leaves them to the host. That still compiles the
/// whole program — the relation, the ascription, the SQL — and a dialect with
/// numbered placeholders is named because bind mode refuses the positional-only
/// ANSI spelling.
fn run_block(file: &Path, block: &str) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cagara"));
    command.arg(file);
    if block.contains("(param ") {
        command.args(["--bind", "--dialect", "postgres"]);
    }
    command.output().expect("run cagara")
}

/// Whitespace-insensitive SQL comparison: the README breaks the statement over
/// several lines, and the compiler prints it on one.
fn squash(sql: &str) -> String {
    sql.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn every_cagara_block_in_the_agent_reference_compiles() {
    let path = repo_root(env!("CARGO_MANIFEST_DIR")).join("CAGARA.md");
    let src = read(&path);
    let blocks = cagara_blocks(&src);
    assert!(
        blocks.len() >= 30,
        "expected many examples in {}, found {}",
        path.display(),
        blocks.len()
    );
    compile_blocks("CAGARA.md", &blocks);
}

#[test]
fn the_readme_example_compiles_and_matches_its_sql() {
    let src = read(&repo_root(env!("CARGO_MANIFEST_DIR")).join("README.md"));
    let blocks = cagara_blocks(&src);
    assert_eq!(
        blocks.len(),
        1,
        "the README should show exactly one complete program"
    );
    compile_blocks("README.md", &blocks);

    // Write the one block and compare the compiler's statement with the SQL
    // the README promises. The banner is not part of the statement.
    let dir = tempfile::Builder::new()
        .prefix("cagara-readme-")
        .tempdir()
        .expect("create temp dir");
    provision_data(dir.path());
    let file = dir.path().join("readme.cagara");
    std::fs::write(&file, &blocks[0]).expect("write README example");
    let out = run(&file);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let actual = stdout
        .lines()
        .skip_while(|line| line.starts_with("--"))
        .collect::<Vec<_>>()
        .join("\n");
    let expected = sql_blocks(&src)
        .into_iter()
        .next()
        .expect("the README should show the SQL it produces");
    assert_eq!(
        squash(&actual),
        squash(&expected),
        "README SQL is stale; the compiler now prints:\n{stdout}"
    );
}

/// Every place that names the version must agree with the binary.
///
/// The release workflow checks the tag against `Cargo.toml` and the VS Code
/// package only. These files are copied into releases or read by users, so a
/// stale number is visible even though no build fails.
#[test]
fn version_references_agree() {
    let version = env!("CARGO_PKG_VERSION");
    let root = repo_root(env!("CARGO_MANIFEST_DIR"));

    let flake = read(&root.join("flake.nix"));
    assert!(
        flake.contains(&format!("version = \"{version}\";")),
        "flake.nix does not name version {version}"
    );

    let cagara = read(&root.join("CAGARA.md"));
    assert!(
        cagara.contains(&format!("**Version {version}.**")),
        "CAGARA.md does not name version {version}"
    );
    assert!(
        cagara.contains(&format!("You are writing Cagara {version}.")),
        "the CAGARA.md prompt skeleton does not name version {version}"
    );

    let package = read(&root.join("editors/vscode/package.json"));
    assert!(
        package.contains(&format!("\"version\": \"{version}\"")),
        "the VS Code package does not name version {version}"
    );

    let vscode_readme = read(&root.join("editors/vscode/README.md"));
    let named = vscode_readme
        .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_')))
        .filter(|token| token.starts_with("cagara-vscode-v"));
    let mut count = 0;
    let expected = format!("cagara-vscode-v{version}");
    for token in named {
        count += 1;
        let rest = token.strip_prefix(&expected).unwrap_or(token);
        assert!(
            rest.is_empty() || rest.starts_with('.') || rest.starts_with('-'),
            "the VS Code README names {token}, not version {version}"
        );
    }
    assert!(
        count > 0,
        "the VS Code README should name at least one release package"
    );
}

/// Two small unit checks keep the extractor itself from silently returning
/// nothing (which would make the tests above vacuous).
#[test]
fn block_extraction_finds_only_tagged_blocks() {
    let src = "```text\nnot cagara\n```\n\n```cagara\nmain = 1\n```\n";
    assert_eq!(cagara_blocks(src), vec!["main = 1".to_string()]);
}

#[test]
fn block_extraction_rejects_an_unterminated_block() {
    let src = "```cagara\nmain = 1\n";
    let result = std::panic::catch_unwind(|| cagara_blocks(src));
    assert!(result.is_err(), "an unterminated block must be reported");
}

/// Every name in the reference's prelude catalog exists in the prelude.
///
/// The catalog is written by hand and the prelude is code, so the two drift the
/// only way hand-written lists do: a name is deleted or renamed and its line
/// stays. That happened twice — `sumFilter` and `avgOver` outlived the helpers
/// they named — and a reader who trusts the catalog would write a query the
/// compiler rejects. One direction is checked: the catalog is a *summary* and
/// need not list every definition, but nothing it lists may be missing.
#[test]
fn every_name_in_the_catalog_exists_in_the_prelude() {
    use std::collections::BTreeSet;

    // The prelude's names, from the same command a reader would run.
    let out = Command::new(env!("CARGO_BIN_EXE_cagara"))
        .args(["doc", "--prelude"])
        .output()
        .expect("run cagara doc --prelude");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc = String::from_utf8_lossy(&out.stdout).into_owned();
    let prelude: BTreeSet<String> = doc
        .lines()
        .filter_map(|l| l.strip_prefix("## `"))
        .filter_map(|l| l.strip_suffix('`'))
        .map(str::to_string)
        .collect();
    assert!(prelude.len() > 100, "the prelude listing looks empty");

    // The catalog: every `name :` line inside the `text` blocks of §7.
    let src = read(&repo_root(env!("CARGO_MANIFEST_DIR")).join("CAGARA.md"));
    let start = src
        .find("## 7. Prelude catalog")
        .expect("CAGARA.md has the catalog");
    let end = src[start..]
        .find("\n## 8.")
        .map(|i| start + i)
        .expect("the catalog ends at §8");
    let mut documented: BTreeSet<String> = BTreeSet::new();
    for block in fenced_blocks(&src[start..end], "text") {
        for line in block.lines() {
            let Some((lhs, _)) = line.split_once(':') else {
                continue;
            };
            // A signature line names one or more functions before the colon;
            // anything with a brace, bracket or arrow on the left is a value
            // sketch (`{ partition = … }`), not a name.
            if lhs.contains(['{', '}', '[', ']', '=', '>', '#']) {
                continue;
            }
            for name in lhs.split_whitespace() {
                let ok = name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '\'')
                    && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_');
                if ok {
                    documented.insert(name.to_string());
                }
            }
        }
    }
    assert!(
        documented.len() > 50,
        "the catalog looks empty: {documented:?}"
    );

    let missing: Vec<&String> = documented.difference(&prelude).collect();
    assert!(
        missing.is_empty(),
        "CAGARA.md catalog names that the prelude does not define: {missing:?}"
    );
}

/// The toolchain the build is pinned to, and the one every workflow installs,
/// are the same version.
///
/// `rust-toolchain.toml` pins a version rather than `stable` because a new
/// stable can ship a lint the code has never had to satisfy: `cargo clippy`
/// passed locally on 1.99.1 and failed on CI's 1.100.0, which added a
/// `needless_range_loop` case. A pinned file only helps if the workflows
/// install *that* version — a workflow step that installs a toolchain cannot
/// read the file itself, so it names the version, and this keeps the two from
/// drifting apart.
#[test]
fn the_toolchain_pin_agrees_with_every_workflow() {
    let root = repo_root(env!("CARGO_MANIFEST_DIR"));
    let pin = read(&root.join("rust-toolchain.toml"));
    let pin = pin
        .lines()
        .find_map(|l| l.strip_prefix("channel = \""))
        .and_then(|l| l.strip_suffix('"'))
        .expect("rust-toolchain.toml names a channel");
    assert_ne!(pin, "stable", "the toolchain must be pinned to a version");
    for workflow in ["ci.yml", "release.yml"] {
        let text = read(&root.join(".github/workflows").join(workflow));
        assert!(
            text.contains(&format!("toolchain: \"{pin}\"")),
            "{workflow} does not install toolchain {pin}, which rust-toolchain.toml pins"
        );
        assert!(
            !text.contains("dtolnay/rust-toolchain@stable"),
            "{workflow} still asks for `stable`, which ignores the pin"
        );
    }
}
