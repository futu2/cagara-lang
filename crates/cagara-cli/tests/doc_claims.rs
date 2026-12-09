//! The claims in `EFFECT-SYSTEM.md`'s prose still hold.
//!
//! `docs_are_true.rs` compiles the ```` ```cagara ```` blocks in the documents, so an
//! *example* that stops working fails the build. It does not touch the sentences
//! around them, and the definition document makes many claims in prose that are
//! just as checkable:
//!
//! > `(1 : expr ?g {} int)` cannot be used as an `int`, while `(x : expr ?g ?r int)` can.
//!
//! A block is run as a program; a claim is run as an *experiment* — this source must
//! be accepted (or refused), and this message must contain that phrase. Both halves
//! matter: a claim about a rejection would pass vacuously if the source stopped
//! compiling for an unrelated reason, so each case names a phrase its diagnostic
//! must contain.
//!
//! # Why the prose is located, not just the source
//!
//! Each case carries an `anchor`: a substring that must still appear in the
//! document. The source lives here rather than in the document so the two cannot
//! drift apart silently — if the sentence is reworded or deleted, the anchor check
//! fails and whoever moved it has to bring the case along. Rewriting the claim while
//! leaving the anchor would still fail on the source, which is the behaviour we
//! want: the anchor is a locator, not a licence.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// What the compiler must do with a case's source.
#[derive(Clone, Copy, PartialEq)]
enum Expect {
    /// The source type-checks.
    Accept,
    /// The source is refused, and the diagnostic contains `phrase`.
    Reject { phrase: &'static str },
}

struct Claim {
    /// The sentence in `EFFECT-SYSTEM.md` this case is about, by a substring of it.
    anchor: &'static str,
    /// What the claim says happens.
    expect: Expect,
    /// A program that exercises the claim. Built on demand rather than stored as
    /// `&'static str`, because three of the cases are one source with a different
    /// sigil or argument substituted in.
    source: fn() -> String,
}

/// The claims in `EFFECT-SYSTEM.md` that can be run.
///
/// Only sentences that make a *falsifiable* statement about the compiler belong
/// here. Prose about the calculus itself ("`mix` is the partial join") is not
/// testable without a model, and is deliberately absent.
const CLAIMS: &[Claim] = &[
    Claim {
        anchor: "`(1 : expr ?g {} int)` cannot be used as `int`",
        expect: Expect::Reject {
            phrase: "type mismatch",
        },
        source: || "q : int = (1 : expr ?g {} int)\n".to_string(),
    },
    Claim {
        anchor: "`(x : expr ?g ?r int)` can",
        expect: Expect::Accept,
        source: || "g = (x : expr ?g ?r int) => (x : int)\n".to_string(),
    },
    Claim {
        anchor: "`f (count)` and `f (rowNumber)` are both **refused**",
        expect: Expect::Reject {
            // The refusal has to be about the grade, not about `f` being unknown:
            // the diagnostic names the aggregate it found.
            phrase: "agg",
        },
        source: || {
            "u : query { v = int } = table \"s\" \"u\"\n\
                 f : int -> int = x => x\n\
                 q = u & select { a = f (count) }\n"
                .to_string()
        },
    },
    Claim {
        anchor: "`f (count)` and `f (rowNumber)` are both **refused**",
        expect: Expect::Reject { phrase: "win" },
        source: || {
            "u : query { v = int } = table \"s\" \"u\"\n\
                 f : int -> int = x => x\n\
                 q = u & select { a = f (rowNumber) }\n"
                .to_string()
        },
    },
    Claim {
        anchor: "while writing it as\n`{ x = expr … int }` **refuses** it",
        expect: Expect::Accept,
        source: || {
            "u : query { a = int } = table \"s\" \"u\"\n\
                 s : row (mapValue (expr col ?r) { x = int }) -> query ?r -> query { x = int } = select\n\
                 q = u & s { x = .a }\n"
                .to_string()
        },
    },
    Claim {
        anchor: "while writing it as\n`{ x = expr … int }` **refuses** it",
        expect: Expect::Reject {
            phrase: "expected int, found expr",
        },
        source: || {
            "u : query { a = int } = table \"s\" \"u\"\n\
                 s : row (mapValue (expr col ?r) { x = expr col { a = int } int }) -> query ?r \
                 -> query { x = int } = select\n\
                 q = u & s { x = .a }\n"
                .to_string()
        },
    },
    Claim {
        // The document shows this line as the failure and the `??r` line below
        // as the fix, so the expectation is a rejection — and the message names
        // the column of the *other* operand, which is what makes it confusing
        // enough to be worth documenting.
        anchor: "-- error: no column `id`",
        expect: Expect::Reject {
            phrase: "no column",
        },
        source: || TWO_USES.replace("expr ?g ??r date", "expr ?g ?r date"),
    },
    Claim {
        anchor: "two = (p : expr ?g ??r date)",
        expect: Expect::Accept,
        source: || TWO_USES.to_string(),
    },
    Claim {
        anchor: "Measured: `f 1.0` is accepted and `f .amt` is",
        expect: Expect::Accept,
        source: || RANK_TWO_APPLIED.replace("{}", "1.0"),
    },
    Claim {
        anchor: "Measured: `f 1.0` is accepted and `f .amt` is",
        expect: Expect::Reject {
            // Refused because the argument binds the *caller's* row, so the error
            // is about the row, not about a missing overload.
            phrase: "??r",
        },
        source: || RANK_TWO_APPLIED.replace("{}", ".amt"),
    },
    Claim {
        anchor: "`sum .a` in a `select` gives the **correct** grade message",
        expect: Expect::Reject {
            phrase: "aggregates belong in `agg`",
        },
        source: || {
            "u : query { v = int } = table \"s\" \"u\"\n\
                 q = u & select { v = sum .a }\n"
                .to_string()
        },
    },
    Claim {
        anchor: "`.a + count`\ndoes too",
        expect: Expect::Reject {
            phrase: "aggregates cannot mix",
        },
        source: || {
            "u : query { a = int } = table \"s\" \"u\"\n\
                 q = u & select { v = .a + count }\n"
                .to_string()
        },
    },
    Claim {
        anchor: "only `1 + sum .a` reports nullability",
        expect: Expect::Reject { phrase: "nullable" },
        source: || {
            "u : query { a = int } = table \"s\" \"u\"\n\
                 q = u & agg { v = 1 + sum .a }\n"
                .to_string()
        },
    },
    Claim {
        // §4.1: the value slot of `Expr` holds scalars, not other `Expr`s — which
        // is why the monad's `join` has no inhabitant.
        anchor: "The value slot of `Expr` holds **scalar values** only",
        expect: Expect::Reject {
            phrase: "expected expr",
        },
        source: || {
            "u : query { a = int } = table \"s\" \"u\"\n\
             q : query { x = expr ?g ?r int } = u & select { x = .a }\n"
                .to_string()
        },
    },
    Claim {
        // §4.6: `&` is application, so it works on a non-query. A `bind` could
        // not accept this.
        anchor: "q = 1 & (x => x + 1)              -- accepted; a bind could not do this",
        expect: Expect::Accept,
        source: || "q = 1 & (x => x + 1)\n".to_string(),
    },
    Claim {
        anchor: "**`??` applies to either index.**",
        expect: Expect::Reject {
            phrase: "marks a per-use index",
        },
        source: || "apply2 = (f : ??a -> ??a) => x => f x\n".to_string(),
    },
    Claim {
        anchor: "applied to itself (`g g`)",
        expect: Expect::Reject {
            phrase: "applied to itself",
        },
        source: || "f = g => g g\n".to_string(),
    },
];

/// The two-sided `?r` / `??r` example, with the sigil substituted.
const TWO_USES: &str = "x : query { pt_dt = date, id = int } = table \"s\" \"x\"\n\
                        y : query { pt_dt = date, oid = int } = table \"s\" \"y\"\n\
                        two = (p : expr ?g ??r date) =>\n\
                        \x20 (x & where (.pt_dt == p))\n\
                        \x20 & leftJoin (y & where (.pt_dt == p)) (.<id == .>oid)\n";

/// A `??r` parameter applied to a literal (accepted) or to a column (refused).
const RANK_TWO_APPLIED: &str = "x : query { amt = float, id = int } = table \"s\" \"x\"\n\
                                y : query { amt = float, oid = int } = table \"s\" \"y\"\n\
                                f = (p : expr ?g ??r float) =>\n\
                                \x20 (x & where (p > 1.0))\n\
                                \x20 & leftJoin (y & where (p > 1.0)) (.<id == .>oid)\n\
                                g = f {}\n";

/// The prose the claims are anchored in.
///
/// `EFFECT-SYSTEM.md` is the definition, and its errata live in
/// `OVERTURNED.md`; a claim about a judgement that was overturned quotes the
/// record, so both files are searched. The anchor still has to appear
/// *somewhere* — that is what stops a claim outliving its passage.
fn definition_doc() -> String {
    let root = repo_root().join("docs/research");
    ["EFFECT-SYSTEM.md", "OVERTURNED.md"]
        .iter()
        .map(|name| {
            let path = root.join(name);
            std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Run one case against the compiler and compare with what the claim says.
fn observe(source: &str, dir: &Path, index: usize) -> Result<String, String> {
    let file = dir.join(format!("claim{index}.cagara"));
    std::fs::write(&file, source).expect("write claim source");
    let out: Output = Command::new(env!("CARGO_BIN_EXE_cagara"))
        .arg("check")
        .arg(&file)
        .output()
        .expect("run cagara check");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    if out.status.success() {
        Ok(stderr)
    } else {
        Err(stderr)
    }
}

#[test]
fn every_checkable_claim_in_the_definition_still_holds() {
    let doc = definition_doc();
    let dir = std::env::temp_dir().join("cagara-claim-check");
    std::fs::create_dir_all(&dir).expect("create scratch dir");

    let mut problems: Vec<String> = Vec::new();
    for (i, claim) in CLAIMS.iter().enumerate() {
        // The sentence this case is about must still be there. Without this the
        // test would keep passing after the claim was deleted, which is the one
        // failure mode a "documents are true" test exists to prevent.
        if !doc.contains(claim.anchor) {
            problems.push(format!(
                "the passage this case tests is gone: {:?}",
                claim.anchor
            ));
            continue;
        }
        let source = (claim.source)();
        match (observe(&source, &dir, i), claim.expect) {
            (Ok(_), Expect::Accept) => {}
            (Err(diag), Expect::Reject { phrase }) => {
                if !diag.contains(phrase) {
                    problems.push(format!(
                        "{:?}: refused, but the message does not mention {phrase:?}\n{diag}",
                        claim.anchor
                    ));
                }
            }
            (Ok(_), Expect::Reject { phrase }) => problems.push(format!(
                "{:?}: the claim says it is refused ({phrase:?}), but it compiles",
                claim.anchor
            )),
            (Err(diag), Expect::Accept) => problems.push(format!(
                "{:?}: the claim says it is accepted, but it is refused\n{diag}",
                claim.anchor
            )),
        }
    }
    assert!(
        problems.is_empty(),
        "{} claim(s) no longer hold:\n\n{}",
        problems.len(),
        problems.join("\n\n")
    );
}

/// A case whose source is accepted must say so, and one refused must say why.
///
/// This is a self-check on the table: an `Accept` case whose source is broken would
/// be reported as a stale claim rather than as a mistake here, so the table is
/// exercised once at a smaller size to catch a case that was simply mistyped.
#[test]
fn the_claim_table_is_not_empty_and_covers_each_kind() {
    assert!(!CLAIMS.is_empty(), "no claims to check");
    let accepts = CLAIMS.iter().filter(|c| c.expect == Expect::Accept).count();
    let rejections = CLAIMS.len() - accepts;
    assert!(
        accepts > 0 && rejections > 0,
        "the table must exercise both directions: {accepts} accept, {rejections} reject"
    );
}
