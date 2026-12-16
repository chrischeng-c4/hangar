//! Shared sort modes, status urgency ranking, and zero-dependency natural sort
//! comparison for workspaces and terminal tabs.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use crate::Status;

/// Ordering mode for the unpinned zone of workspaces or tabs.
///
/// Pinned items always remain at the front in manual order regardless of the
/// active `SortOrder`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortOrder {
    /// User-controlled order (default).
    #[default]
    Manual,
    /// Urgency-first (`Failed > Waiting > Running > Done > Idle`), then natural name.
    Status,
    /// Case-insensitive natural numeric name order (`qa-5 < qa-9 < qa-10 < qa-111`).
    Name,
    /// Most recently active first (`last_active_seq` descending), then natural name.
    Recent,
}

impl SortOrder {
    /// All sort modes in UI menu display order.
    pub const ALL: [Self; 4] = [Self::Manual, Self::Status, Self::Name, Self::Recent];

    /// Whether this order is [`SortOrder::Manual`]. Used by serde
    /// `skip_serializing_if` so default configs omit the field.
    pub fn is_manual(&self) -> bool {
        matches!(self, Self::Manual)
    }

    /// Parses a case-insensitive sort order token (`manual`, `status`, `name`, `recent`).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "manual" => Some(Self::Manual),
            "status" => Some(Self::Status),
            "name" => Some(Self::Name),
            "recent" => Some(Self::Recent),
            _ => None,
        }
    }

    /// Wire / CLI token for this sort order.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Status => "status",
            Self::Name => "name",
            Self::Recent => "recent",
        }
    }

    /// Full UI menu label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Manual => "Manual",
            Self::Status => "Status",
            Self::Name => "Name (A–Z)",
            Self::Recent => "Recent",
        }
    }

    /// Compact pill label for tight headers such as `#tab-list`.
    pub fn short_label(self) -> &'static str {
        match self {
            Self::Manual => "Manual",
            Self::Status => "Status",
            Self::Name => "Name",
            Self::Recent => "Recent",
        }
    }
}

/// Urgency rank for a tab status (`0` is most urgent).
///
/// Order: `Failed` (0) < `Waiting` (1) < `Running` (2) < `Done` (3) < `Idle` (4).
pub fn status_rank(status: Status) -> u8 {
    match status {
        Status::Failed => 0,
        Status::Waiting => 1,
        Status::Running => 2,
        Status::Done => 3,
        Status::Idle => 4,
    }
}

/// Zero-dependency case-insensitive natural numeric string comparison.
///
/// Splits strings on the fly into runs of ASCII digits vs non-digit characters
/// so embedded numbers compare numerically without integer overflow:
/// `qa-5` < `qa-9` < `qa-10` < `qa-25-1.77.0` < `qa-111-1.71.2`.
///
/// Ties that differ only by letter case or leading zeros fall back to a
/// deterministic lexicographical comparison (`a.cmp(b)`) so the ordering is
/// strictly total.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut ai = 0;
    let mut bi = 0;
    let ab = a.as_bytes();
    let bb = b.as_bytes();

    while ai < ab.len() && bi < bb.len() {
        if ab[ai].is_ascii_digit() && bb[bi].is_ascii_digit() {
            let a_start = ai;
            while ai < ab.len() && ab[ai].is_ascii_digit() {
                ai += 1;
            }
            let b_start = bi;
            while bi < bb.len() && bb[bi].is_ascii_digit() {
                bi += 1;
            }
            let a_digits = strip_leading_zeros(&ab[a_start..ai]);
            let b_digits = strip_leading_zeros(&bb[b_start..bi]);
            let ord = a_digits
                .len()
                .cmp(&b_digits.len())
                .then_with(|| a_digits.cmp(b_digits));
            if ord != Ordering::Equal {
                return ord;
            }
        } else {
            let ca = a[ai..].chars().next().expect("non-empty slice");
            let cb = b[bi..].chars().next().expect("non-empty slice");
            let ord = ca.to_lowercase().cmp(cb.to_lowercase());
            if ord != Ordering::Equal {
                return ord;
            }
            ai += ca.len_utf8();
            bi += cb.len_utf8();
        }
    }

    let rem = (ai < ab.len()).cmp(&(bi < bb.len()));
    if rem != Ordering::Equal {
        return rem;
    }

    a.cmp(b)
}

fn strip_leading_zeros(digits: &[u8]) -> &[u8] {
    let first_non_zero = digits
        .iter()
        .position(|&b| b != b'0')
        .unwrap_or(digits.len());
    &digits[first_non_zero..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_cmp_orders_milestone_and_semver_names() {
        let mut names = vec![
            "qa-111-1.71.2",
            "qa-10",
            "qa-25-1.77.0",
            "qa-5",
            "qa-9",
            "qa-25-1.9.0",
        ];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            names,
            vec![
                "qa-5",
                "qa-9",
                "qa-10",
                "qa-25-1.9.0",
                "qa-25-1.77.0",
                "qa-111-1.71.2",
            ]
        );
    }

    #[test]
    fn natural_cmp_is_case_insensitive_with_deterministic_tiebreak() {
        let mut names = vec!["beta", "Alpha", "gamma", "alpha", "BETA"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, vec!["Alpha", "alpha", "BETA", "beta", "gamma"]);
    }

    #[test]
    fn natural_cmp_handles_large_numbers_leading_zeros_and_unicode() {
        // Larger than u128::MAX — must not overflow.
        let huge_a = "job-99999999999999999999999999999999999999999";
        let huge_b = "job-100000000000000000000000000000000000000000";
        assert_eq!(natural_cmp(huge_a, huge_b), Ordering::Less);

        // Leading zeros compare equal numerically, tie-broken lexicographically.
        assert_eq!(natural_cmp("qa-05", "qa-5"), Ordering::Less);
        assert_eq!(natural_cmp("qa-05", "qa-6"), Ordering::Less);
        assert_eq!(natural_cmp("qa-0", "qa-000"), Ordering::Less);

        // Prefix comes before longer string.
        assert_eq!(natural_cmp("api", "api-2"), Ordering::Less);
        assert_eq!(natural_cmp("", "a"), Ordering::Less);
        assert_eq!(natural_cmp("退款-2", "退款-10"), Ordering::Less);
    }

    #[test]
    fn status_rank_follows_urgency_order() {
        assert!(status_rank(Status::Failed) < status_rank(Status::Waiting));
        assert!(status_rank(Status::Waiting) < status_rank(Status::Running));
        assert!(status_rank(Status::Running) < status_rank(Status::Done));
        assert!(status_rank(Status::Done) < status_rank(Status::Idle));
        assert_eq!(status_rank(Status::Failed), 0);
        assert_eq!(status_rank(Status::Idle), 4);
    }

    #[test]
    fn sort_order_parse_as_str_label_and_serde() {
        assert_eq!(SortOrder::default(), SortOrder::Manual);
        assert!(SortOrder::Manual.is_manual());
        assert!(!SortOrder::Status.is_manual());

        for (raw, expected, label) in [
            ("manual", SortOrder::Manual, "Manual"),
            ("STATUS", SortOrder::Status, "Status"),
            (" Name ", SortOrder::Name, "Name (A–Z)"),
            ("recent", SortOrder::Recent, "Recent"),
        ] {
            let parsed = SortOrder::parse(raw).expect("valid sort order");
            assert_eq!(parsed, expected);
            assert_eq!(parsed.label(), label);
            let encoded = serde_json::to_string(&parsed).unwrap();
            assert_eq!(encoded, format!("\"{}\"", parsed.as_str()));
            let decoded: SortOrder = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, parsed);
        }
        assert_eq!(SortOrder::parse(""), None);
        assert_eq!(SortOrder::parse("alpha"), None);
    }
}
