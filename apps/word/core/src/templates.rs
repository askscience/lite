//! Starting documents ("New from template"): a design and a skeleton text.
//!
//! The window builds each template's text in the user's language from its
//! own catalogues (`web/templates.js`) and only asks the server for the
//! design; the agent's `doc_create { template }` uses the English skeleton
//! below when it passes no content of its own. The set is the one the PDF
//! app used to offer for writing (blank, letter, invoice, report, notes).

use crate::engine::Design;

/// A starting document.
pub struct Template {
    pub id: &'static str,
    /// What it is for, for the agent.
    pub summary: &'static str,
    /// The [`Design`] theme (`""` = plain).
    pub theme: &'static str,
    pub header: bool,
    pub page_numbers: bool,
    /// Markdown skeleton; `{date}` becomes today's date.
    pub skeleton: &'static str,
}

pub const TEMPLATES: &[Template] = &[
    Template { id: "blank", summary: "An empty page", theme: "", header: false, page_numbers: false, skeleton: "" },
    Template {
        id: "letter",
        summary: "Date, greeting and signature",
        theme: "minimal",
        header: false,
        page_numbers: false,
        skeleton: "# Subject of the letter\n\n{date}\n\nDear …,\n\nWrite the letter here.\n\nKind regards,\n\nName Surname",
    },
    Template {
        id: "invoice",
        summary: "Items, quantities and total",
        theme: "modern",
        header: false,
        page_numbers: false,
        skeleton: "# Invoice no. 1\n\n**From:** Your name, address\n\n**To:** Customer, address\n\n**Date:** {date}\n\n| Item | Qty | Price |\n|---|---:|---:|\n| Service | 1 | 100,00 € |\n| **Total** | | **100,00 €** |\n\nPayment within 30 days.",
    },
    Template {
        id: "report",
        summary: "Summary, details, conclusions",
        theme: "modern",
        header: true,
        page_numbers: true,
        skeleton: "# Report title\n\nTwo or three sentences on what this is about.\n\n## Details\n\n- First point\n- Second point\n\n## Conclusions\n\nWhat follows from this.",
    },
    Template {
        id: "notes",
        summary: "A quick list",
        theme: "minimal",
        header: false,
        page_numbers: false,
        skeleton: "# Notes\n\n{date}\n\n- ",
    },
];

/// The template called `id` (case-insensitive).
pub fn find(id: &str) -> Option<&'static Template> {
    let id = id.trim().to_ascii_lowercase();
    TEMPLATES.iter().find(|t| t.id == id)
}

/// The ids, for messages.
pub fn ids() -> String {
    TEMPLATES.iter().map(|t| t.id).collect::<Vec<_>>().join(", ")
}

impl Template {
    /// The design a new document from this template starts with.
    pub fn design(&self, lang: &str) -> Design {
        let mut d = Design::default().with_template_defaults(self.theme);
        d.header = self.header;
        d.page_numbers = self.page_numbers;
        d.lang = lang.trim().chars().take(20).collect();
        d
    }

    /// The skeleton with `date` filled in.
    pub fn markdown(&self, date: &str) -> String {
        self.skeleton.replace("{date}", date)
    }
}

/// Today's date as `5 December 2026` (UTC), for skeletons the agent fills in.
pub fn today() -> String {
    const MONTHS: [&str; 12] = [
        "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December",
    ];
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() / 86_400)
        .unwrap_or(0) as i64;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{d} {} {y}", MONTHS[(m - 1) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_have_valid_designs() {
        for t in TEMPLATES {
            assert!(t.design("en").validate().is_ok(), "{}", t.id);
        }
        assert_eq!(find("Letter").unwrap().design("it").template, "minimal");
        assert!(find("report").unwrap().design("").page_numbers);
        assert!(find("memo").is_none());
        assert!(find("invoice").unwrap().markdown("1 May 2026").contains("**Date:** 1 May 2026"));
    }

    #[test]
    fn today_is_a_date() {
        let t = today();
        assert!(t.split(' ').count() == 3, "{t}");
    }
}
