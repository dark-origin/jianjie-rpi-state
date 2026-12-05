//! 乱序（fuzzy）匹配与候选排序。
//!
//! 输入的每个字符按顺序出现在候选名称中即可命中，不要求连续。
//! 排序规则：前缀命中 > 子串命中 > 纯乱序；同级按名称长度升序（短名优先）。

use super::Candidate;

/// 按 `#` 前缀对候选乱序过滤并排序。前缀中的 token 前导符（`#`、类型标记与
/// 分隔符）不参与匹配；空前缀返回全部候选。
pub fn fuzzy_filter(candidates: &[Candidate], prefix: &str) -> Vec<Candidate> {
    let needle = prefix
        .chars()
        .filter(|&ch| !matches!(ch, '#' | 's' | 'k' | 'i' | 'l' | ':'))
        .map(|ch| ch.to_ascii_lowercase())
        .collect::<String>();
    if needle.is_empty() {
        return candidates.to_vec();
    }
    let mut scored: Vec<(usize, usize, &Candidate)> = Vec::new();
    for candidate in candidates {
        let haystack = candidate.token.to_ascii_lowercase();
        let name_only = haystack
            .trim_start_matches("#skill:")
            .trim_start_matches("#mcp:")
            .to_owned();
        let Some(score) = subsequence_score(&needle, &name_only) else {
            continue;
        };
        scored.push((score, name_only.chars().count(), candidate));
    }
    scored.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    scored
        .into_iter()
        .map(|(_, _, candidate)| candidate.clone())
        .collect()
}

/// 乱序匹配得分：0=前缀命中，1=子串命中，2=纯乱序；未命中返回 None。
fn subsequence_score(needle: &str, haystack: &str) -> Option<usize> {
    let hay_lower = haystack.to_ascii_lowercase();
    if hay_lower.starts_with(needle) {
        return Some(0);
    }
    if hay_lower.contains(needle) {
        return Some(1);
    }
    let mut cursor = 0usize;
    for ch in needle.chars() {
        let found = hay_lower[cursor..].find(ch)?;
        cursor += found + ch.len_utf8();
    }
    Some(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(token: &str) -> Candidate {
        Candidate {
            token: token.to_owned(),
            label: token.to_owned(),
            description: String::new(),
        }
    }

    #[test]
    fn matches_out_of_order_chars_and_ranks_prefix_first() {
        let candidates = vec![
            candidate("#skill:code-review"),
            candidate("#skill:cherry"),
            candidate("#skill:release"),
        ];
        // "cr" 乱序命中 code-review 与 cherry，release 未命中。
        let matched = fuzzy_filter(&candidates, "#cr");
        assert_eq!(matched.len(), 2);
        // "code" 是 code-review 的前缀，必须排在子串命中的候选之前。
        let prefix_first = fuzzy_filter(&candidates, "#code");
        assert_eq!(prefix_first[0].token, "#skill:code-review");
    }

    #[test]
    fn empty_prefix_returns_all_candidates() {
        let candidates = vec![candidate("#skill:a"), candidate("#mcp:b")];
        assert_eq!(fuzzy_filter(&candidates, "#").len(), 2);
    }

    #[test]
    fn token_prefix_chars_do_not_pollute_matching() {
        // "#sk" 中 s/k 是 #skill: 的固有字符，不应导致所有 skill 候选被过滤掉。
        let candidates = vec![candidate("#skill:zebra")];
        assert_eq!(fuzzy_filter(&candidates, "#sk").len(), 1);
    }
}
