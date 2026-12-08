//! What meniscus tells the Settings app about the monitors
//! (`$XDG_RUNTIME_DIR/meniscus/outputs.json`), and reading a monitor's
//! maker and name from its EDID.

/// One connected monitor, as `outputs.json` describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct OutputReport {
    /// Connector name (`eDP-1`): the key in settings.toml.
    pub name: String,
    pub make: String,
    pub model: String,
    pub physical_mm: (u32, u32),
    pub enabled: bool,
    /// `WxH@refresh` (see `settings::Mode`).
    pub current: String,
    pub scale: f64,
    /// Logical px, top-left on the desk.
    pub position: (i32, i32),
    pub modes: Vec<String>,
}

/// A JSON string.
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A float JSON readers keep as a float (`2.0`, not `2`).
fn float(f: f64) -> String {
    if f.is_finite() && f.fract() == 0.0 {
        format!("{f:.1}")
    } else if f.is_finite() {
        format!("{f}")
    } else {
        "1.0".into()
    }
}

/// The whole file (one line, with a newline).
pub fn to_json(outputs: &[OutputReport]) -> String {
    let items: Vec<String> = outputs
        .iter()
        .map(|o| {
            let modes: Vec<String> = o.modes.iter().map(|m| quote(m)).collect();
            format!(
                "{{\"name\":{},\"make\":{},\"model\":{},\"physical_mm\":[{},{}],\
                 \"enabled\":{},\"current\":{},\"scale\":{},\"position\":[{},{}],\"modes\":[{}]}}",
                quote(&o.name),
                quote(&o.make),
                quote(&o.model),
                o.physical_mm.0,
                o.physical_mm.1,
                o.enabled,
                quote(&o.current),
                float(o.scale),
                o.position.0,
                o.position.1,
                modes.join(",")
            )
        })
        .collect();
    format!("{{\"outputs\":[{}]}}\n", items.join(","))
}

/// Makers' three-letter EDID codes worth spelling out.
const MAKERS: &[(&str, &str)] = &[
    ("AAA", "Avolites"),
    ("ACI", "ASUS"),
    ("ACR", "Acer"),
    ("AOC", "AOC"),
    ("APP", "Apple"),
    ("AUO", "AU Optronics"),
    ("AUS", "ASUS"),
    ("BNQ", "BenQ"),
    ("BOE", "BOE"),
    ("DEL", "Dell"),
    ("ENC", "EIZO"),
    ("GSM", "LG"),
    ("HWP", "HP"),
    ("IVM", "iiyama"),
    ("LEN", "Lenovo"),
    ("LGD", "LG Display"),
    ("MSI", "MSI"),
    ("NEC", "NEC"),
    ("PHL", "Philips"),
    ("SAM", "Samsung"),
    ("SDC", "Samsung"),
    ("SHP", "Sharp"),
    ("SNY", "Sony"),
    ("VSC", "ViewSonic"),
];

/// A monitor's maker and model name from its EDID, where it has them.
pub fn edid_names(edid: &[u8]) -> (Option<String>, Option<String>) {
    const HEADER: [u8; 8] = [0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0];
    if edid.len() < 128 || edid[..8] != HEADER {
        return (None, None);
    }
    let id = u16::from_be_bytes([edid[8], edid[9]]);
    let letter = |shift: u16| {
        let n = ((id >> shift) & 0x1f) as u8;
        (1..=26).contains(&n).then_some((b'A' + n - 1) as char)
    };
    let make = match (letter(10), letter(5), letter(0)) {
        (Some(a), Some(b), Some(c)) => {
            let code: String = [a, b, c].iter().collect();
            Some(
                MAKERS
                    .iter()
                    .find(|(k, _)| *k == code)
                    .map_or(code, |(_, name)| name.to_string()),
            )
        }
        _ => None,
    };
    // The four 18-byte descriptors; 0xfc is the monitor's name.
    let model = (0..4).find_map(|i| {
        let d = &edid[54 + i * 18..72 + i * 18];
        (d[..3] == [0, 0, 0] && d[3] == 0xfc).then(|| {
            let text: String = d[5..]
                .iter()
                .take_while(|&&b| b != b'\n')
                .map(|&b| b as char)
                .collect();
            text.trim().to_string()
        })
    });
    (make, model.filter(|m| !m.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_the_contracts_shape() {
        let o = OutputReport {
            name: "eDP-1".into(),
            make: "Apple".into(),
            model: "Built-in".into(),
            physical_mm: (286, 179),
            enabled: true,
            current: "2560x1600@60.000".into(),
            scale: 2.0,
            position: (0, 0),
            modes: vec!["2560x1600@60.000".into(), "1920x1200@60.000".into()],
        };
        assert_eq!(
            to_json(&[o]),
            "{\"outputs\":[{\"name\":\"eDP-1\",\"make\":\"Apple\",\"model\":\"Built-in\",\
             \"physical_mm\":[286,179],\"enabled\":true,\"current\":\"2560x1600@60.000\",\
             \"scale\":2.0,\"position\":[0,0],\"modes\":[\"2560x1600@60.000\",\"1920x1200@60.000\"]}]}\n"
        );
        assert_eq!(to_json(&[]), "{\"outputs\":[]}\n");
    }

    #[test]
    fn odd_names_are_escaped_and_scales_stay_floats() {
        assert_eq!(quote("a\"b\\c\n"), "\"a\\\"b\\\\c\\u000a\"");
        assert_eq!(float(1.25), "1.25");
        assert_eq!(float(1.0), "1.0");
    }

    fn edid(code: &[u8; 3], name: &str) -> Vec<u8> {
        let mut e = vec![0u8; 128];
        e[..8].copy_from_slice(&[0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0]);
        let n = |c: u8| (c - b'A' + 1) as u16;
        let id = (n(code[0]) << 10) | (n(code[1]) << 5) | n(code[2]);
        e[8..10].copy_from_slice(&id.to_be_bytes());
        // Second descriptor: the name.
        let d = 54 + 18;
        e[d + 3] = 0xfc;
        let mut text = name.as_bytes().to_vec();
        text.push(b'\n');
        text.resize(13, b' ');
        e[d + 5..d + 18].copy_from_slice(&text);
        e
    }

    #[test]
    fn reads_maker_and_name_from_the_edid() {
        assert_eq!(
            edid_names(&edid(b"DEL", "DELL U2720Q")),
            (Some("Dell".into()), Some("DELL U2720Q".into()))
        );
        assert_eq!(
            edid_names(&edid(b"XYZ", "")),
            (Some("XYZ".into()), None),
            "unknown makers keep their code"
        );
        assert_eq!(edid_names(&[1, 2, 3]), (None, None));
    }
}
