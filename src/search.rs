use crate::frecency::{extract_host, now_unix_secs, FrecencyStore};
use crate::protocol::TabInfo;
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use url::Url;

#[derive(Debug, Clone)]
pub struct RankedTab {
    pub tab: TabInfo,
    pub total_score: f64,
    pub title_indices: Vec<u32>,
    pub url_indices: Vec<u32>,
    pub display_url: String,
}

/// Formats a URL for display & matching (strips scheme like `https://` for cleaner matching).
pub fn format_display_url(raw_url: &str) -> String {
    if let Ok(parsed) = Url::parse(raw_url) {
        if parsed.scheme() == "http" || parsed.scheme() == "https" {
            let host = parsed.host_str().unwrap_or("");
            let host = host.strip_prefix("www.").unwrap_or(host);
            let mut out = String::from(host);
            if let Some(port) = parsed.port() {
                out.push(':');
                out.push_str(&port.to_string());
            }
            out.push_str(parsed.path());
            if let Some(q) = parsed.query() {
                out.push('?');
                out.push_str(q);
            }
            return out.trim_end_matches('/').to_string();
        }
    }
    raw_url.to_string()
}

/// Ranks `tabs` against `query` using fuzzy matching (`nucleo-matcher`),
/// domain/title weighting, and zoxide-style frecency.
pub fn rank_tabs(tabs: &[TabInfo], query: &str, frecency: &FrecencyStore) -> Vec<RankedTab> {
    let trimmed = query.trim();
    let now = now_unix_secs();

    if trimmed.is_empty() {
        let mut results: Vec<RankedTab> = tabs
            .iter()
            .cloned()
            .map(|tab| {
                let f_score = frecency.score(&tab.url, now);
                let recency = tab.last_accessed.unwrap_or(0.0) / 1_000_000_000.0;
                let display_url = format_display_url(&tab.url);
                RankedTab {
                    tab,
                    total_score: f_score * 100.0 + recency,
                    title_indices: Vec::new(),
                    url_indices: Vec::new(),
                    display_url,
                }
            })
            .collect();

        results.sort_by(|a, b| {
            b.total_score
                .partial_cmp(&a.total_score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        return results;
    }

    let pattern = Pattern::parse(trimmed, CaseMatching::Smart, Normalization::Smart);
    let mut matcher = Matcher::new(Config::DEFAULT);
    let mut utf32_buf = Vec::new();
    let mut results = Vec::new();

    for tab in tabs {
        let display_url = format_display_url(&tab.url);
        let host = extract_host(&tab.url).unwrap_or_default();

        // Combined haystack lets multi-word queries span title + URL + group name.
        let group_part = tab.group_title.as_deref().unwrap_or("");
        let combined = format!("{} {} {}", display_url, tab.title, group_part);

        let Some(combined_score) =
            pattern.score(Utf32Str::new(&combined, &mut utf32_buf), &mut matcher)
        else {
            continue;
        };

        // Check domain/URL and title individually for weighting & highlight indices.
        let host_score = if host.is_empty() {
            0
        } else {
            pattern
                .score(Utf32Str::new(&host, &mut utf32_buf), &mut matcher)
                .unwrap_or(0)
        };

        let mut url_indices = Vec::new();
        let url_score = pattern
            .indices(
                Utf32Str::new(&display_url, &mut utf32_buf),
                &mut matcher,
                &mut url_indices,
            )
            .unwrap_or(0);

        let mut title_indices = Vec::new();
        let title_score = pattern
            .indices(
                Utf32Str::new(&tab.title, &mut utf32_buf),
                &mut matcher,
                &mut title_indices,
            )
            .unwrap_or(0);

        let f_score = frecency.score(&tab.url, now);

        // Domain matches carry extra weight (e.g. `ztab supa` -> supabase.com),
        // followed by URL/title quality and frecency boost.
        let weighted_fuzzy = f64::from(combined_score)
            + f64::from(host_score) * 1.5
            + f64::from(url_score) * 0.5
            + f64::from(title_score) * 0.35;

        // Frecency acts as a multiplicative + additive tie-breaker without letting
        // a terrible fuzzy match beat an exact domain match.
        let frecency_boost = (1.0 + f_score).ln() * 25.0;
        let active_penalty = if tab.active && tab.window_focused {
            -5.0
        } else {
            0.0
        };

        results.push(RankedTab {
            tab: tab.clone(),
            total_score: weighted_fuzzy + frecency_boost + active_penalty,
            title_indices,
            url_indices,
            display_url,
        });
    }

    results.sort_by(|a, b| {
        b.total_score
            .partial_cmp(&a.total_score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                b.tab
                    .last_accessed
                    .unwrap_or(0.0)
                    .partial_cmp(&a.tab.last_accessed.unwrap_or(0.0))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });

    results
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_tab(id: i64, title: &str, url: &str) -> TabInfo {
        TabInfo {
            id,
            window_id: 1,
            title: title.to_string(),
            url: url.to_string(),
            active: false,
            pinned: false,
            audible: false,
            incognito: false,
            window_focused: false,
            last_accessed: None,
            group_title: None,
            endpoint_name: String::new(),
            browser: None,
        }
    }

    #[test]
    fn domain_match_ranks_above_unrelated_title_substring() {
        let tabs = vec![
            sample_tab(
                1,
                "Some random blog about super awesome tools",
                "https://news.ycombinator.com/item?id=1",
            ),
            sample_tab(
                2,
                "Dashboard | Supabase",
                "https://supabase.com/dashboard/project/xyz",
            ),
        ];
        let store = FrecencyStore::default();
        let ranked = rank_tabs(&tabs, "supa", &store);
        assert!(!ranked.is_empty());
        assert_eq!(ranked[0].tab.id, 2);
    }

    #[test]
    fn multi_term_query_spans_url_and_title() {
        let tabs = vec![
            sample_tab(1, "Pull Requests · org/repo", "https://github.com/org/repo/pulls"),
            sample_tab(2, "Issues · org/repo", "https://github.com/org/repo/issues"),
        ];
        let store = FrecencyStore::default();
        let ranked = rank_tabs(&tabs, "github pull", &store);
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].tab.id, 1);
    }
}
