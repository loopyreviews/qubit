//! Client-side checks mirroring what the vault and server enforce. Every function returns the one
//! sentence shown in red under the field, or `None` when the value is fine.

pub fn required(v: &str, what: &str) -> Option<String> {
    v.trim().is_empty().then(|| format!("Enter {what}."))
}

pub fn email(v: &str) -> Option<String> {
    let v = v.trim();
    if v.is_empty() {
        return Some("Enter your email.".into());
    }
    let ok = v.split_once('@').is_some_and(|(u, d)| {
        !u.is_empty() && d.contains('.') && !d.starts_with('.') && !d.ends_with('.')
    }) && !v.contains(' ');
    (!ok).then(|| "Use an address like name@example.com.".into())
}

/// The vault rejects master passwords under 8 characters.
pub fn master_password(v: &str) -> Option<String> {
    if v.is_empty() {
        Some("Enter a master password.".into())
    } else if v.chars().count() < 8 {
        Some("Use at least 8 characters.".into())
    } else {
        None
    }
}

pub fn confirm(v: &str, original: &str) -> Option<String> {
    (v != original).then(|| "Passwords don't match.".into())
}

pub fn server_url(v: &str) -> Option<String> {
    let v = v.trim();
    if v.is_empty() {
        return Some("Enter your server's URL.".into());
    }
    let rest = v
        .strip_prefix("https://")
        .or_else(|| v.strip_prefix("http://"));
    match rest {
        None => Some("Start with https://".into()),
        Some(r) if r.is_empty() || r.starts_with('/') || r.contains(' ') => {
            Some("Use a URL like https://vault.example.com.".into())
        }
        _ => None,
    }
}

pub fn hostname(v: &str) -> Option<String> {
    let v = v.trim();
    if v.is_empty() {
        return Some("Enter an address.".into());
    }
    let ok = v
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '[' | ']' | '%'));
    (!ok).then(|| "Use a hostname or IP address.".into())
}

/// `""` is allowed when `optional` and means "use the default".
pub fn port(v: &str, optional: bool) -> Option<String> {
    let v = v.trim();
    if v.is_empty() {
        return (!optional).then(|| "Enter a port.".into());
    }
    match v.parse::<u32>() {
        Ok(p) if (1..=65535).contains(&p) => None,
        _ => Some("Use a port from 1 to 65535.".into()),
    }
}

pub fn seconds(v: &str) -> Option<String> {
    let v = v.trim();
    if v.is_empty() {
        return None;
    }
    match v.parse::<u32>() {
        Ok(s) if s <= 3600 => None,
        _ => Some("Use 0 to 3600 seconds.".into()),
    }
}

pub fn username(v: &str) -> Option<String> {
    let v = v.trim();
    if v.is_empty() {
        return None;
    }
    let ok = v
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '@' | '$'));
    (!ok).then(|| "Use letters, numbers, dots, dashes or underscores.".into())
}

/// `KEY=VALUE` pairs separated by commas or new lines.
pub fn env(v: &str) -> Option<String> {
    parse_env(v).err()
}

pub fn parse_env(v: &str) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    for part in v.split([',', '\n']).map(str::trim).filter(|p| !p.is_empty()) {
        let Some((k, val)) = part.split_once('=') else {
            return Err(format!("Write {part} as NAME=value."));
        };
        let k = k.trim();
        if k.is_empty() || !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err("Names use letters, numbers and underscores.".into());
        }
        out.push((k.to_string(), val.trim().to_string()));
    }
    Ok(out)
}

pub fn split_list(v: &str) -> Vec<String> {
    v.split([',', '\n'])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn totp(v: &str) -> Option<String> {
    let v: String = v.chars().filter(|c| !c.is_whitespace()).collect();
    (!(v.len() == 6 && v.chars().all(|c| c.is_ascii_digit()))).then(|| "Enter the 6-digit code.".into())
}

pub fn recovery_key(v: &str) -> Option<String> {
    let v = v.trim();
    if v.is_empty() {
        return Some("Enter your recovery key.".into());
    }
    (!v.to_ascii_uppercase().starts_with("QBT")).then(|| "Recovery keys start with QBT.".into())
}

pub fn path_name(v: &str) -> Option<String> {
    let v = v.trim();
    if v.is_empty() {
        Some("Enter a name.".into())
    } else if v.contains('/') || v == "." || v == ".." {
        Some("Names can't contain / or be . or ..".into())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules() {
        assert!(email("a@b.co").is_none());
        assert!(email("nope").is_some());
        assert!(master_password("1234567").is_some());
        assert!(master_password("12345678").is_none());
        assert!(server_url("https://vault.example.com").is_none());
        assert!(server_url("vault.example.com").is_some());
        assert!(port("", true).is_none());
        assert!(port("70000", true).is_some());
        assert!(hostname("10.0.0.1").is_none());
        assert!(hostname("bad host").is_some());
        assert_eq!(
            parse_env("A=1, B_2 = two").unwrap(),
            vec![("A".into(), "1".into()), ("B_2".into(), "two".into())]
        );
        assert!(env("NOEQ").is_some());
        assert!(totp("123 456").is_none());
        assert!(path_name("a/b").is_some());
    }
}
