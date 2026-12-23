//! What must not stand in a log
/// A log line with its secrets masked (3.68, `GET /api/logs`): Telegram bot tokens, subscription codes
/// (`kanki-<id>-<code>` keeps `kanki-<id>-`), WireGuard keys and other base64 keys, long hex secrets, the values of
/// `sub=`/`token=`/`key=`/`secret=`/`pass=`/`password=`, a `Bearer` token, and every string of `known` (the
/// panel's own secrets, at least 8 characters).
pub fn redact(line: &str, known: &[String]) -> String {
    let mut out = line.to_string();
    for k in known.iter().filter(|k| k.len() >= 8) {
        if out.contains(k.as_str()) {
            out = out.replace(k.as_str(), "[secret]");
        }
    }
    let word = |c: char| c.is_ascii_alphanumeric() || "_+/=:-.".contains(c);
    let mut res = String::with_capacity(out.len());
    let mut bearer = false;
    let mut i = 0;
    let b: Vec<char> = out.chars().collect();
    while i < b.len() {
        if !word(b[i]) {
            res.push(b[i]);
            i += 1;
            continue;
        }
        let start = i;
        while i < b.len() && word(b[i]) {
            i += 1;
        }
        let w: String = b[start..i].iter().collect();
        let masked = if bearer {
            "[secret]".to_string()
        } else {
            redact_word(&w)
        };
        bearer = w.eq_ignore_ascii_case("bearer");
        res.push_str(&masked);
    }
    res
}

pub(super) fn redact_word(w: &str) -> String {
    // a path or URL: each segment on its own, and what follows /sub/, /sub/h/ (a subscription code in any form) and
    // the token of a /bot<id>:<token>/ API path
    if w.contains('/') {
        let segs: Vec<&str> = w.split('/').collect();
        let mut out: Vec<String> = Vec::with_capacity(segs.len());
        for (i, seg) in segs.iter().enumerate() {
            let prev = |n: usize| i.checked_sub(n).map(|j| segs[j]).unwrap_or("");
            let code_after_sub =
                (prev(1) == "sub" && *seg != "h") || (prev(1) == "h" && prev(2) == "sub");
            let bot = seg
                .strip_prefix("bot")
                .and_then(|r| r.split_once(':'))
                .filter(|(id, _)| !id.is_empty() && id.bytes().all(|c| c.is_ascii_digit()));
            out.push(if code_after_sub && !seg.is_empty() {
                // `kanki-<id>-` stays readable, the code goes
                match seg.rsplit_once('-') {
                    Some((head, _)) if head.contains('-') => format!("{}-[secret]", head),
                    _ => "[secret]".to_string(),
                }
            } else if let Some((id, k)) = bot {
                if k.is_empty() {
                    seg.to_string()
                } else {
                    format!("bot{}:[secret]", id)
                }
            } else if seg.is_empty() {
                String::new()
            } else {
                redact_word(seg)
            });
        }
        return out.join("/");
    }
    // key=value: the value of a secret-looking key, otherwise each side on its own
    if let Some((k, v)) = w
        .split_once('=')
        .filter(|(k, v)| !k.is_empty() && !v.is_empty())
    {
        let kl = k.to_ascii_lowercase();
        if [
            "sub",
            "token",
            "key",
            "secret",
            "pass",
            "password",
            "psk",
            "privatekey",
            "auth",
            "code",
        ]
        .iter()
        .any(|x| kl.ends_with(x))
        {
            return format!("{}=[secret]", k);
        }
        return format!("{}={}", redact_word(k), redact_word(v));
    }
    // a Telegram bot token: <digits>:<35 characters>
    if let Some((id, rest)) = w.split_once(':') {
        if (6..=12).contains(&id.len())
            && id.bytes().all(|c| c.is_ascii_digit())
            && rest.len() >= 30
        {
            return format!("{}:[secret]", id);
        }
    }
    // a subscription code: <letters>-<digits>-<code>
    let parts: Vec<&str> = w.splitn(3, '-').collect();
    if parts.len() == 3
        && (2..=12).contains(&parts[0].len())
        && parts[0].bytes().all(|c| c.is_ascii_alphabetic())
        && !parts[1].is_empty()
        && parts[1].bytes().all(|c| c.is_ascii_digit())
        && parts[2].len() >= 4
        && parts[2].bytes().all(|c| c.is_ascii_alphanumeric())
    {
        return format!("{}-{}-[secret]", parts[0], parts[1]);
    }
    // WireGuard / base64 keys (44 with '='), long base64 or hex secrets
    let b64 = w.len() >= 40
        && w.bytes().all(|c| {
            c.is_ascii_alphanumeric()
                || c == b'+'
                || c == b'/'
                || c == b'='
                || c == b'-'
                || c == b'_'
        });
    let hex = w.len() >= 32 && w.bytes().all(|c| c.is_ascii_hexdigit());
    let mixed = w.bytes().any(|c| c.is_ascii_digit()) && w.bytes().any(|c| c.is_ascii_alphabetic());
    if hex || (b64 && mixed) {
        return "[secret]".into();
    }
    w.to_string()
}
