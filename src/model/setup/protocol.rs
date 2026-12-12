//! Messages between the login screen and `safyre-setup-helper`: one JSON
//! object per line over a Unix socket. Pure data and codec.

use std::fmt;

use serde::{Deserialize, Serialize};

pub const SOCKET: &str = "/run/safyre/setup.sock";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SetupRequest {
    Status,
    WifiList,
    WifiJoin {
        ssid: String,
        password: Option<String>,
    },
    CreateAccount {
        display: String,
        password: String,
    },
}

// Hand-written so a typed password can never reach a log.
impl fmt::Debug for SetupRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SetupRequest::Status => f.write_str("Status"),
            SetupRequest::WifiList => f.write_str("WifiList"),
            SetupRequest::WifiJoin { ssid, password } => f
                .debug_struct("WifiJoin")
                .field("ssid", ssid)
                .field(
                    "password",
                    &format_args!(
                        "{}",
                        if password.is_some() {
                            "<hidden>"
                        } else {
                            "None"
                        }
                    ),
                )
                .finish(),
            SetupRequest::CreateAccount { display, .. } => f
                .debug_struct("CreateAccount")
                .field("display", display)
                .field("password", &format_args!("<hidden>"))
                .finish(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Network {
    pub ssid: String,
    pub secured: bool,
    /// 0 to 100.
    pub signal: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SetupResponse {
    Status { online: bool },
    Networks { list: Vec<Network> },
    Joined,
    Created { account: String },
    Refused { why: String },
}

fn line<T: Serialize>(v: &T) -> String {
    let mut s = serde_json::to_string(v).expect("setup message serializes");
    s.push('\n');
    s
}

pub fn encode(r: &SetupRequest) -> String {
    line(r)
}

pub fn decode_response(line: &str) -> Result<SetupResponse, String> {
    serde_json::from_str(line.trim()).map_err(|e| e.to_string())
}

pub fn decode_request(line: &str) -> Result<SetupRequest, String> {
    serde_json::from_str(line.trim()).map_err(|e| e.to_string())
}

pub fn encode_response(r: &SetupResponse) -> String {
    line(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reqs() -> Vec<SetupRequest> {
        vec![
            SetupRequest::Status,
            SetupRequest::WifiList,
            SetupRequest::WifiJoin {
                ssid: "home".into(),
                password: Some("hunter2".into()),
            },
            SetupRequest::WifiJoin {
                ssid: "open".into(),
                password: None,
            },
            SetupRequest::CreateAccount {
                display: "Ada".into(),
                password: "hunter2".into(),
            },
        ]
    }

    #[test]
    fn requests_round_trip() {
        for r in reqs() {
            let s = encode(&r);
            assert!(s.ends_with('\n') && !s[..s.len() - 1].contains('\n'));
            assert_eq!(decode_request(&s).unwrap(), r);
        }
    }

    #[test]
    fn responses_round_trip() {
        let all = vec![
            SetupResponse::Status { online: true },
            SetupResponse::Networks {
                list: vec![Network {
                    ssid: "home".into(),
                    secured: true,
                    signal: 80,
                }],
            },
            SetupResponse::Joined,
            SetupResponse::Created {
                account: "ada".into(),
            },
            SetupResponse::Refused { why: "no".into() },
        ];
        for r in all {
            let s = encode_response(&r);
            assert!(s.ends_with('\n'));
            assert_eq!(decode_response(&s).unwrap(), r);
        }
    }

    #[test]
    fn wire_shape() {
        assert_eq!(
            encode(&SetupRequest::WifiList),
            "{\"type\":\"wifi_list\"}\n"
        );
    }

    #[test]
    fn debug_hides_passwords() {
        for r in reqs() {
            assert!(!format!("{r:?}").contains("hunter2"), "{r:?}");
        }
        let open = SetupRequest::WifiJoin {
            ssid: "open".into(),
            password: None,
        };
        assert!(format!("{open:?}").contains("None"));
    }

    #[test]
    fn unknown_type_is_err() {
        assert!(decode_request("{\"type\":\"nope\"}").is_err());
        assert!(decode_response("{\"type\":\"nope\"}").is_err());
        assert!(decode_request("garbage").is_err());
    }
}
