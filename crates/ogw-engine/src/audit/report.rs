use super::{
    AuditBatchReport, BugFinding, FindingLocation, BUG_KEY_MARKER_PREFIX, BUG_KEY_MARKER_SUFFIX,
};

/// Redacts local filesystem paths and control characters so generated reports and
/// GitHub issues stay clean-room compliant and never leak local user directories.
pub fn sanitize_for_issue(input: &str) -> String {
    let mut cleaned = String::with_capacity(input.len().min(256));
    for word in input.split_whitespace() {
        if !cleaned.is_empty() {
            cleaned.push(' ');
        }
        if looks_like_local_path(word) {
            cleaned.push_str("<local-path>");
        } else {
            for ch in word.chars() {
                if !ch.is_control() {
                    cleaned.push(ch);
                }
            }
        }
    }
    if cleaned.chars().count() > 240 {
        let truncated: String = cleaned.chars().take(237).collect();
        format!("{truncated}...")
    } else {
        cleaned
    }
}

fn looks_like_local_path(token: &str) -> bool {
    let t = token.trim_matches(|c| matches!(c, '"' | '\'' | '(' | ')' | ',' | ';' | '`'));
    const UNIX_PREFIXES: &[&str] = &[
        "/Users/",
        "/Volumes/",
        "/home/",
        "/tmp/",
        "/var/",
        "/private/",
        "/opt/",
        "/mnt/",
    ];
    if UNIX_PREFIXES.iter().any(|p| t.starts_with(p)) {
        return true;
    }
    // Windows drive paths like C:\Users\... or D:/Games/...
    let bytes = t.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

pub(super) fn build_finding_title(
    disc_id: &str,
    code: &str,
    signature: &str,
    sanitized: &str,
) -> String {
    let detail = match code {
        "unhandled_op" => sanitized.to_string(),
        "blank_dialogue" => "Dialogue rendered without visible background or CG".into(),
        "empty_dialogue" => "Dialogue line has no visible text".into(),
        "stuck_loop" => format!("Stuck scene loop ({signature})"),
        "infinite_cycle" => format!("Repeated PC cycle ({signature})"),
        "save_roundtrip_mismatch" => "Save/Load snapshot roundtrip mismatch".into(),
        "flowchart_empty" => "Route flowchart extracted 0 nodes".into(),
        _ => {
            if signature.len() <= 80 {
                format!("{code}: {signature}")
            } else {
                let short: String = signature.chars().take(77).collect();
                format!("{code}: {short}...")
            }
        }
    };
    let full = format!("[Audit][{disc_id}] {detail}");
    if full.chars().count() > 110 {
        let cut: String = full.chars().take(107).collect();
        format!("{cut}...")
    } else {
        full
    }
}

pub(super) fn build_repro_command(loc: &FindingLocation) -> String {
    if loc.script_stem.is_empty() || loc.script_stem.starts_with('<') {
        "cargo run --release -p ogw-cli -- diagnose <path-to-iso>".to_string()
    } else {
        format!(
            "cargo run --release -p ogw-cli -- diagnose <path-to-iso> --script {} --steps 200 --trace-vm",
            loc.script_stem
        )
    }
}

/// Extracts an embedded `ogw-bug-key` marker from an existing GitHub issue body.
pub fn extract_bug_key_from_issue_body(body: &str) -> Option<&str> {
    let start = body.find(BUG_KEY_MARKER_PREFIX)? + BUG_KEY_MARKER_PREFIX.len();
    let rest = &body[start..];
    let end = rest.find(BUG_KEY_MARKER_SUFFIX)?;
    let key = rest[..end].trim();
    if key.is_empty() {
        None
    } else {
        Some(key)
    }
}

/// Formats a clean-room-compliant GitHub issue body for a [`BugFinding`], optionally
/// embedding a hosted screenshot URL when available.
pub fn format_finding_issue_body(finding: &BugFinding) -> String {
    format_finding_issue_body_with_image(finding, finding.screenshot_url.as_deref())
}

/// Same as [`format_finding_issue_body`], allowing the caller to supply an uploaded image URL.
pub fn format_finding_issue_body_with_image(
    finding: &BugFinding,
    image_url: Option<&str>,
) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let game_label = match &finding.game_title {
        Some(title) => format!("{title} (`{}` — `{}`)", finding.disc_id, finding.generation),
        None => format!("`{}` (`{}`)", finding.disc_id, finding.generation),
    };

    writeln!(out, "### Automated Audit Finding").unwrap();
    writeln!(out).unwrap();
    writeln!(out, "| Field | Value |").unwrap();
    writeln!(out, "| :--- | :--- |").unwrap();
    writeln!(out, "| **Game** | {game_label} |").unwrap();
    writeln!(
        out,
        "| **Severity / Confidence** | `{:?}` / `{:?}` |",
        finding.severity, finding.confidence
    )
    .unwrap();
    writeln!(
        out,
        "| **Category / Code** | `{:?}` / `{}` |",
        finding.category, finding.code
    )
    .unwrap();
    writeln!(out, "| **Occurrences** | {} |", finding.occurrences).unwrap();
    writeln!(out, "| **Bug Key** | `{}` |", finding.bug_key).unwrap();
    writeln!(out).unwrap();

    if let Some(url) = image_url.filter(|u| !u.is_empty()) {
        writeln!(out, "### Screenshot").unwrap();
        writeln!(
            out,
            "![Audit screenshot ({} — {})]({url})",
            finding.disc_id, finding.code
        )
        .unwrap();
        writeln!(out).unwrap();
    }

    writeln!(out, "### Summary").unwrap();
    writeln!(out, "{}", finding.summary).unwrap();
    writeln!(out).unwrap();

    if finding.sample_messages.len() > 1 {
        writeln!(out, "### Sample Diagnostic Messages").unwrap();
        for msg in &finding.sample_messages {
            writeln!(out, "- `{msg}`").unwrap();
        }
        writeln!(out).unwrap();
    }

    if !finding.samples.is_empty() {
        writeln!(out, "### Sample Locations").unwrap();
        for loc in &finding.samples {
            if loc.choice_path.is_empty() {
                writeln!(
                    out,
                    "- `{}#{}` PC `{}`",
                    loc.script_stem, loc.script_id, loc.pc
                )
                .unwrap();
            } else {
                writeln!(
                    out,
                    "- `{}#{}` PC `{}` (choices: `{:?}`)",
                    loc.script_stem, loc.script_id, loc.pc, loc.choice_path
                )
                .unwrap();
            }
        }
        writeln!(out).unwrap();
    }

    if !finding.affected_scripts.is_empty() {
        let shown: Vec<&str> = finding
            .affected_scripts
            .iter()
            .take(15)
            .map(String::as_str)
            .collect();
        let extra = finding.affected_scripts.len().saturating_sub(shown.len());
        writeln!(
            out,
            "### Affected Scripts ({})",
            finding.affected_scripts.len()
        )
        .unwrap();
        if extra > 0 {
            writeln!(out, "`{}` (+{extra} more)", shown.join("`, `")).unwrap();
        } else {
            writeln!(out, "`{}`", shown.join("`, `")).unwrap();
        }
        writeln!(out).unwrap();
    }

    if !finding.sample_trace.is_empty() {
        writeln!(out, "### Compact VM Trace (Before First Occurrence)").unwrap();
        writeln!(out, "```text").unwrap();
        for line in &finding.sample_trace {
            writeln!(out, "{line}").unwrap();
        }
        writeln!(out, "```").unwrap();
        writeln!(out).unwrap();
    }

    writeln!(out, "### Reproduction").unwrap();
    writeln!(out, "```bash").unwrap();
    writeln!(out, "{}", finding.repro_command).unwrap();
    writeln!(out, "```").unwrap();
    writeln!(out).unwrap();
    writeln!(
        out,
        "> Generated automatically by `ogw-cli audit`. Contains structural metadata only (no copyrighted assets or dialogue)."
    )
    .unwrap();
    writeln!(
        out,
        "{}{}{}",
        BUG_KEY_MARKER_PREFIX, finding.bug_key, BUG_KEY_MARKER_SUFFIX
    )
    .unwrap();

    out
}

/// Formats a human-readable Markdown local triage report for an [`AuditBatchReport`].
pub fn format_batch_markdown(report: &AuditBatchReport) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    writeln!(out, "# OpenGuyzware Automated Bug Audit Report").unwrap();
    writeln!(out).unwrap();
    writeln!(out, "- **Games audited:** {}", report.games.len()).unwrap();
    writeln!(
        out,
        "- **Unique findings:** {} ({} errors, {} warnings; {} high-confidence)",
        report.total_findings,
        report.error_findings,
        report.warning_findings,
        report.high_confidence_findings
    )
    .unwrap();
    if !report.skipped_archives.is_empty() {
        writeln!(
            out,
            "- **Skipped compressed archives (extract to `.iso` to audit):** {}",
            report.skipped_archives.len()
        )
        .unwrap();
    }
    writeln!(out).unwrap();

    writeln!(out, "## Per-Game Summary").unwrap();
    writeln!(out).unwrap();
    writeln!(
        out,
        "| Disc ID | Title | Gen | Scripts Crawled | Branches | Yields | Findings | Save RT | Duration |"
    )
    .unwrap();
    writeln!(
        out,
        "| :--- | :--- | :--- | ---: | ---: | ---: | ---: | :---: | ---: |"
    )
    .unwrap();
    for g in &report.games {
        let title = g.game_title.as_deref().unwrap_or(&g.source_label);
        let save_rt = if !g.save_roundtrip_checked {
            "—"
        } else if g.save_roundtrip_ok {
            "OK"
        } else {
            "FAIL"
        };
        writeln!(
            out,
            "| `{}` | {} | `{}` | {}/{} | {} | {} | {} | {} | {} ms |",
            g.disc_id,
            title,
            g.generation,
            g.scripts_crawled,
            g.scripts_total,
            g.branches_explored,
            g.total_yields,
            g.findings.len(),
            save_rt,
            g.duration_ms
        )
        .unwrap();
    }
    writeln!(out).unwrap();

    if !report.load_errors.is_empty() {
        writeln!(out, "## Load Errors").unwrap();
        for err in &report.load_errors {
            writeln!(out, "- {err}").unwrap();
        }
        writeln!(out).unwrap();
    }

    writeln!(out, "## Flagged Issues").unwrap();
    writeln!(out).unwrap();
    if report.total_findings == 0 {
        writeln!(
            out,
            "No anomalies flagged under the current filter settings."
        )
        .unwrap();
    } else {
        for g in &report.games {
            if g.findings.is_empty() {
                continue;
            }
            let title = g.game_title.as_deref().unwrap_or(&g.source_label);
            writeln!(out, "### {} (`{}` — `{}`)", title, g.disc_id, g.generation).unwrap();
            writeln!(out).unwrap();
            for f in &g.findings {
                writeln!(
                    out,
                    "- **[{:?} / {:?} / {:?}]** `{}` — {} (`{}×`, key `{}`)",
                    f.severity,
                    f.confidence,
                    f.category,
                    f.code,
                    f.summary,
                    f.occurrences,
                    f.bug_key
                )
                .unwrap();
                if let Some(first) = f.samples.first() {
                    writeln!(
                        out,
                        "  - First seen: `{}#{}` PC `{}` | Repro: `{}`",
                        first.script_stem, first.script_id, first.pc, f.repro_command
                    )
                    .unwrap();
                }
                if let Some(ref img) = f.screenshot_path {
                    writeln!(out, "  - Screenshot: `({img})`").unwrap();
                    writeln!(out, "  - ![Screenshot ({} — {})]({img})", f.disc_id, f.code).unwrap();
                }
            }
            writeln!(out).unwrap();
        }
    }

    out
}
