//! Architecture guard: `tantra-market-compute` (L1 pure compute) must not depend on
//! `tantra-ledger` (L1 sibling), `tantra-agent` or `tantra-runtime` (L3)
//! (plan 0026 Phase 0.3).

const MANIFEST: &str = include_str!("../Cargo.toml");

fn dependencies_section() -> Vec<&'static str> {
    let mut in_deps = false;
    let mut lines = Vec::new();
    for line in MANIFEST.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_deps = t == "[dependencies]";
            continue;
        }
        if in_deps && !t.is_empty() && !t.starts_with('#') {
            lines.push(t);
        }
    }
    lines
}

#[test]
fn dependencies_section_is_parsed() {
    assert!(
        dependencies_section()
            .iter()
            .any(|l| l.starts_with("tantra-core"))
    );
}

#[test]
fn no_forbidden_tantra_dependencies() {
    for forbidden in ["tantra-ledger", "tantra-agent", "tantra-runtime"] {
        for line in dependencies_section() {
            assert!(
                !line.contains(forbidden),
                "forbidden dependency `{forbidden}`: {line}"
            );
        }
    }
}
