use regex::Captures;
use regex::Regex;
use std::collections::BTreeMap;
use std::sync::LazyLock;

#[must_use]
pub fn normalize_text(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

#[must_use]
pub fn to_lines(text: &str) -> Vec<String> {
    normalize_text(text)
        .split_terminator('\n')
        .map(str::to_owned)
        .collect()
}

#[must_use]
pub fn redact_secrets(text: &str) -> (String, BTreeMap<String, usize>) {
    static KEY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?s)-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY(?: BLOCK)?-----.*?(?:-----END (?:[A-Z0-9]+ )*PRIVATE KEY(?: BLOCK)?-----|\z)").expect("valid PEM regex")
    });
    static PATTERNS: LazyLock<Vec<(&str, Regex)>> = LazyLock::new(|| {
        [
            ("google_api_key", r"\bAIza[0-9A-Za-z\-_]{35}\b"),
            ("subq_api_key", r"\bsk-subq-[A-Za-z0-9_\-]{16,}"),
            (
                "openai_or_anthropic_key",
                r"\bsk-(?:ant-|proj-|live-)?[A-Za-z0-9_\-]{20,}",
            ),
            (
                "github_token",
                r"\b(?:gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{22,})",
            ),
            ("aws_access_key", r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b"),
            ("stripe_key", r"\b(?:sk|rk)_(?:live|test)_[A-Za-z0-9]{16,}"),
            ("slack_token", r"\bxox[abprs]-[A-Za-z0-9\-]{10,}"),
            (
                "slack_webhook",
                r"https://hooks\.slack\.com/services/T[A-Z0-9]+/B[A-Z0-9]+/[A-Za-z0-9]+",
            ),
        ]
        .map(|(kind, p)| (kind, Regex::new(p).expect("valid credential regex")))
        .into()
    });
    let mut counts = BTreeMap::new();
    let mut out = KEY
        .replace_all(text, |c: &Captures| {
            *counts.entry("private_key".into()).or_default() += 1;
            c[0].split('\n')
                .map(|_| "[REDACTED:private_key]")
                .collect::<Vec<_>>()
                .join("\n")
        })
        .into_owned();
    for &(kind, ref pattern) in PATTERNS.iter() {
        if pattern.is_match(&out) {
            out = pattern
                .replace_all(&out, |c: &Captures| {
                    if kind == "openai_or_anthropic_key"
                        && !c[0].bytes().any(|b| b.is_ascii_digit())
                    {
                        return c[0].to_owned();
                    }
                    *counts.entry(kind.to_owned()).or_default() += 1;
                    format!("[REDACTED:{kind}]")
                })
                .into_owned();
        }
    }
    (out, counts)
}

#[test]
fn each_credential_kind_has_a_distinct_marker() {
    for (kind, value) in [
        ("subq_api_key", "sk-subq-abcdefghijklmnop"),
        ("openai_or_anthropic_key", "sk-proj-abcdefghijklmnopqrst1"),
        ("github_token", "github_pat_abcdefghijklmnopqrstuv"),
        ("aws_access_key", "AKIA1234567890123456"),
        ("stripe_key", "rk_test_abcdefghijklmnop"),
        ("slack_token", "xoxb-1234567890"),
        (
            "slack_webhook",
            "https://hooks.slack.com/services/T123/B456/abcdef",
        ),
        ("google_api_key", "AIza12345678901234567890123456789012345"),
    ] {
        let (redacted, counts) = redact_secrets(&format!("before {value} after"));
        assert_eq!(redacted, format!("before [REDACTED:{kind}] after"));
        assert_eq!(counts[kind], 1);
    }
}
