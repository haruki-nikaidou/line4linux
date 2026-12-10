//! Plaintext payloads inside a sealed message: compact UTF-8 JSON (e2ee.md §8.4).

use std::borrow::Cow;
use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::{E2eeError, Secret32};

/// The decrypted JSON of a sealed message, by content type.
pub enum Payload {
    /// NONE (0): `{"text": …, "REPLACE"?: {…}}`
    Text {
        text: String,
        replace: Option<serde_json::Value>,
    },
    /// LOCATION (15): `{"location": {title, address, latitude, longitude, …}}`
    Location(LocationPayload),
    /// IMAGE/VIDEO/AUDIO/FILE: `{"keyMaterial": b64(KM), "fileName": …}`
    Media {
        key_material: Secret32,
        file_name: Option<String>,
    },
}

impl fmt::Debug for Payload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Text { .. } => "Payload::Text(<redacted>)",
            Self::Location(_) => "Payload::Location(<redacted>)",
            Self::Media { .. } => "Payload::Media(<redacted>)",
        })
    }
}

/// The `location` object of a LOCATION payload (Thrift `Location` field names).
#[derive(Clone, PartialEq)]
pub struct LocationPayload {
    pub title: Option<String>,
    pub address: Option<String>,
    pub latitude: f64,
    pub longitude: f64,
    pub phone: Option<String>,
    pub category_id: Option<String>,
    pub provider: Option<String>,
    pub accuracy: Option<f64>,
    pub altitude_meters: Option<f64>,
}

impl fmt::Debug for LocationPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LocationPayload(<redacted>)")
    }
}

/// JSON shape of `LocationPayload`, without adding serde impls to the public type.
#[derive(Serialize, Deserialize)]
#[serde(remote = "LocationPayload", rename_all = "camelCase")]
struct LocationJson {
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    address: Option<String>,
    latitude: f64,
    longitude: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    phone: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    category_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    accuracy: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    altitude_meters: Option<f64>,
}

#[derive(Serialize)]
struct TextOut<'a> {
    text: &'a str,
    #[serde(rename = "REPLACE", skip_serializing_if = "Option::is_none")]
    replace: Option<&'a serde_json::Value>,
}

#[derive(Serialize)]
struct LocationOut<'a> {
    #[serde(with = "LocationJson")]
    location: &'a LocationPayload,
}

#[derive(Serialize)]
struct MediaOut<'a> {
    #[serde(rename = "keyMaterial")]
    key_material: &'a str,
    #[serde(rename = "fileName", skip_serializing_if = "Option::is_none")]
    file_name: Option<&'a str>,
}

#[derive(Deserialize)]
struct TextIn {
    text: String,
    #[serde(rename = "REPLACE")]
    replace: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct LocationIn {
    #[serde(with = "LocationJson")]
    location: LocationPayload,
}

#[derive(Deserialize)]
struct MediaIn<'a> {
    #[serde(rename = "keyMaterial", borrow)]
    key_material: Cow<'a, str>,
    #[serde(rename = "fileName")]
    file_name: Option<serde_json::Value>,
}

/// Compact JSON of `payload`, as `JSON.stringify` writes it.
pub fn encode_payload(payload: &Payload) -> Zeroizing<Vec<u8>> {
    let mut out;
    let written = match payload {
        Payload::Text { text, replace } => {
            out = Zeroizing::new(Vec::with_capacity(text.len() + 16));
            serde_json::to_writer(
                &mut *out,
                &TextOut {
                    text,
                    replace: replace.as_ref(),
                },
            )
        }
        Payload::Location(location) => {
            out = Zeroizing::new(Vec::with_capacity(256));
            serde_json::to_writer(&mut *out, &LocationOut { location })
        }
        Payload::Media {
            key_material,
            file_name,
        } => {
            let mut km = Zeroizing::new(String::with_capacity(44));
            STANDARD.encode_string(key_material.expose(), &mut km);
            // Sized so the buffer never reallocates and leaves a KM copy behind: 44 bytes of
            // base64, up to 6 bytes per escaped file-name byte, and the JSON framing.
            let name_len = file_name.as_deref().map_or(0, str::len);
            out = Zeroizing::new(Vec::with_capacity(km.len() + 6 * name_len + 64));
            serde_json::to_writer(
                &mut *out,
                &MediaOut {
                    key_material: &km,
                    file_name: file_name.as_deref(),
                },
            )
        }
    };
    written.expect("serializing into a Vec cannot fail");
    out
}

/// Parses a decrypted payload. Lenient about unknown keys, strict about JSON validity and
/// about the shape that `content_type` requires.
pub fn decode_payload(content_type: i32, plaintext: &[u8]) -> Result<Payload, E2eeError> {
    let field = match content_type {
        0 => "text",
        15 => "location",
        1 | 2 | 3 | 14 => "keyMaterial",
        _ => return Err(payload_error("content type is not sealable")),
    };
    let invalid = || payload_error(&format!("{field} missing or invalid"));
    // serde's derived structs also accept JSON arrays; the payload must be an object.
    if plaintext.trim_ascii_start().first() != Some(&b'{') {
        return Err(invalid());
    }
    match content_type {
        0 => {
            let TextIn { text, replace } =
                serde_json::from_slice(plaintext).map_err(|_| invalid())?;
            Ok(Payload::Text { text, replace })
        }
        15 => {
            let LocationIn { location } =
                serde_json::from_slice(plaintext).map_err(|_| invalid())?;
            Ok(Payload::Location(location))
        }
        _ => {
            let MediaIn {
                key_material,
                file_name,
            } = serde_json::from_slice(plaintext).map_err(|_| invalid())?;
            let key_material = decode_key_material(key_material).ok_or_else(invalid)?;
            let file_name = match file_name {
                None => None,
                Some(serde_json::Value::String(name)) => Some(name),
                Some(_) => return Err(payload_error("fileName missing or invalid")),
            };
            Ok(Payload::Media {
                key_material,
                file_name,
            })
        }
    }
}

/// Standard base64 of exactly 32 bytes, decoded without leaving copies outside zeroizing
/// buffers.
fn decode_key_material(encoded: Cow<'_, str>) -> Option<Secret32> {
    let decoded = decode_key_material_str(&encoded);
    // Owned only when the JSON string had escapes; wipe that copy too.
    if let Cow::Owned(copy) = encoded {
        drop(Zeroizing::new(copy));
    }
    decoded
}

fn decode_key_material_str(encoded: &str) -> Option<Secret32> {
    // `decode_slice` refuses inputs whose decoded size might exceed the buffer.
    let mut buf = Zeroizing::new([0u8; 48]);
    let len = STANDARD.decode_slice(encoded, &mut buf[..]).ok()?;
    if len != 32 {
        return None;
    }
    let mut key_material = Secret32::from_bytes([0; 32]);
    key_material.expose_mut().copy_from_slice(&buf[..32]);
    Some(key_material)
}

fn payload_error(what: &str) -> E2eeError {
    E2eeError::Payload(what.to_owned())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn assert_same(a: &Payload, b: &Payload) {
        match (a, b) {
            (
                Payload::Text {
                    text: t1,
                    replace: r1,
                },
                Payload::Text {
                    text: t2,
                    replace: r2,
                },
            ) => {
                assert_eq!(t1, t2);
                assert_eq!(r1, r2);
            }
            (Payload::Location(l1), Payload::Location(l2)) => assert!(l1 == l2),
            (
                Payload::Media {
                    key_material: k1,
                    file_name: f1,
                },
                Payload::Media {
                    key_material: k2,
                    file_name: f2,
                },
            ) => {
                assert_eq!(k1.expose(), k2.expose());
                assert_eq!(f1, f2);
            }
            _ => panic!("payload variants differ: {a:?} vs {b:?}"),
        }
    }

    fn round_trip(content_type: i32, payload: &Payload) {
        let encoded = encode_payload(payload);
        let decoded = decode_payload(content_type, &encoded).expect("decodes");
        assert_same(payload, &decoded);
    }

    fn assert_payload_err(result: Result<Payload, E2eeError>) {
        assert!(
            matches!(result, Err(E2eeError::Payload(_))),
            "expected Payload error, got {result:?}"
        );
    }

    fn sample_location() -> LocationPayload {
        LocationPayload {
            title: Some("Tokyo Tower".into()),
            address: Some("4-2-8 Shibakoen, Minato".into()),
            latitude: 35.6586,
            longitude: 139.7454,
            phone: Some("+81-3-0000-0000".into()),
            category_id: Some("cat-1".into()),
            provider: Some("GOOGLE".into()),
            accuracy: Some(12.5),
            altitude_meters: Some(-3.0),
        }
    }

    #[test]
    fn variants_round_trip() {
        round_trip(
            0,
            &Payload::Text {
                text: "hi \"there\"\n✓".into(),
                replace: None,
            },
        );
        round_trip(
            0,
            &Payload::Text {
                text: "(sticker)".into(),
                replace: Some(json!({"sticon": {"resources": [{"S": 0, "E": 9}]}})),
            },
        );
        round_trip(15, &Payload::Location(sample_location()));
        round_trip(
            15,
            &Payload::Location(LocationPayload {
                title: None,
                address: None,
                latitude: 0.0,
                longitude: -1.5,
                phone: None,
                category_id: None,
                provider: None,
                accuracy: None,
                altitude_meters: None,
            }),
        );
        for content_type in [1, 2, 3, 14] {
            round_trip(
                content_type,
                &Payload::Media {
                    key_material: Secret32::from_bytes(std::array::from_fn(|i| i as u8)),
                    file_name: Some("photo \"1\".jpg".into()),
                },
            );
        }
        round_trip(
            14,
            &Payload::Media {
                key_material: Secret32::from_bytes([0xff; 32]),
                file_name: None,
            },
        );
    }

    #[test]
    fn text_encodes_compactly() {
        let encoded = encode_payload(&Payload::Text {
            text: "hi".into(),
            replace: None,
        });
        assert_eq!(&encoded[..], br#"{"text":"hi"}"#);
    }

    #[test]
    fn media_encodes_standard_base64() {
        let encoded = encode_payload(&Payload::Media {
            key_material: Secret32::from_bytes(std::array::from_fn(|i| i as u8)),
            file_name: Some("a.jpg".into()),
        });
        assert_eq!(
            &encoded[..],
            br#"{"keyMaterial":"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=","fileName":"a.jpg"}"#
        );
    }

    #[test]
    fn location_uses_thrift_field_names() {
        let encoded = encode_payload(&Payload::Location(sample_location()));
        let value: serde_json::Value = serde_json::from_slice(&encoded).expect("valid JSON");
        let location = &value["location"];
        assert_eq!(location["categoryId"], "cat-1");
        assert_eq!(location["altitudeMeters"], -3.0);
        assert_eq!(location["latitude"], 35.6586);
    }

    #[test]
    fn short_key_material_is_rejected() {
        let km31 = STANDARD.encode([7u8; 31]);
        assert_payload_err(decode_payload(
            1,
            format!(r#"{{"keyMaterial":"{km31}"}}"#).as_bytes(),
        ));
        let km33 = STANDARD.encode([7u8; 33]);
        assert_payload_err(decode_payload(
            1,
            format!(r#"{{"keyMaterial":"{km33}"}}"#).as_bytes(),
        ));
        assert_payload_err(decode_payload(1, br#"{"keyMaterial":"not base64!"}"#));
        assert_payload_err(decode_payload(1, br#"{"fileName":"a.jpg"}"#));
    }

    #[test]
    fn shape_must_match_content_type() {
        assert_payload_err(decode_payload(15, br#"{"text":"hi"}"#));
        assert_payload_err(decode_payload(
            15,
            br#"{"location":{"latitude":"1","longitude":2}}"#,
        ));
        assert_payload_err(decode_payload(0, br#"{"text":5}"#));
        assert_payload_err(decode_payload(0, br#"["hi"]"#));
        let km = STANDARD.encode([7u8; 32]);
        assert_payload_err(decode_payload(
            2,
            format!(r#"{{"keyMaterial":"{km}","fileName":3}}"#).as_bytes(),
        ));
    }

    #[test]
    fn invalid_json_is_rejected() {
        assert_payload_err(decode_payload(0, br#"{"text":"hi""#));
        assert_payload_err(decode_payload(0, br#"{"text":"hi"} trailing"#));
        assert_payload_err(decode_payload(0, b"{\"text\":\"\xff\"}"));
        assert_payload_err(decode_payload(0, b"{\"text\":\"a\x01b\"}"));
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let decoded = decode_payload(0, br#"{"text":"hi","contentType":"0","x":{"y":[1]}}"#)
            .expect("decodes");
        assert_same(
            &decoded,
            &Payload::Text {
                text: "hi".into(),
                replace: None,
            },
        );
    }

    #[test]
    fn unsealable_content_type_is_rejected() {
        assert_payload_err(decode_payload(7, br#"{"text":"hi"}"#));
    }

    // docs/src/prepare/e2ee.md §15.3 (v2 plaintext).
    #[test]
    fn v2_vector_plaintext_decodes() {
        let decoded =
            decode_payload(0, br#"{"text":"hello from pure Go V2 test vector"}"#).expect("decodes");
        assert_same(
            &decoded,
            &Payload::Text {
                text: "hello from pure Go V2 test vector".into(),
                replace: None,
            },
        );
    }

    #[test]
    fn debug_is_redacted() {
        let payload = Payload::Text {
            text: "secret words".into(),
            replace: None,
        };
        assert_eq!(format!("{payload:?}"), "Payload::Text(<redacted>)");
        assert_eq!(
            format!("{:?}", sample_location()),
            "LocationPayload(<redacted>)"
        );
    }
}
