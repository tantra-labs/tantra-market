//! Purity guard: `tantra-market-compute` is a pure L1 crate and must not
//! depend on async runtimes, network/DB stacks or upper-tier crates
//! (plan 0026 Phase 1.3).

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
fn no_impure_or_upper_tier_dependencies() {
    for forbidden in [
        "tokio",
        "reqwest",
        "sqlx",
        "axum",
        "tantra-ledger",
        "tantra-agent",
        "tantra-runtime",
        "tantra-exec",
        "tokio-tungstenite",
        "async-trait",
    ] {
        for line in dependencies_section() {
            assert!(
                !line.contains(forbidden),
                "forbidden dependency `{forbidden}`: {line}"
            );
        }
    }
}
