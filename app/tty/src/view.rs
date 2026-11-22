use crate::screen::{Dimensions, fit};
use isols_budget::Link;

struct Row {
    path: String,
    accounted_pct: f64,
    known: bool,
}

pub fn ranked(links: Vec<Link>, warnings: usize, size: Dimensions) -> Vec<String> {
    let mut rows: Vec<_> = links
        .into_iter()
        .map(|link| Row {
            accounted_pct: link.iso_pct_of_frame + link.int_pct_of_frame,
            known: link.complete
                && !link.includes_incomplete
                && link.speed_mbps.is_some()
                && link.unknown_total() == 0
                && link.iso_payload_us == 0.0
                && link.int_payload_us == 0.0,
            path: link.path,
        })
        .collect();
    rows.sort_by(|a, b| {
        b.known
            .cmp(&a.known)
            .then_with(|| {
                if a.known && b.known {
                    b.accounted_pct.total_cmp(&a.accounted_pct)
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .then_with(|| a.path.cmp(&b.path))
    });
    let mut lines = vec![if size.width >= 32 {
        "Estimated periodic link time (%)".into()
    } else {
        "Periodic time (%)".into()
    }];
    if rows.is_empty() {
        lines.push("No USB links found".into());
    }
    for row in rows.iter().take(size.rows) {
        let score = if row.known {
            format!("{:.1}%", row.accounted_pct)
        } else if size.width >= 12 {
            "unknown".into()
        } else {
            "?".into()
        };
        let mut line = if size.width >= 12 {
            format!("{score:>7}  {}", row.path)
        } else {
            format!("{score} {}", row.path)
        };
        if !row.known && row.accounted_pct > 0.0 {
            let part = format!("  ({:.2}% accounted)", row.accounted_pct);
            if line.len() + part.len() <= size.width {
                line.push_str(&part);
            }
        }
        lines.push(line);
    }
    let total = rows.len();
    let shown = total.min(size.rows);
    let unknown = rows.iter().filter(|row| !row.known).count();
    let summary = format!("{shown}/{total} links; {unknown} unknown; {warnings} warnings");
    lines.push(if summary.len() <= size.width {
        summary
    } else {
        format!("{shown}/{total}; {unknown} unknown")
    });
    lines.into_iter().map(|line| fit(&line, size.width)).collect()
}
