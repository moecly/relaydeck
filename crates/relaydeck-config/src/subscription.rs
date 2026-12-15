/// Removes the provider-specific `flag=clash` query parameter from a
/// subscription URL while preserving the path, other query parameters, and
/// fragment. Some providers return a truncated node list when `flag=clash` is
/// present, while CVR requests the same URL without it.
pub fn normalize_subscription_url(url: &str) -> String {
    let url = url.trim();
    let (before_fragment, fragment) = match url.split_once('#') {
        Some((before, fragment)) => (before, Some(fragment)),
        None => (url, None),
    };
    let Some((before_query, query)) = before_fragment.split_once('?') else {
        return url.to_string();
    };

    let params = query
        .split('&')
        .filter(|part| !part.is_empty())
        .filter(|part| !is_flag_clash(part))
        .collect::<Vec<_>>();
    let mut normalized = String::with_capacity(url.len());
    normalized.push_str(before_query);
    if !params.is_empty() {
        normalized.push('?');
        normalized.push_str(&params.join("&"));
    }
    if let Some(fragment) = fragment {
        normalized.push('#');
        normalized.push_str(fragment);
    }
    normalized
}

fn is_flag_clash(param: &str) -> bool {
    let Some((key, value)) = param.split_once('=') else {
        return false;
    };
    key.trim().eq_ignore_ascii_case("flag") && value.trim().eq_ignore_ascii_case("clash")
}

#[cfg(test)]
mod tests {
    use super::normalize_subscription_url;

    #[test]
    fn removes_flag_clash_and_preserves_other_url_parts() {
        assert_eq!(
            normalize_subscription_url(
                " https://pay.example.com/link/token?token=abc&flag=clash&mode=full#frag "
            ),
            "https://pay.example.com/link/token?token=abc&mode=full#frag"
        );
        assert_eq!(
            normalize_subscription_url("https://pay.example.com/link/token?flag=clash"),
            "https://pay.example.com/link/token"
        );
        assert_eq!(
            normalize_subscription_url("https://pay.example.com/link/token?flag=clash#frag"),
            "https://pay.example.com/link/token#frag"
        );
    }

    #[test]
    fn removes_flag_clash_case_insensitively_and_idempotently() {
        let normalized = normalize_subscription_url(
            "https://pay.example.com/link/token?Flag=CLASH&x=1&flag=Clash&y=2",
        );
        assert_eq!(normalized, "https://pay.example.com/link/token?x=1&y=2");
        assert_eq!(normalize_subscription_url(&normalized), normalized);
    }

    #[test]
    fn keeps_other_flag_values_and_similar_keys() {
        for url in [
            "https://example.com/sub?flag=meta",
            "https://example.com/sub?xflag=clash",
            "https://example.com/sub?flag=clash2",
            "https://example.com/sub?flag",
            "https://example.com/sub#fragment?flag=clash",
        ] {
            assert_eq!(normalize_subscription_url(url), url);
        }
        assert_eq!(
            normalize_subscription_url("https://example.com/sub?flag=clash&flag=meta"),
            "https://example.com/sub?flag=meta"
        );
    }
}
