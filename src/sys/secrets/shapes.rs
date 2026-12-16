//! Built-in secret shapes shared by text masking and file scans. Input need not be UTF-8.

type Class = fn(u8) -> bool;

fn alnum(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}
fn word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}
const fn url_safe(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}
fn slack(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-'
}
fn upper_digit(b: u8) -> bool {
    b.is_ascii_uppercase() || b.is_ascii_digit()
}
fn bearer(b: u8) -> bool {
    url_safe(b) || matches!(b, b'.' | b'~' | b'+' | b'/' | b'=')
}
fn jwt(b: u8) -> bool {
    url_safe(b) || b == b'.'
}

/// Prefix, the characters allowed after it, and the minimum number of them.
const PREFIXED: &[(&[u8], Class, usize, bool)] = &[
    (b"github_pat_", word, 30, true),
    (b"ghp_", alnum, 30, true),
    (b"gho_", alnum, 30, true),
    (b"ghu_", alnum, 30, true),
    (b"ghs_", alnum, 30, true),
    (b"ghr_", alnum, 30, true),
    (b"glpat-", url_safe, 20, true),
    (b"xoxb-", slack, 10, true),
    (b"xoxp-", slack, 10, true),
    (b"xoxa-", slack, 10, true),
    (b"xoxs-", slack, 10, true),
    (b"xoxe-", slack, 10, true),
    (b"xapp-", slack, 10, true),
    (b"sk-", url_safe, 20, true),
    (b"AKIA", upper_digit, 16, true),
    (b"ASIA", upper_digit, 16, true),
    (b"AIza", url_safe, 30, true),
    (b"npm_", alnum, 30, true),
    (b"hf_", alnum, 30, true),
    (b"pypi-", url_safe, 30, true),
    (b"eyJ", jwt, 30, true),
    // The prefix itself stays visible; only the credential after it is masked.
    (b"Bearer ", bearer, 20, false),
];

const PEM_BEGIN: &[u8] = b"-----BEGIN ";
const PEM_END: &[u8] = b"-----END ";
const PEM_TAIL: &[u8] = b"PRIVATE KEY-----";

// Discord and Telegram tokens also begin with at least three URL-safe bytes.
const fn candidate(bytes: &[u8]) -> bool {
    matches!(bytes, [a, b, c, ..] if url_safe(*a) && url_safe(*b) && url_safe(*c))
}

// A new prefix must never be silently skipped by the fast path.
const _: () = {
    assert!(candidate(PEM_BEGIN));
    let mut rules = PREFIXED;
    while let Some(((prefix, ..), tail)) = rules.split_first() {
        assert!(candidate(prefix));
        rules = tail;
    }
};

/// The name of the first built-in shape found in `bytes`, never the matched text.
pub(crate) fn find_rule(bytes: &[u8]) -> Option<&'static str> {
    let (start, _) = next_secret(bytes, 0)?;
    let rest = bytes.get(start..)?;
    let name = if rest.starts_with(PEM_BEGIN) {
        "private key block"
    } else if rest.starts_with(b"gh") || rest.starts_with(b"github_pat_") {
        "GitHub token"
    } else if rest.starts_with(b"xox") || rest.starts_with(b"xapp-") {
        "Slack token"
    } else if rest.starts_with(b"glpat-") {
        "GitLab token"
    } else if rest.starts_with(b"sk-") {
        "API key"
    } else if rest.starts_with(b"AKIA") || rest.starts_with(b"ASIA") {
        "AWS access key"
    } else if rest.starts_with(b"AIza") {
        "Google API key"
    } else if rest.starts_with(b"npm_") {
        "npm token"
    } else if rest.starts_with(b"hf_") {
        "Hugging Face token"
    } else if rest.starts_with(b"pypi-") {
        "PyPI token"
    } else if rest.starts_with(b"eyJ") {
        "JSON web token"
    } else if bytes.get(start.saturating_sub(7)..start) == Some(&b"Bearer "[..]) {
        "bearer credential"
    } else if discord(bytes, start).is_some() {
        "Discord bot token"
    } else {
        "Telegram bot token"
    };
    Some(name)
}

fn boundary(bytes: &[u8], at: usize) -> bool {
    at == 0 || bytes.get(at - 1).is_none_or(|b| !url_safe(*b))
}

fn run_len(bytes: &[u8], from: usize, class: Class) -> usize {
    bytes
        .get(from..)
        .map_or(0, |rest| rest.iter().take_while(|b| class(**b)).count())
}

pub(super) fn next_secret(bytes: &[u8], from: usize) -> Option<(usize, usize)> {
    (from..bytes.len()).find_map(|at| match_at(bytes, at))
}

fn match_at(bytes: &[u8], at: usize) -> Option<(usize, usize)> {
    let rest = bytes.get(at..)?;
    if !candidate(rest) {
        return None;
    }
    if rest.starts_with(PEM_BEGIN) {
        return pem(bytes, at);
    }
    if !boundary(bytes, at) {
        return None;
    }
    for &(prefix, class, min, mask_prefix) in PREFIXED {
        if rest.first() == prefix.first() && rest.starts_with(prefix) {
            let body = at + prefix.len();
            let n = run_len(bytes, body, class);
            if n >= min {
                return Some((if mask_prefix { at } else { body }, body + n));
            }
        }
    }
    discord(bytes, at).or_else(|| telegram(bytes, at))
}

/// A private key block from its header through its end line; a block whose end was cut off (a
/// clipped message) is masked through the end of the text.
fn pem(bytes: &[u8], at: usize) -> Option<(usize, usize)> {
    let header_end = at + find(bytes.get(at..)?, b"\n").unwrap_or(bytes.len() - at);
    find(bytes.get(at..header_end)?, PEM_TAIL)?;
    let tail = find(bytes.get(at..)?, PEM_END).and_then(|end| {
        let end_marker = at + end;
        Some(end_marker + find(bytes.get(end_marker..)?, PEM_TAIL)? + PEM_TAIL.len())
    });
    Some((at, tail.unwrap_or(bytes.len())))
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Discord bot token: 24-28, a dot, 6-7, a dot, 27-40 URL-safe characters.
fn discord(bytes: &[u8], at: usize) -> Option<(usize, usize)> {
    let a = run_len(bytes, at, url_safe);
    if !(24..=28).contains(&a) || bytes.get(at + a) != Some(&b'.') {
        return None;
    }
    let b_start = at + a + 1;
    let b = run_len(bytes, b_start, url_safe);
    if !(6..=7).contains(&b) || bytes.get(b_start + b) != Some(&b'.') {
        return None;
    }
    let c_start = b_start + b + 1;
    let c = run_len(bytes, c_start, url_safe);
    (27..=40).contains(&c).then_some((at, c_start + c))
}

/// Telegram bot token: 8-10 digits, a colon, 35 URL-safe characters.
fn telegram(bytes: &[u8], at: usize) -> Option<(usize, usize)> {
    let digits = run_len(bytes, at, |b| b.is_ascii_digit());
    if !(8..=10).contains(&digits) || bytes.get(at + digits) != Some(&b':') {
        return None;
    }
    let start = at + digits + 1;
    let n = run_len(bytes, start, url_safe);
    (n >= 35).then_some((at, start + n))
}
