//! The minimum build-data loader for M1-002: read the committed 1.0.2.1 file, reject a
//! `to measure` in a required field, and refuse an unknown build (D12, ADR-0022).
//!
//! The full schema (limits, spawn, program, complete native table) lands with M2-002.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use crate::error::{Error, Result};
use crate::identity::BuildId;
use crate::scan::ScanParams;

/// The build-data schema version this crate understands.
pub const BUILD_SCHEMA: u64 = 1;
/// The marker for a field that no spike has measured yet.
pub const TO_MEASURE: &str = "to measure";
/// The keys of `[seats]`, in the order the seats have on the wire.
const SEAT_NAMES: [&str; 4] = ["driver", "front_right", "rear_left", "rear_right"];
const EMBEDDED_BUILD_RAW: &str =
    include_str!("../../../../data/builds/1794606036-7e4cf638cd8febe3.toml");

/// `[identity]` values from the mapped image (currently provisional reference values pending
/// in-game verification).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdentityData {
    /// PE `TimeDateStamp`.
    pub timestamp: u32,
    /// SHA-256 of the PE headers.
    pub headers_sha256: [u8; 32],
    /// CodeView GUID as stored.
    pub codeview_guid: [u8; 16],
    /// CodeView age.
    pub codeview_age: u32,
    /// PDB name suffix selector.
    pub pdb_name: String,
    /// Minimum accepted `SizeOfImage`.
    pub image_size_min: usize,
}

/// `[scan]` constants and scan metadata (currently provisional reference values pending in-game
/// verification).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanData {
    /// Functions shorter than this are skipped.
    pub min_function_len: usize,
    /// The four bytes of the `argc` probe.
    pub argc_probe: [u8; 4],
    /// Probe search window in bytes.
    pub argc_probe_window: usize,
    /// Branch search window from the probe start.
    pub branch_window: usize,
    /// Cold-block id search window.
    pub id_window: usize,
    /// Required bytes remaining in `.text` for a cold block.
    pub cold_block_min: usize,
    /// Minimum bound ids before the client refuses to start.
    pub min_bound_natives: usize,
    /// Reference bound count for this build, log only.
    pub expected_natives: usize,
    /// `.pdata` entry count (provisional reference value pending in-game verification).
    pub pdata_entries: Option<u64>,
    /// Scan time in milliseconds (provisional reference value pending in-game verification).
    pub scan_time_ms: Option<u64>,
}

/// `[tick]` native names used by the temporary M1 dump.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TickData {
    /// Carrier native name.
    pub carrier: String,
    /// Frame-gate native name.
    pub frame_gate: String,
    /// Thread-probe native name.
    pub thread_probe: String,
}

/// One `[natives.<NAME>]` entry (id only in the M1 minimum schema).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeData {
    /// 64-bit native id.
    pub id: u64,
}

/// One parsed build data file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildData {
    /// Schema version, currently [`BUILD_SCHEMA`].
    pub schema: u64,
    /// Build stem `<timestamp>-<hash16>`.
    pub id: String,
    /// Human build label.
    pub label: String,
    /// Identity block.
    pub identity: IdentityData,
    /// Scan block.
    pub scan: ScanData,
    /// Tick native names.
    pub tick: TickData,
    /// Native id map.
    pub natives: BTreeMap<String, NativeData>,
    /// Where the driver, the front right, the rear left and the rear right seat are from the origin
    /// of a vehicle: right, forward and up in metres. `None` until they are measured.
    pub seats: Option<[[f32; 3]; 4]>,
}

impl BuildData {
    /// Parse and validate one build-data file.
    pub fn parse(raw: &str) -> Result<Self> {
        let root: toml::Table = toml::from_str(raw).map_err(|source| Error::InvalidField {
            field: "toml".to_owned(),
            reason: source.to_string(),
        })?;

        let schema = required_u64(&root, "schema")?;
        if schema != BUILD_SCHEMA {
            return Err(Error::UnknownSchema {
                found: schema,
                expected: BUILD_SCHEMA,
            });
        }
        let id = required_string(&root, "id")?;
        let label = required_string(&root, "label")?;

        let identity_table = require_table(&root, "identity")?;
        let timestamp = u32_from_u64(
            required_u64(identity_table, "identity.timestamp")?,
            "identity.timestamp",
        )?;
        let headers_hex = required_string(identity_table, "identity.headers_sha256")?;
        let headers_sha256 = decode_hex::<32>(&headers_hex, "identity.headers_sha256")?;
        let guid_hex = required_string(identity_table, "identity.codeview_guid")?;
        let codeview_guid = decode_hex::<16>(&guid_hex, "identity.codeview_guid")?;
        let codeview_age = u32_from_u64(
            required_u64(identity_table, "identity.codeview_age")?,
            "identity.codeview_age",
        )?;
        let pdb_name = required_string(identity_table, "identity.pdb_name")?;
        let image_size_min = required_usize(identity_table, "identity.image_size_min")?;
        let identity = IdentityData {
            timestamp,
            headers_sha256,
            codeview_guid,
            codeview_age,
            pdb_name,
            image_size_min,
        };

        let stem = format!(
            "{}-{}",
            identity.timestamp,
            encode_hex(&identity.headers_sha256[..8])
        );
        if id != stem {
            return Err(Error::IdMismatch { id, stem });
        }

        let scan_table = require_table(&root, "scan")?;
        let argc_probe_hex = required_string(scan_table, "scan.argc_probe")?;
        let argc_probe = decode_hex::<4>(&argc_probe_hex, "scan.argc_probe")?;
        let scan = ScanData {
            min_function_len: required_usize(scan_table, "scan.min_function_len")?,
            argc_probe,
            argc_probe_window: required_usize(scan_table, "scan.argc_probe_window")?,
            branch_window: required_usize(scan_table, "scan.branch_window")?,
            id_window: required_usize(scan_table, "scan.id_window")?,
            cold_block_min: required_usize(scan_table, "scan.cold_block_min")?,
            min_bound_natives: required_usize(scan_table, "scan.min_bound_natives")?,
            expected_natives: required_usize(scan_table, "scan.expected_natives")?,
            pdata_entries: optional_u64(scan_table, "scan.pdata_entries")?,
            scan_time_ms: optional_u64(scan_table, "scan.scan_time_ms")?,
        };

        let tick_table = require_table(&root, "tick")?;
        let tick = TickData {
            carrier: required_nonempty_string(tick_table, "tick.carrier")?,
            frame_gate: required_nonempty_string(tick_table, "tick.frame_gate")?,
            thread_probe: required_nonempty_string(tick_table, "tick.thread_probe")?,
        };

        let natives_table = require_table(&root, "natives")?;
        let mut natives = BTreeMap::new();
        for (name, value) in natives_table {
            let Some(entry) = value.as_table() else {
                return Err(invalid_field(format!("natives.{name}"), "expected a table"));
            };
            let field = format!("natives.{name}.id");
            let id_text = required_string(entry, &field)?;
            let native_id = parse_hex_u64(&id_text, &field)?;
            natives.insert(name.clone(), NativeData { id: native_id });
        }

        for (field, name) in [
            ("tick.carrier", tick.carrier.as_str()),
            ("tick.frame_gate", tick.frame_gate.as_str()),
            ("tick.thread_probe", tick.thread_probe.as_str()),
        ] {
            if !natives.contains_key(name) {
                return Err(invalid_field(
                    field,
                    format!("native `{name}` is missing from [natives]"),
                ));
            }
        }

        Ok(Self {
            schema,
            id,
            label,
            identity,
            scan,
            tick,
            natives,
            seats: parse_seats(&root)?,
        })
    }

    /// Look up the embedded build matching `id`; refuse any other build.
    pub fn load_embedded(id: &BuildId) -> Result<&'static BuildData> {
        static EMBEDDED: OnceLock<std::result::Result<BuildData, String>> = OnceLock::new();
        let parsed = EMBEDDED.get_or_init(|| {
            BuildData::parse(EMBEDDED_BUILD_RAW).map_err(|error| error.to_string())
        });
        let data = match parsed {
            Ok(data) => data,
            Err(message) => {
                return Err(invalid_field(
                    "embedded build data".to_owned(),
                    message.clone(),
                ));
            }
        };
        if data.matches(id) {
            Ok(data)
        } else {
            Err(Error::UnknownBuild {
                build: id.stem(),
                known: data.id.clone(),
            })
        }
    }

    /// Whether this file's identity equals `id`.
    pub fn matches(&self, id: &BuildId) -> bool {
        self.identity.timestamp == id.timestamp
            && self.identity.headers_sha256 == id.headers_sha256
            && self.identity.codeview_guid == id.guid
            && self.identity.codeview_age == id.age
    }

    /// The scan constants as [`ScanParams`].
    pub fn scan_params(&self) -> ScanParams {
        ScanParams {
            min_function_len: self.scan.min_function_len,
            argc_probe: self.scan.argc_probe,
            argc_probe_window: self.scan.argc_probe_window,
            branch_window: self.scan.branch_window,
            id_window: self.scan.id_window,
            cold_block_min: self.scan.cold_block_min,
        }
    }

    /// Resolve a native name to its id.
    pub fn native_id(&self, name: &str) -> Option<u64> {
        self.natives.get(name).map(|native| native.id)
    }

    /// The carrier, frame-gate and thread-probe names in that order.
    pub fn required_names(&self) -> [&str; 3] {
        [
            self.tick.carrier.as_str(),
            self.tick.frame_gate.as_str(),
            self.tick.thread_probe.as_str(),
        ]
    }
}

fn invalid_field(field: impl Into<String>, reason: impl Into<String>) -> Error {
    Error::InvalidField {
        field: field.into(),
        reason: reason.into(),
    }
}

fn require_table<'a>(root: &'a toml::Table, name: &str) -> Result<&'a toml::Table> {
    match root.get(name) {
        Some(toml::Value::Table(table)) => Ok(table),
        Some(_) => Err(invalid_field(name, "expected a table")),
        None => Err(invalid_field(name, "missing")),
    }
}

/// Reads `[seats]`. All four are measured together: one alone would put a passenger in the driver.
fn parse_seats(root: &toml::Table) -> Result<Option<[[f32; 3]; 4]>> {
    if !root.contains_key("seats") {
        return Ok(None);
    }
    let table = require_table(root, "seats")?;
    let mut seats = [[0.0; 3]; 4];
    for (seat, name) in seats.iter_mut().zip(SEAT_NAMES) {
        let field = format!("seats.{name}");
        match table.get(name) {
            Some(toml::Value::String(text)) if text.trim() == TO_MEASURE => return Ok(None),
            Some(toml::Value::Array(axes)) if axes.len() == seat.len() => {
                for (out, axis) in seat.iter_mut().zip(axes) {
                    let metres = axis.as_float().filter(|metres| metres.is_finite());
                    let metres = metres
                        .ok_or_else(|| invalid_field(field.as_str(), "expected three floats"))?;
                    *out = metres as f32;
                }
            }
            Some(_) => return Err(invalid_field(field, "expected three floats")),
            None => return Err(invalid_field(field, "missing")),
        }
    }
    Ok(Some(seats))
}

fn required_string(table: &toml::Table, field: &str) -> Result<String> {
    match table.get(field.rsplit('.').next().unwrap_or(field)) {
        Some(toml::Value::String(text)) => {
            if text.trim() == TO_MEASURE {
                Err(Error::ToMeasure {
                    field: field.to_owned(),
                })
            } else {
                Ok(text.clone())
            }
        }
        Some(_) => Err(invalid_field(field, "expected a string")),
        None => Err(invalid_field(field, "missing")),
    }
}

fn required_nonempty_string(table: &toml::Table, field: &str) -> Result<String> {
    let text = required_string(table, field)?;
    if text.is_empty() {
        return Err(invalid_field(field, "must not be empty"));
    }
    Ok(text)
}

fn required_u64(table: &toml::Table, field: &str) -> Result<u64> {
    match table.get(field.rsplit('.').next().unwrap_or(field)) {
        Some(toml::Value::Integer(value)) if *value >= 0 => Ok(*value as u64),
        Some(toml::Value::String(text)) if text.trim() == TO_MEASURE => Err(Error::ToMeasure {
            field: field.to_owned(),
        }),
        Some(_) => Err(invalid_field(field, "expected a non-negative integer")),
        None => Err(invalid_field(field, "missing")),
    }
}

fn optional_u64(table: &toml::Table, field: &str) -> Result<Option<u64>> {
    match table.get(field.rsplit('.').next().unwrap_or(field)) {
        None => Ok(None),
        Some(toml::Value::Integer(value)) if *value >= 0 => Ok(Some(*value as u64)),
        Some(toml::Value::String(text)) if text.trim() == TO_MEASURE => Err(Error::ToMeasure {
            field: field.to_owned(),
        }),
        Some(_) => Err(invalid_field(field, "expected a non-negative integer")),
    }
}

fn required_usize(table: &toml::Table, field: &str) -> Result<usize> {
    let value = required_u64(table, field)?;
    usize::try_from(value).map_err(|_| invalid_field(field, "value does not fit in usize"))
}

fn u32_from_u64(value: u64, field: &str) -> Result<u32> {
    u32::try_from(value).map_err(|_| invalid_field(field, "value does not fit in u32"))
}

fn decode_hex<const N: usize>(text: &str, field: &str) -> Result<[u8; N]> {
    if text.len() != N * 2 {
        return Err(invalid_field(
            field,
            format!("expected {} hex characters", N * 2),
        ));
    }
    let mut out = [0u8; N];
    for (index, byte) in out.iter_mut().enumerate() {
        let pair = &text[index * 2..index * 2 + 2];
        *byte = u8::from_str_radix(pair, 16)
            .map_err(|_| invalid_field(field, "expected hexadecimal digits"))?;
    }
    Ok(out)
}

fn parse_hex_u64(text: &str, field: &str) -> Result<u64> {
    let trimmed = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    if trimmed.is_empty() || !trimmed.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid_field(field, "expected a hexadecimal id"));
    }
    u64::from_str_radix(trimmed, 16).map_err(|_| invalid_field(field, "expected a hexadecimal id"))
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{BuildData, TO_MEASURE};
    use crate::error::Error;
    use crate::identity::BuildId;

    const RAW: &str = include_str!("../../../../data/builds/1794606036-7e4cf638cd8febe3.toml");

    #[test]
    fn parses_committed_1021_file() {
        let data = BuildData::parse(RAW).expect("1.0.2.1 build data parses");
        assert_eq!(data.identity.timestamp, 1_794_606_036);
        assert_eq!(data.identity.codeview_age, 1);
        assert_eq!(data.scan.min_bound_natives, 6_800);
        assert_eq!(data.scan.pdata_entries, Some(299_257));
        assert_eq!(data.scan.scan_time_ms, Some(16));
        assert_eq!(
            data.required_names(),
            ["PLAYER_PED_ID", "GET_FRAME_COUNT", "GET_ID_OF_THIS_THREAD"]
        );
        assert_eq!(data.native_id("PLAYER_PED_ID"), Some(0x6471_f11f_f69d_8a77));
    }

    #[test]
    fn seats_are_there_once_all_are_measured() {
        let data = BuildData::parse(RAW).expect("the committed file");
        assert_eq!(data.seats, None, "to measure");

        let (rest, _) = RAW.split_once("[seats]").expect("the block is the last");
        let with = |seats: &str| BuildData::parse(&format!("{rest}{seats}"));
        assert_eq!(with("").expect("no block").seats, None);
        let measured = "[seats]\ndriver = [-0.4, 0.2, 0.3]\nfront_right = [0.4, 0.2, 0.3]\n\
                        rear_left = [-0.4, -0.8, 0.3]\nrear_right = [0.4, -0.8, 0.3]\n";
        let seats = with(measured).expect("measured").seats.expect("four");
        assert_eq!(seats[0], [-0.4, 0.2, 0.3]);
        assert_eq!(seats[3], [0.4, -0.8, 0.3]);
        for (from, to) in [("front_right", "front"), (", 0.3]", "]"), ("0.3]", "nan]")] {
            let error = with(&measured.replacen(from, to, 1)).expect_err("broken");
            assert!(matches!(error, Error::InvalidField { .. }), "{error}");
        }
    }

    #[test]
    fn rejects_to_measure_and_unknown_schema() {
        let marker = "headers_sha256 = \"";
        let start = RAW.find(marker).expect("header hash line") + marker.len();
        let end = RAW[start..].find('"').expect("closing quote") + start;
        let to_measure = format!("{}{}{}", &RAW[..start], TO_MEASURE, &RAW[end..]);
        let error = BuildData::parse(&to_measure).expect_err("to measure must reject");
        assert!(matches!(error, Error::ToMeasure { .. }), "{error}");

        let unknown = RAW.replacen("schema = 1", "schema = 2", 1);
        let error = BuildData::parse(&unknown).expect_err("schema 2 must reject");
        assert!(
            matches!(
                error,
                Error::UnknownSchema {
                    found: 2,
                    expected: 1
                }
            ),
            "{error}"
        );
    }

    fn replace_field(raw: &str, key: &str, value: &str) -> String {
        let prefix = format!("{key} =");
        let mut found = false;
        let out = raw
            .lines()
            .map(|line| {
                if line.trim_start().starts_with(&prefix) {
                    found = true;
                    format!("{key} = {value}")
                } else {
                    line.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(found, "field {key} not found");
        out
    }

    #[test]
    fn rejects_id_that_does_not_match_the_identity_stem() {
        let wrong = RAW.replacen(
            "id = \"1794606036-7e4cf638cd8febe3\"",
            "id = \"1794606037-7e4cf638cd8febe3\"",
            1,
        );
        let error = BuildData::parse(&wrong).expect_err("mismatched id must reject");
        assert!(
            matches!(
                &error,
                Error::IdMismatch { id, stem }
                    if id == "1794606037-7e4cf638cd8febe3"
                        && stem == "1794606036-7e4cf638cd8febe3"
            ),
            "{error}"
        );
    }

    #[test]
    fn rejects_a_tick_native_missing_from_natives() {
        let wrong = replace_field(RAW, "carrier", "\"MISSING_CARRIER\"");
        let error = BuildData::parse(&wrong).expect_err("missing native must reject");
        assert!(
            matches!(
                &error,
                Error::InvalidField { field, reason }
                    if field == "tick.carrier" && reason.contains("MISSING_CARRIER")
            ),
            "{error}"
        );
    }

    #[test]
    fn rejects_to_measure_in_scan_fields() {
        for field in [
            "min_function_len",
            "argc_probe",
            "argc_probe_window",
            "branch_window",
            "id_window",
            "cold_block_min",
            "min_bound_natives",
            "expected_natives",
            "pdata_entries",
            "scan_time_ms",
        ] {
            let wrong = replace_field(RAW, field, &format!("\"{TO_MEASURE}\""));
            let error = BuildData::parse(&wrong).expect_err("to measure must reject");
            assert!(
                matches!(
                    &error,
                    Error::ToMeasure { field: found } if found == &format!("scan.{field}")
                ),
                "{field}: {error}"
            );
        }
    }

    #[test]
    fn rejects_a_signed_hex_id() {
        for signed in [
            "+6471F11FF69D8A77",
            "-6471F11FF69D8A77",
            "0x+6471F11FF69D8A77",
        ] {
            let wrong = RAW.replacen(
                "id = \"0x6471F11FF69D8A77\"",
                &format!("id = \"{signed}\""),
                1,
            );
            let error = BuildData::parse(&wrong).expect_err("signed hex id must reject");
            assert!(
                matches!(
                    &error,
                    Error::InvalidField { field, .. } if field == "natives.PLAYER_PED_ID.id"
                ),
                "{signed}: {error}"
            );
        }
    }

    #[test]
    fn embedded_lookup_refuses_an_unknown_build() {
        let data = BuildData::parse(RAW).expect("parse");
        let matching = BuildId {
            timestamp: data.identity.timestamp,
            headers_sha256: data.identity.headers_sha256,
            guid: data.identity.codeview_guid,
            age: data.identity.codeview_age,
        };
        assert_eq!(
            BuildData::load_embedded(&matching).expect("known build").id,
            data.id
        );
        let unknown = BuildId {
            timestamp: matching.timestamp.wrapping_add(1),
            ..matching
        };
        let error = BuildData::load_embedded(&unknown).expect_err("unknown build");
        assert!(matches!(error, Error::UnknownBuild { .. }), "{error}");
        assert!(error.to_string().contains("known builds"), "{error}");
    }
}
