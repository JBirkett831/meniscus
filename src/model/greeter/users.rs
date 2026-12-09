//! Who can log in: `/etc/passwd` filtered by the `login.defs` UID range.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub name: String,
    pub display: String,
    pub uid: u32,
}

/// `UID_MIN`/`UID_MAX` from `login.defs`, defaulting to `(1000, 60000)`.
pub fn login_range(login_defs: &str) -> (u32, u32) {
    let (mut min, mut max) = (1000, 60000);
    for line in login_defs.lines() {
        let mut words = line.split_whitespace();
        let (Some(key), Some(value)) = (words.next(), words.next()) else {
            continue;
        };
        let Ok(value) = value.parse() else { continue };
        match key {
            "UID_MIN" => min = value,
            "UID_MAX" => max = value,
            _ => {}
        }
    }
    (min, max)
}

/// People, not system accounts: uid in `range`, a real shell, sorted by uid.
pub fn parse_passwd(passwd: &str, range: (u32, u32)) -> Vec<User> {
    let mut users: Vec<User> = passwd
        .lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split(':').collect();
            if f.len() < 7 {
                return None;
            }
            let uid: u32 = f[2].parse().ok()?;
            let shell = f[6].trim();
            if uid < range.0
                || uid > range.1
                || shell.ends_with("nologin")
                || shell.ends_with("false")
            {
                return None;
            }
            let full = f[4].split(',').next().unwrap_or("");
            let display = if full.is_empty() { f[0] } else { full };
            Some(User {
                name: f[0].to_string(),
                display: display.to_string(),
                uid,
            })
        })
        .collect();
    users.sort_by_key(|u| u.uid);
    users
}

/// The account with `uid`, whatever its range or shell (the lock screen's
/// user is whoever is logged in).
pub fn user_with_uid(passwd: &str, uid: u32) -> Option<User> {
    parse_passwd(passwd, (uid, uid))
        .into_iter()
        .next()
        .or_else(|| {
            // A nologin shell still locks: only the shell check differs.
            let line = passwd.lines().find(|l| {
                let f: Vec<&str> = l.split(':').collect();
                f.len() >= 7 && f[2].parse() == Ok(uid)
            })?;
            let f: Vec<&str> = line.split(':').collect();
            Some(User {
                name: f[0].to_string(),
                display: f[0].to_string(),
                uid,
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_not_system_accounts() {
        let passwd = "root:x:0:0:root:/root:/bin/bash\ngreetd:x:974:974:greetd daemon:/var/lib/greetd:/usr/sbin/nologin\n\
                      safyre:x:1000:1000:Safyre,,,:/home/safyre:/bin/bash\nguest:x:1001:1001::/home/guest:/bin/false\nana:x:1002:1002:Ana:/home/ana:/bin/zsh\n";
        let users = parse_passwd(passwd, (1000, 60000));
        assert_eq!(
            users
                .iter()
                .map(|u| (&*u.name, &*u.display))
                .collect::<Vec<_>>(),
            [("safyre", "Safyre"), ("ana", "Ana")]
        );
    }

    #[test]
    fn empty_gecos_falls_back_to_name_and_sorts_by_uid() {
        let passwd = "b:x:1005:1005::/home/b:/bin/sh\na:x:1001:1001:,,:/home/a:/bin/sh\nbad line\nx:x:nope:1:::/bin/sh\n";
        let users = parse_passwd(passwd, (1000, 60000));
        assert_eq!(
            users
                .iter()
                .map(|u| (&*u.name, &*u.display, u.uid))
                .collect::<Vec<_>>(),
            [("a", "a", 1001), ("b", "b", 1005)]
        );
        assert!(parse_passwd("n:x:65000:1:n:/h:/bin/sh\n", (1000, 60000)).is_empty());
    }

    #[test]
    fn login_defs_range_and_default() {
        assert_eq!(login_range("UID_MIN 500\nUID_MAX 6000\n"), (500, 6000));
        assert_eq!(login_range(""), (1000, 60000));
        assert_eq!(
            login_range("# UID_MIN 5\nUID_MIN\t200\n#UID_MAX 9\nGID_MIN 7\n"),
            (200, 60000)
        );
    }

    #[test]
    fn the_locking_user_is_found_by_uid() {
        let passwd = "root:x:0:0:root:/root:/bin/bash\n\
                      safyre:x:1000:1000:Safyre Owner,,,:/home/safyre:/bin/bash\n\
                      odd:x:70000:70000::/home/odd:/sbin/nologin\n";
        let me = user_with_uid(passwd, 1000).unwrap();
        assert_eq!(
            (me.name.as_str(), me.display.as_str()),
            ("safyre", "Safyre Owner")
        );
        assert_eq!(user_with_uid(passwd, 70000).unwrap().name, "odd");
        assert!(user_with_uid(passwd, 4242).is_none());
    }
}
