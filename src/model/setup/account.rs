//! Account name and input rules for the first account.

/// Names that may never be chosen (the helper also treats every `/etc/passwd`
/// name as taken).
pub const RESERVED: &[&str] = &[
    "root",
    "admin",
    "administrator",
    "user0",
    "nobody",
    "greetd",
    "daemon",
    "bin",
    "sys",
    "sync",
    "games",
    "man",
    "lp",
    "mail",
    "news",
    "uucp",
    "proxy",
    "www",
    "backup",
    "list",
    "irc",
    "gnats",
    "sudo",
    "wheel",
    "guest",
];

const MAX_LEN: usize = 32;

/// The name needs at least one letter.
pub fn valid_display(display: &str) -> bool {
    display.trim().chars().any(char::is_alphabetic)
}

/// The password must not be empty.
pub fn valid_password(p: &str) -> bool {
    !p.is_empty()
}

/// Folds a Latin-1 Supplement / Latin Extended-A letter to ASCII. Other
/// characters come back as themselves (and are dropped later if not ASCII).
fn fold(c: char) -> &'static str {
    match c {
        'à'..='å' | 'À'..='Å' | 'ā' | 'Ā' | 'ă' | 'Ă' | 'ą' | 'Ą' => "a",
        'æ' | 'Æ' => "ae",
        'ç' | 'Ç' | 'ć' | 'Ć' | 'ĉ' | 'Ĉ' | 'ċ' | 'Ċ' | 'č' | 'Č' => "c",
        'ð' | 'Ð' | 'ď' | 'Ď' | 'đ' | 'Đ' => "d",
        'è'..='ë' | 'È'..='Ë' | 'ē' | 'Ē' | 'ĕ' | 'Ĕ' | 'ė' | 'Ė' | 'ę' | 'Ę' | 'ě' | 'Ě' => {
            "e"
        }
        'ĝ' | 'Ĝ' | 'ğ' | 'Ğ' | 'ġ' | 'Ġ' | 'ģ' | 'Ģ' => "g",
        'ĥ' | 'Ĥ' | 'ħ' | 'Ħ' => "h",
        'ì'..='ï' | 'Ì'..='Ï' | 'ĩ' | 'Ĩ' | 'ī' | 'Ī' | 'ĭ' | 'Ĭ' | 'į' | 'Į' | 'ı' | 'İ' => {
            "i"
        }
        'ĳ' | 'Ĳ' => "ij",
        'ĵ' | 'Ĵ' => "j",
        'ķ' | 'Ķ' | 'ĸ' => "k",
        'ĺ' | 'Ĺ' | 'ļ' | 'Ļ' | 'ľ' | 'Ľ' | 'ŀ' | 'Ŀ' | 'ł' | 'Ł' => "l",
        'ñ' | 'Ñ' | 'ń' | 'Ń' | 'ņ' | 'Ņ' | 'ň' | 'Ň' | 'ŉ' | 'ŋ' | 'Ŋ' => "n",
        'ò'..='ö' | 'Ò'..='Ö' | 'ø' | 'Ø' | 'ō' | 'Ō' | 'ŏ' | 'Ŏ' | 'ő' | 'Ő' => "o",
        'œ' | 'Œ' => "oe",
        'ŕ' | 'Ŕ' | 'ŗ' | 'Ŗ' | 'ř' | 'Ř' => "r",
        'ś' | 'Ś' | 'ŝ' | 'Ŝ' | 'ş' | 'Ş' | 'š' | 'Š' => "s",
        'ß' => "ss",
        'ţ' | 'Ţ' | 'ť' | 'Ť' | 'ŧ' | 'Ŧ' => "t",
        'ù'..='ü'
        | 'Ù'..='Ü'
        | 'ũ'
        | 'Ũ'
        | 'ū'
        | 'Ū'
        | 'ŭ'
        | 'Ŭ'
        | 'ů'
        | 'Ů'
        | 'ű'
        | 'Ű'
        | 'ų'
        | 'Ų' => "u",
        'ŵ' | 'Ŵ' => "w",
        'ý' | 'Ý' | 'ÿ' | 'Ÿ' | 'ŷ' | 'Ŷ' => "y",
        'ź' | 'Ź' | 'ż' | 'Ż' | 'ž' | 'Ž' => "z",
        'þ' | 'Þ' => "th",
        _ => "",
    }
}

/// The login name for a display name: its first word, lowercased, accents
/// folded, `[a-z0-9]` only; `user` if nothing is left; `2`, `3`, ... appended
/// while `taken`.
pub fn account_name(display: &str, taken: impl Fn(&str) -> bool) -> String {
    let word = display.split_whitespace().next().unwrap_or("");
    let mut base = String::new();
    for c in word.chars() {
        if c.is_ascii() {
            base.push(c.to_ascii_lowercase());
        } else {
            base.push_str(fold(c));
        }
    }
    base.retain(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    base = base
        .trim_start_matches(|c: char| c.is_ascii_digit())
        .to_string();
    base.truncate(MAX_LEN);
    if base.is_empty() {
        base = "user".into();
    }
    if !taken(&base) {
        return base;
    }
    (2u32..)
        .map(|n| {
            let suffix = n.to_string();
            let keep = MAX_LEN - suffix.len();
            format!("{}{suffix}", &base[..base.len().min(keep)])
        })
        .find(|c| !taken(c))
        .expect("an unbounded range")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_and_lowercases() {
        assert_eq!(account_name("Joëlle Smith", |_| false), "joelle");
        assert_eq!(account_name("  Ana  ", |_| false), "ana");
        assert_eq!(account_name("Ana-Maria", |_| false), "anamaria");
        assert_eq!(account_name("Øyvind", |_| false), "oyvind");
        assert_eq!(account_name("Weiß", |_| false), "weiss");
    }

    #[test]
    fn empty_becomes_user() {
        assert_eq!(account_name("李雷", |_| false), "user");
        assert_eq!(account_name("!!!", |_| false), "user");
        assert_eq!(account_name("", |_| false), "user");
    }

    #[test]
    fn taken_gets_a_suffix() {
        assert_eq!(
            account_name("Root Beer", |n| RESERVED.contains(&n)),
            "root2"
        );
        assert_eq!(account_name("ana", |n| n == "ana" || n == "ana2"), "ana3");
    }

    #[test]
    fn long_names_are_cut_before_the_suffix() {
        let long = "a".repeat(40);
        assert_eq!(account_name(&long, |_| false), "a".repeat(32));
        let n = account_name(&long, |n| n.len() == 32 && n.chars().all(|c| c == 'a'));
        assert!(n.len() <= 32);
        assert_eq!(n, format!("{}2", "a".repeat(31)));
    }

    #[test]
    fn names_start_with_a_letter() {
        assert_eq!(account_name("4 Ana", |_| false), "user");
        assert_eq!(account_name("4ever", |_| false), "ever");
        assert!(valid_display("4 Ana"));
    }

    #[test]
    fn input_rules() {
        assert!(!valid_display("  "));
        assert!(!valid_display("4"));
        assert!(valid_display("Al"));
        assert!(!valid_password(""));
        assert!(valid_password(" "));
    }
}
