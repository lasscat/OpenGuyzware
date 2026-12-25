use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::report::format_finding_issue_body;
use super::{AuditSeverity, BugFinding, FindingConfidence};

/// Minimal representation of an existing GitHub issue used for deduplication.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExistingIssue {
    pub number: u64,
    pub title: String,
    pub state: String,
    pub bug_key: Option<String>,
}

/// Controls how findings are filtered and mapped to GitHub issues.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IssueSyncOptions {
    pub min_severity: AuditSeverity,
    pub min_confidence: FindingConfidence,
    pub max_issues: usize,
    pub refile_closed: bool,
    pub labels: Vec<String>,
}

impl Default for IssueSyncOptions {
    fn default() -> Self {
        Self {
            min_severity: AuditSeverity::Warn,
            min_confidence: FindingConfidence::Medium,
            max_issues: 20,
            refile_closed: false,
            labels: vec!["bug".to_string(), "automated-audit".to_string()],
        }
    }
}

/// Decision made by [`plan_issue_sync`] for a single finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IssueSyncDecision {
    Create {
        title: String,
        body: String,
        labels: Vec<String>,
    },
    SkipDuplicate {
        issue_number: u64,
        state: String,
    },
    SkipFiltered {
        reason: String,
    },
    SkipCapped,
}

/// Paired finding and planned GitHub issue action.
#[derive(Debug, Clone)]
pub struct PlannedIssueAction {
    pub bug_key: String,
    pub disc_id: String,
    pub code: String,
    pub screenshot_path: Option<String>,
    pub finding: BugFinding,
    pub decision: IssueSyncDecision,
}

/// Plans deduplicated GitHub issue creations without performing any network I/O.
pub fn plan_issue_sync(
    findings: &[BugFinding],
    existing: &[ExistingIssue],
    opts: &IssueSyncOptions,
) -> Vec<PlannedIssueAction> {
    let mut existing_by_key: BTreeMap<&str, &ExistingIssue> = BTreeMap::new();
    for issue in existing {
        if let Some(ref key) = issue.bug_key {
            // Prefer open issue match over closed if multiple exist.
            let replace = existing_by_key
                .get(key.as_str())
                .is_none_or(|prev| !prev.state.eq_ignore_ascii_case("OPEN"));
            if replace {
                existing_by_key.insert(key.as_str(), issue);
            }
        }
    }

    let mut seen_in_batch = BTreeSet::new();
    let mut planned = Vec::with_capacity(findings.len());
    let mut created_count = 0usize;

    for finding in findings {
        if !seen_in_batch.insert(finding.bug_key.clone()) {
            continue;
        }
        let decision = if finding.severity < opts.min_severity {
            IssueSyncDecision::SkipFiltered {
                reason: format!(
                    "severity {:?} below {:?}",
                    finding.severity, opts.min_severity
                ),
            }
        } else if finding.confidence < opts.min_confidence {
            IssueSyncDecision::SkipFiltered {
                reason: format!(
                    "confidence {:?} below {:?} (pass --include-low-confidence to include)",
                    finding.confidence, opts.min_confidence
                ),
            }
        } else if let Some(prev) = existing_by_key.get(finding.bug_key.as_str()) {
            let is_open = prev.state.eq_ignore_ascii_case("OPEN");
            if is_open || !opts.refile_closed {
                IssueSyncDecision::SkipDuplicate {
                    issue_number: prev.number,
                    state: prev.state.clone(),
                }
            } else if created_count >= opts.max_issues {
                IssueSyncDecision::SkipCapped
            } else {
                created_count += 1;
                let mut body = format_finding_issue_body(finding);
                body.push_str(&format!(
                    "\n> Note: Previously tracked in closed issue #{}.\n",
                    prev.number
                ));
                IssueSyncDecision::Create {
                    title: finding.title.clone(),
                    body,
                    labels: opts.labels.clone(),
                }
            }
        } else if created_count >= opts.max_issues {
            IssueSyncDecision::SkipCapped
        } else {
            created_count += 1;
            IssueSyncDecision::Create {
                title: finding.title.clone(),
                body: format_finding_issue_body(finding),
                labels: opts.labels.clone(),
            }
        };

        planned.push(PlannedIssueAction {
            bug_key: finding.bug_key.clone(),
            disc_id: finding.disc_id.clone(),
            code: finding.code.clone(),
            screenshot_path: finding.screenshot_path.clone(),
            finding: finding.clone(),
            decision,
        });
    }

    planned
}
