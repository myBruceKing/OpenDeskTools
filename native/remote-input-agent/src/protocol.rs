use serde::{Deserialize, Serialize};

pub const TARGETS: [u16; 14] = [
    0x28, 0x35, 0x3e, 0x4a, 0x4f, 0x50, 0x51, 0x52, 0x65, 0x66, 0x7f, 0x80, 0x81, 0xf1,
];
pub const MAX_LINE: usize = 1024;
pub const IOCTL: u32 = 0x8001_8483;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub protocol: u32,
    pub pid: u32,
    pub port: u16,
    pub token: String,
    #[serde(default)]
    pub passthrough: Vec<u16>,
}

pub fn parse_config(bytes: &[u8], pid: u32) -> Result<Config, &'static str> {
    if bytes.len() > 4096 {
        return Err("config exceeds limit");
    }
    let config: Config = serde_json::from_slice(bytes).map_err(|_| "invalid config")?;
    if config.protocol != 3
        || config.pid != pid
        || config.port == 0
        || config.token.is_empty()
        || config.token.len() > 128
        || config
            .passthrough
            .iter()
            .any(|usage| !TARGETS.contains(usage) || *usage == 0x3e)
        || config.passthrough.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err("config identity or protocol mismatch");
    }
    Ok(config)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Report {
    slots: [u16; 3],
    len: usize,
}

impl Report {
    pub fn usages(&self) -> &[u16] {
        &self.slots[..self.len]
    }
}

pub fn decode_report(input: &[u8; 8], output: &[u8; 9]) -> Option<Report> {
    if input[4..6] != [2, 1] || output[..3] != [1, 0, 0] {
        return None;
    }
    let mut report = Report::default();
    for slot in output[3..].chunks_exact(2) {
        let usage = u16::from_le_bytes([slot[0], slot[1]]);
        if TARGETS.contains(&usage) && !report.usages().contains(&usage) {
            report.slots[report.len] = usage;
            report.len += 1;
        }
    }
    report.slots[..report.len].sort_unstable();
    Some(report)
}

pub fn clear_known_slots(original: &[u8; 9], passthrough: &[u16]) -> [u8; 9] {
    let mut patched = *original;
    for slot in patched[3..].chunks_exact_mut(2) {
        let usage = u16::from_le_bytes([slot[0], slot[1]]);
        if TARGETS.contains(&usage) && !passthrough.contains(&usage) {
            slot.copy_from_slice(&[0, 0]);
        }
    }
    patched
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Command {
    Renew {},
    Bye {},
}

pub fn decode_command(bytes: &[u8]) -> Result<Command, &'static str> {
    if bytes.len() > MAX_LINE {
        return Err("command exceeds limit");
    }
    serde_json::from_slice(bytes).map_err(|_| "invalid command")
}

#[derive(Serialize)]
pub struct Hello<'a> {
    pub r#type: &'static str,
    pub protocol: u32,
    pub token: &'a str,
    pub pid: u32,
    pub targets: &'static [u16],
    pub passthrough: &'a [u16],
    #[serde(rename = "hookReady")]
    pub hook_ready: bool,
    pub backend: &'static str,
    #[serde(rename = "captureMode")]
    pub capture_mode: &'static str,
}

pub fn hello(config: &Config) -> Hello<'_> {
    Hello {
        r#type: "hello",
        protocol: 3,
        token: &config.token,
        pid: config.pid,
        targets: &TARGETS,
        passthrough: &config.passthrough,
        hook_ready: true,
        backend: "native-rust-v3",
        capture_mode: "selective",
    }
}

#[derive(Serialize)]
pub struct ReportMessage<'a> {
    pub r#type: &'static str,
    pub usages: &'a [u16],
    pub passthrough: Vec<u16>,
    #[serde(rename = "originalBlocked")]
    pub original_blocked: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_policy_is_bounded_known_unique_and_cannot_release_the_voice_key() {
        for policy in [serde_json::json!([0x4a, 0x65, 0x66]), serde_json::json!([])] {
            let bytes = serde_json::to_vec(&serde_json::json!({"protocol":3,"pid":42,"port":1234,"token":"test","passthrough":policy})).unwrap();
            assert!(parse_config(&bytes, 42).is_ok());
        }
        for policy in [
            serde_json::json!([0x3e]),
            serde_json::json!([0x99]),
            serde_json::json!([0x4a, 0x4a]),
            serde_json::json!([0x66, 0x4a]),
        ] {
            let bytes = serde_json::to_vec(&serde_json::json!({"protocol":3,"pid":42,"port":1234,"token":"test","passthrough":policy})).unwrap();
            assert!(parse_config(&bytes, 42).is_err());
        }
        assert!(
            parse_config(br#"{"protocol":2,"pid":42,"port":1234,"token":"test"}"#, 42).is_err()
        );
    }

    #[test]
    fn config_identity_and_protocol_are_checked_at_entry() {
        let valid = br#"{"protocol":3,"pid":42,"port":1234,"token":"test-only"}"#;
        assert!(parse_config(valid, 42).is_ok());
        assert!(parse_config(valid, 43).is_err());
        for invalid in [
            br#"{"protocol":1,"pid":42,"port":1234,"token":"x"}"#.as_slice(),
            br#"{"protocol":3,"pid":42,"port":0,"token":"x"}"#,
            br#"{"protocol":3,"pid":42,"port":1234,"token":""}"#,
            br#"{"protocol":3,"pid":42,"port":1234,"token":"x","extra":true}"#,
        ] {
            assert!(parse_config(invalid, 42).is_err());
        }
    }

    #[test]
    fn report_decodes_three_slots_sorted_deduplicated_and_keeps_voice_without_rewriting() {
        let input = [0, 0, 0, 0, 2, 1, 0, 0];
        let output = [1, 0, 0, 0xf1, 0, 0x3e, 0, 0x80, 0];
        assert_eq!(
            decode_report(&input, &output).unwrap().usages(),
            &[0x3e, 0x80, 0xf1]
        );
        assert_eq!(output, [1, 0, 0, 0xf1, 0, 0x3e, 0, 0x80, 0]);
        assert_eq!(
            decode_report(&input, &[1, 0, 0, 128, 0, 128, 0, 0xff, 0xff])
                .unwrap()
                .usages(),
            &[128]
        );
        assert!(decode_report(&[0; 8], &output).is_none());
        assert!(decode_report(&input, &[1, 1, 0, 128, 0, 0, 0, 0, 0]).is_none());
        assert!(decode_report(&input, &[1, 0, 0, 4, 0, 0, 0, 0, 0])
            .unwrap()
            .usages()
            .is_empty());
        for usage in TARGETS {
            assert_eq!(
                decode_report(
                    &input,
                    &[1, 0, 0, usage as u8, (usage >> 8) as u8, 0, 0, 0, 0]
                )
                .unwrap()
                .usages(),
                &[usage]
            );
            assert_eq!(
                clear_known_slots(
                    &[1, 0, 0, usage as u8, (usage >> 8) as u8, 0xab, 0xcd, 0, 0],
                    &[]
                ),
                [1, 0, 0, 0, 0, 0xab, 0xcd, 0, 0]
            );
        }
    }

    #[test]
    fn hello_is_versioned_and_commands_are_bounded_and_typed() {
        let config = parse_config(
            br#"{"protocol":3,"pid":42,"port":1234,"token":"test-only"}"#,
            42,
        )
        .unwrap();
        let value = serde_json::to_value(hello(&config)).unwrap();
        assert_eq!(value["backend"], "native-rust-v3");
        assert_eq!(value["protocol"], 3);
        assert_eq!(value["captureMode"], "selective");
        assert_eq!(value["targets"], serde_json::json!(TARGETS));
        assert_eq!(value["hookReady"], true);
        assert!(matches!(
            decode_command(br#"{"type":"renew"}"#),
            Ok(Command::Renew {})
        ));
        assert!(matches!(
            decode_command(br#"{"type":"bye"}"#),
            Ok(Command::Bye {})
        ));
        assert!(decode_command(br#"{"type":"renew","extra":1}"#).is_err());
        assert!(decode_command(&[b'x'; MAX_LINE + 1]).is_err());
    }
}
