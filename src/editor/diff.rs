//! Line-based diff used by "Find Differences".
//!
//! Produces unified-diff text (the `---`/`+++`/`@@` format) from two strings.
//! UI-free and unit-tested. The core is an LCS backtrack; for very large inputs
//! it falls back to a coarse common-prefix/suffix diff to bound memory use.

#[derive(Debug, Clone, PartialEq, Eq)]
enum DiffOp {
    Equal(String),
    Delete(String),
    Insert(String),
}

/// Compute the sequence of line operations transforming `a` into `b`.
fn diff_ops(a: &[&str], b: &[&str]) -> Vec<DiffOp> {
    let n = a.len();
    let m = b.len();

    // Bound memory: fall back to a coarse diff for very large inputs.
    if (n + 1).saturating_mul(m + 1) > 8_000_000 {
        return coarse_diff(a, b);
    }

    // dp[i][j] = length of the LCS of a[i..] and b[j..].
    let mut dp = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if a[i] == b[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }

    let mut ops = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if a[i] == b[j] {
            ops.push(DiffOp::Equal(a[i].to_string()));
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            ops.push(DiffOp::Delete(a[i].to_string()));
            i += 1;
        } else {
            ops.push(DiffOp::Insert(b[j].to_string()));
            j += 1;
        }
    }
    while i < n {
        ops.push(DiffOp::Delete(a[i].to_string()));
        i += 1;
    }
    while j < m {
        ops.push(DiffOp::Insert(b[j].to_string()));
        j += 1;
    }
    ops
}

/// Coarse diff for oversized inputs: shared prefix and suffix are kept, the
/// differing middle is emitted as a delete-then-insert block.
fn coarse_diff(a: &[&str], b: &[&str]) -> Vec<DiffOp> {
    let mut prefix = 0;
    while prefix < a.len() && prefix < b.len() && a[prefix] == b[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < a.len() - prefix
        && suffix < b.len() - prefix
        && a[a.len() - 1 - suffix] == b[b.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let mut ops = Vec::new();
    for line in &a[..prefix] {
        ops.push(DiffOp::Equal((*line).to_string()));
    }
    for line in &a[prefix..a.len() - suffix] {
        ops.push(DiffOp::Delete((*line).to_string()));
    }
    for line in &b[prefix..b.len() - suffix] {
        ops.push(DiffOp::Insert((*line).to_string()));
    }
    for line in &a[a.len() - suffix..] {
        ops.push(DiffOp::Equal((*line).to_string()));
    }
    ops
}

struct Entry {
    kind: char, // ' ', '-', '+'
    a_no: usize,
    b_no: usize,
    text: String,
}

/// Produce unified-diff text comparing `a` (old) with `b` (new). Returns an
/// empty string when the two are identical. `context` is the number of shared
/// lines to show around each change.
pub fn unified_diff(a: &str, b: &str, a_label: &str, b_label: &str, context: usize) -> String {
    let a_lines: Vec<&str> = a.split('\n').collect();
    let b_lines: Vec<&str> = b.split('\n').collect();
    let ops = diff_ops(&a_lines, &b_lines);

    if ops.iter().all(|op| matches!(op, DiffOp::Equal(_))) {
        return String::new();
    }

    // Flatten to entries carrying 1-based line numbers.
    let mut entries = Vec::with_capacity(ops.len());
    let (mut ai, mut bi) = (0usize, 0usize);
    for op in &ops {
        match op {
            DiffOp::Equal(t) => {
                ai += 1;
                bi += 1;
                entries.push(Entry { kind: ' ', a_no: ai, b_no: bi, text: t.clone() });
            }
            DiffOp::Delete(t) => {
                ai += 1;
                entries.push(Entry { kind: '-', a_no: ai, b_no: 0, text: t.clone() });
            }
            DiffOp::Insert(t) => {
                bi += 1;
                entries.push(Entry { kind: '+', a_no: 0, b_no: bi, text: t.clone() });
            }
        }
    }

    // Indices of changed entries.
    let changed: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| e.kind != ' ')
        .map(|(i, _)| i)
        .collect();

    let mut out = String::new();
    out.push_str(&format!("--- {}\n", a_label));
    out.push_str(&format!("+++ {}\n", b_label));

    // Group changed indices into hunks separated by more than 2*context equals.
    let mut idx = 0;
    while idx < changed.len() {
        let hunk_start_change = changed[idx];
        let mut hunk_end_change = changed[idx];
        let mut next = idx + 1;
        while next < changed.len() && changed[next] - hunk_end_change <= 2 * context + 1 {
            hunk_end_change = changed[next];
            next += 1;
        }

        let start = hunk_start_change.saturating_sub(context);
        let end = (hunk_end_change + context + 1).min(entries.len());

        // Hunk header ranges.
        let (mut a_start, mut a_count, mut b_start, mut b_count) = (0usize, 0usize, 0usize, 0usize);
        for e in &entries[start..end] {
            if e.kind == ' ' || e.kind == '-' {
                if a_start == 0 {
                    a_start = e.a_no;
                }
                a_count += 1;
            }
            if e.kind == ' ' || e.kind == '+' {
                if b_start == 0 {
                    b_start = e.b_no;
                }
                b_count += 1;
            }
        }

        out.push_str(&format!(
            "@@ -{},{} +{},{} @@\n",
            a_start.max(1),
            a_count,
            b_start.max(1),
            b_count
        ));
        for e in &entries[start..end] {
            out.push(e.kind);
            out.push_str(&e.text);
            out.push('\n');
        }

        idx = next;
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_is_empty() {
        assert_eq!(unified_diff("a\nb\nc", "a\nb\nc", "x", "y", 3), "");
    }

    #[test]
    fn simple_change() {
        let out = unified_diff("a\nb\nc\n", "a\nB\nc\n", "old", "new", 1);
        assert!(out.contains("--- old\n"));
        assert!(out.contains("+++ new\n"));
        assert!(out.contains("@@"));
        assert!(out.contains("-b"));
        assert!(out.contains("+B"));
        assert!(out.contains(" a"));
        assert!(out.contains(" c"));
    }

    #[test]
    fn pure_insertion() {
        let out = unified_diff("a\nc\n", "a\nb\nc\n", "old", "new", 3);
        assert!(out.contains("+b"));
        // No deletion lines (the `---` header is not a deletion).
        assert!(!out.lines().any(|l| l.starts_with('-') && !l.starts_with("---")));
    }

    #[test]
    fn pure_deletion() {
        let out = unified_diff("a\nb\nc\n", "a\nc\n", "old", "new", 3);
        assert!(out.contains("-b"));
    }

    #[test]
    fn separate_changes_make_multiple_hunks() {
        let a = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n";
        let b = "1\nX\n3\n4\n5\n6\n7\n8\nY\n10\n";
        let out = unified_diff(a, b, "a", "b", 1);
        let hunks = out.matches("@@ ").count();
        assert_eq!(hunks, 2);
    }
}
