use super::{
    BagScope, BagValue, ControlMessage, CreateDenyReason, EntityKind, HELLO_MAGIC, HELLO_MAX_BYTES,
    Hello, JOIN_TICKET_BYTES, LeaveReason, MAX_DEV_NAME_BYTES, MAX_NAME_BYTES, Owner, REJECT_AUTH,
    REJECT_BANNED, REJECT_BUILD, REJECT_CAPACITY, REJECT_PROTOCOL, Reject, RejectCode,
    ResourceFileHeader, Seat, TransferFailReason, TransferFailure, encode_control, read_control,
    read_hello,
};
use crate::error::Error;
use crate::limits::{MAX_CONTROL_FRAME, MAX_EVENT_PAYLOAD, MAX_REPLICATED_CONVAR_BYTES};
use crate::version::{
    BUILD_DATA_SCHEMA, PINNED_BITCODE_WIRE, PROTOCOL, ProtocolVersion, encode_version,
};

fn sample_hello() -> Hello {
    Hello {
        protocol: PROTOCOL,
        bitcode: PINNED_BITCODE_WIRE,
        client_version: 0x0000_0001,
        game_build_timestamp: 1_794_606_036,
        game_build_hash: 0x0123_4567_89AB_CDEF,
        dev_name: Some("n".repeat(MAX_DEV_NAME_BYTES)),
        ticket: Some(vec![0xA5; JOIN_TICKET_BYTES]),
    }
}

#[test]
fn hello_max_name_and_ticket_round_trip_field_for_field() {
    let hello = sample_hello();
    let bytes = hello.encode().expect("encode max hello");
    assert!(bytes.len() <= HELLO_MAX_BYTES);
    assert_eq!(&bytes[..4], &HELLO_MAGIC.to_le_bytes());
    let decoded = read_hello(&bytes).expect("decode max hello");
    assert_eq!(decoded, hello);
    assert_eq!(
        decoded.dev_name.as_deref().map(str::len),
        Some(MAX_DEV_NAME_BYTES)
    );
    assert_eq!(
        decoded.ticket.as_deref().map(<[u8]>::len),
        Some(JOIN_TICKET_BYTES)
    );
}

#[test]
fn hello_dev_name_layout_matches_networking_example() {
    let hello = Hello {
        protocol: PROTOCOL,
        bitcode: PINNED_BITCODE_WIRE,
        client_version: 1,
        game_build_timestamp: 1_794_606_036,
        game_build_hash: 0,
        dev_name: Some("bot-1".to_owned()),
        ticket: None,
    };
    let bytes = hello.encode().expect("encode dev hello");
    // Header is 24 bytes; the 5-byte name length is one byte `05`, then
    // "bot-1", then the two-byte absent ticket length.
    assert_eq!(&bytes[24..25], &[5]);
    assert_eq!(&bytes[25..30], b"bot-1");
    assert_eq!(&bytes[30..32], &[0, 0]);
}

#[test]
fn hello_any_prefix_is_truncated_and_never_panics() {
    let bytes = sample_hello().encode().expect("encode max hello");
    for cut in 0..bytes.len() {
        let result = read_hello(&bytes[..cut]);
        assert!(result.is_err(), "prefix {cut} decoded");
        assert!(matches!(
            result,
            Err(Error::Truncated { .. }) | Err(Error::InvalidTicketLength { .. })
        ));
    }
    let truncated = read_hello(&bytes[..bytes.len() - 1]);
    assert!(truncated.is_err(), "hello truncated by one byte decoded");
}

#[test]
fn hello_bad_magic_is_rejected() {
    let mut bytes = sample_hello().encode().expect("encode max hello");
    bytes[0] ^= 0xFF;
    let result = Hello::decode(&bytes);
    assert_eq!(
        result,
        Err(Error::BadMagic {
            found: HELLO_MAGIC ^ 0x0000_00FF,
        })
    );
}

#[test]
fn hello_trailing_bytes_and_bad_lengths_are_rejected() {
    let mut bytes = sample_hello().encode().expect("encode max hello");
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert_eq!(
        read_hello(&trailing),
        Err(Error::TrailingBytes { extra: 1 })
    );

    // Over-cap name: 257 bytes, encoded with the extended marker.
    let name_hi = [255, 1, 1]; // marker, u16 = 0x0101 = 257
    bytes.truncate(24);
    bytes.extend_from_slice(&name_hi);
    bytes.extend_from_slice(&vec![b'x'; 257]);
    bytes.extend_from_slice(&0u16.to_le_bytes());
    assert_eq!(
        read_hello(&bytes),
        Err(Error::DevNameTooLong { len: 257, max: 256 })
    );

    // Invalid UTF-8 name.
    let mut invalid = sample_hello().encode().expect("encode max hello");
    let name_offset = 24 + 3; // marker 0xFF + u16 length
    invalid[name_offset] = 0xFF;
    assert_eq!(read_hello(&invalid), Err(Error::InvalidDevNameUtf8));

    // Ticket length other than 0 or 163.
    let mut bad_ticket = Hello {
        protocol: PROTOCOL,
        bitcode: PINNED_BITCODE_WIRE,
        client_version: 1,
        game_build_timestamp: 0,
        game_build_hash: 0,
        dev_name: None,
        ticket: None,
    }
    .encode()
    .expect("encode absent hello");
    let ticket_len_offset = 24 + 1;
    bad_ticket[ticket_len_offset] = 1;
    assert_eq!(
        read_hello(&bad_ticket),
        Err(Error::InvalidTicketLength {
            len: 1,
            expected: 163
        })
    );
}

#[test]
fn hello_encode_rejects_over_cap_fields_and_oversize_input() {
    let too_long = Hello {
        dev_name: Some("n".repeat(MAX_DEV_NAME_BYTES + 1)),
        ..sample_hello()
    };
    assert_eq!(
        too_long.encode(),
        Err(Error::DevNameTooLong {
            len: MAX_DEV_NAME_BYTES + 1,
            max: MAX_DEV_NAME_BYTES,
        })
    );

    let wrong_ticket = Hello {
        ticket: Some(vec![0; JOIN_TICKET_BYTES - 1]),
        ..sample_hello()
    };
    assert_eq!(
        wrong_ticket.encode(),
        Err(Error::InvalidTicketLength {
            len: JOIN_TICKET_BYTES - 1,
            expected: JOIN_TICKET_BYTES,
        })
    );

    let mut over_cap = sample_hello().encode().expect("encode max hello");
    over_cap.resize(HELLO_MAX_BYTES + 1, 0);
    assert_eq!(
        read_hello(&over_cap),
        Err(Error::HelloTooLarge {
            len: HELLO_MAX_BYTES + 1,
            max: HELLO_MAX_BYTES,
        })
    );
}

fn round_trip(message: ControlMessage) -> ControlMessage {
    let mut out = [0u8; MAX_CONTROL_FRAME];
    let len = super::frame_control(&message, &mut out).expect("frame control");
    read_control(&out[..len]).expect("read control")
}

#[test]
fn entity_creation_and_environment_variants_round_trip_field_for_field() {
    let messages = [
        ControlMessage::EntitySpawned {
            entity: 0x0012_3456,
            kind: EntityKind::Vehicle,
            model: 0x1122_3344_5566_7788,
        },
        ControlMessage::EntityCreateRequest {
            kind: EntityKind::Ped,
            model: 0x0102_0304_0506_0708,
            position: [120.5, -44.25, 3.0],
            heading: 1.75,
        },
        ControlMessage::EntityCreateDenied {
            reason: CreateDenyReason::Disabled,
        },
        ControlMessage::SpawnFailed {
            entity: 0x0000_0007,
        },
        ControlMessage::Environment {
            version: 12,
            minute_of_day: 600,
            weather: 3,
        },
    ];

    for message in messages {
        let decoded = round_trip(message.clone());
        assert_eq!(decoded, message);
        match (decoded, &message) {
            (
                ControlMessage::EntitySpawned {
                    entity,
                    kind,
                    model,
                },
                ControlMessage::EntitySpawned {
                    entity: expected_entity,
                    kind: expected_kind,
                    model: expected_model,
                },
            ) => {
                assert_eq!(entity, *expected_entity);
                assert_eq!(kind, *expected_kind);
                assert_eq!(model, *expected_model);
            }
            (
                ControlMessage::EntityCreateRequest {
                    kind,
                    model,
                    position,
                    heading,
                },
                ControlMessage::EntityCreateRequest {
                    kind: expected_kind,
                    model: expected_model,
                    position: expected_position,
                    heading: expected_heading,
                },
            ) => {
                assert_eq!(kind, *expected_kind);
                assert_eq!(model, *expected_model);
                assert_eq!(position, *expected_position);
                assert_eq!(heading, *expected_heading);
            }
            (
                ControlMessage::EntityCreateDenied { reason },
                ControlMessage::EntityCreateDenied {
                    reason: expected_reason,
                },
            ) => assert_eq!(reason, *expected_reason),
            (
                ControlMessage::SpawnFailed { entity },
                ControlMessage::SpawnFailed {
                    entity: expected_entity,
                },
            ) => assert_eq!(entity, *expected_entity),
            (
                ControlMessage::Environment {
                    version,
                    minute_of_day,
                    weather,
                },
                ControlMessage::Environment {
                    version: expected_version,
                    minute_of_day: expected_minute,
                    weather: expected_weather,
                },
            ) => {
                assert_eq!(version, *expected_version);
                assert_eq!(minute_of_day, *expected_minute);
                assert_eq!(weather, *expected_weather);
            }
            _ => panic!("round trip changed variant"),
        }
    }
}

#[test]
fn every_other_control_variant_round_trips() {
    let messages = [
        ControlMessage::PlayerJoined {
            session: 9,
            name: "p".repeat(MAX_NAME_BYTES),
        },
        ControlMessage::PlayerLeft {
            session: 9,
            reason: LeaveReason::Timeout,
        },
        ControlMessage::EntityExit { entity: 55 },
        ControlMessage::SeatRequest {
            vehicle: 88,
            seat: Seat::Driver,
        },
        ControlMessage::SeatRelease {
            vehicle: 88,
            seat: Seat::FrontRight,
        },
        ControlMessage::SeatGranted {
            vehicle: 88,
            seat: Seat::Driver,
            vehicle_owner: Owner::Client(4),
        },
        ControlMessage::SeatDenied {
            vehicle: 88,
            seat: Seat::RearLeft,
            reason: super::DenyReason::Occupied,
        },
        ControlMessage::OwnershipRevoked {
            entity: 91,
            reason: super::TakebackReason::Speed,
        },
        ControlMessage::TimeSync {
            server_tick: 1000,
            client_tick: 999,
        },
        ControlMessage::ResourceAdvertisement(Box::new(super::AdvertisedResource {
            name: "core".to_owned(),
            version: "1.0.0".to_owned(),
            package_digest: [1; 32],
            key_id: Some("kid".to_owned()),
            signature: Some(vec![2; 8]),
            capabilities: vec!["convar.read".to_owned()],
            files: vec![super::AdvertisedFile {
                path: "client.lua".to_owned(),
                size: 10,
                sha256: [3; 32],
            }],
            part: 1,
            parts: 2,
            withheld: vec![[4; 32]],
            statement: Some(super::OperatorStatement {
                server_key: [5; 32],
                publisher_key: [6; 32],
                signature: vec![7; 64],
            }),
        })),
        ControlMessage::ResourceWantList {
            wants: vec![super::ResourceWant {
                package_digest: [4; 32],
                files: vec![super::WantFile {
                    path: "client.lua".to_owned(),
                    have: 5,
                }],
            }],
        },
        ControlMessage::ResourceTransferFailed(Box::new(TransferFailure {
            resource: "core".to_owned(),
            digest: [5; 32],
            file: Some("client.lua".to_owned()),
            reason: TransferFailReason::HashMismatch {
                expected: [6; 32],
                actual: [7; 32],
            },
        })),
        ControlMessage::ResourceStarted {
            resource: 3,
            name: "phone".to_owned(),
        },
        ControlMessage::ResourceStopped { resource: 3 },
        ControlMessage::NetEvent {
            resource: 3,
            event: 255,
            payload: vec![0xA5; MAX_EVENT_PAYLOAD],
        },
        ControlMessage::StateBag {
            bag: BagScope::Entity(9),
            key: "netWorth".to_owned(),
            value: Some(BagValue::Texts(vec!["a".to_owned(), String::new()])),
        },
        ControlMessage::StateBag {
            bag: BagScope::Global,
            key: "round".to_owned(),
            value: None,
        },
        ControlMessage::Convar {
            name: "motd".to_owned(),
            value: Some("v".repeat(MAX_REPLICATED_CONVAR_BYTES)),
        },
        ControlMessage::Convar {
            name: "motd".to_owned(),
            value: None,
        },
    ];
    for message in messages {
        assert_eq!(round_trip(message.clone()), message);
    }
}

#[test]
fn control_frame_round_trips_welcome() {
    let welcome = super::Welcome {
        session: 42,
        server_tick: 77,
        tick_hz: 30,
        snapshot_hz: 20,
        n_ped: 64,
        n_vehicle: 16,
        interp_delay_ms: 100,
        datagram_cap: 1152,
        routing_bucket: 0,
    };
    assert_eq!(
        round_trip(ControlMessage::Welcome(welcome.clone())),
        ControlMessage::Welcome(welcome)
    );
}

#[test]
fn every_reject_code_round_trips() {
    for code in RejectCode::ALL {
        let reject = Reject {
            code: code.wire(),
            server_protocol: encode_version(ProtocolVersion { major: 0, minor: 2 }),
            server_bitcode: encode_version(ProtocolVersion { major: 0, minor: 6 }),
            limit: 8,
            message: "nope".to_owned(),
        };
        let decoded = round_trip(ControlMessage::Reject(reject.clone()));
        let ControlMessage::Reject(decoded) = decoded else {
            panic!("round trip changed Reject variant");
        };
        assert_eq!(decoded, reject);
        assert_eq!(RejectCode::from_wire(decoded.code), Some(code));
        assert_eq!(u16::from(code), code.wire());
        assert_eq!(RejectCode::from_wire(0x99), None);
    }
}

#[test]
fn protocol_mismatch_message_matches_the_networking_template() {
    let server = ProtocolVersion { major: 0, minor: 2 };
    let server_bitcode = encode_version(ProtocolVersion { major: 0, minor: 6 });
    let client = ProtocolVersion { major: 0, minor: 1 };
    let client_bitcode = encode_version(ProtocolVersion { major: 0, minor: 6 });
    let expected = "SixM protocol mismatch: server speaks 0.2 (bitcode 0.6), \
this client speaks 0.1 (bitcode 0.6).\n\
Update the client with the SixM Launcher. Server limit: none.";
    assert_eq!(
        Reject::render(
            REJECT_PROTOCOL,
            encode_version(server),
            server_bitcode,
            0,
            encode_version(client),
            client_bitcode,
        ),
        expected
    );
    let reject = Reject::new(
        RejectCode::Protocol,
        server,
        server_bitcode,
        0,
        client,
        client_bitcode,
    );
    assert_eq!(reject.message, expected);
    assert_eq!(reject.code, REJECT_PROTOCOL);
    assert_eq!(reject.limit, 0);
}

#[test]
fn reject_message_renders_both_version_pairs_and_a_numeric_limit() {
    let rendered = Reject::render(
        REJECT_PROTOCOL,
        encode_version(ProtocolVersion { major: 0, minor: 2 }),
        encode_version(ProtocolVersion { major: 0, minor: 7 }),
        8,
        encode_version(ProtocolVersion { major: 0, minor: 3 }),
        encode_version(ProtocolVersion { major: 0, minor: 6 }),
    );
    let expected = "SixM protocol mismatch: server speaks 0.2 (bitcode 0.7), \
this client speaks 0.3 (bitcode 0.6).\n\
Update the client with the SixM Launcher. Server limit: 8.";
    assert_eq!(rendered, expected);
    assert_eq!(BUILD_DATA_SCHEMA, 1);
}

#[test]
fn frame_over_cap_is_rejected_before_decode() {
    let oversized = vec![0u8; MAX_CONTROL_FRAME + 1];
    assert_eq!(
        read_control(&oversized),
        Err(Error::ControlFrameTooLarge {
            len: MAX_CONTROL_FRAME + 1,
            max: MAX_CONTROL_FRAME,
        })
    );
}

#[test]
fn name_over_cap_is_rejected_at_decode() {
    let long_name = "x".repeat(MAX_NAME_BYTES + 1);
    assert_eq!(
        super::frame_control(
            &ControlMessage::PlayerJoined {
                session: 1,
                name: long_name.clone(),
            },
            &mut [0u8; MAX_CONTROL_FRAME]
        ),
        Err(Error::NameTooLong {
            len: MAX_NAME_BYTES + 1,
            max: MAX_NAME_BYTES,
        })
    );

    // Encode the wire shape directly (bypassing the outgoing validator) to
    // prove the incoming decoder rejects the claim before allocating a String.
    let wire_bytes = bitcode::encode(&ControlMessage::PlayerJoined {
        session: 1,
        name: long_name,
    });
    assert_eq!(
        read_control(&wire_bytes),
        Err(Error::NameTooLong {
            len: MAX_NAME_BYTES + 1,
            max: MAX_NAME_BYTES,
        })
    );
}

#[test]
fn output_buffer_must_hold_the_frame() {
    let message = ControlMessage::Environment {
        version: 1,
        minute_of_day: 0,
        weather: 0,
    };
    let mut too_small = [0u8; 1];
    assert!(matches!(
        super::frame_control(&message, &mut too_small),
        Err(Error::BufferTooSmall { .. })
    ));
}

#[test]
fn malformed_control_bytes_return_error_and_never_panic() {
    for bytes in [&[][..], &[0xFF][..], &[0; 16][..]] {
        assert!(read_control(bytes).is_err());
    }
}

#[test]
fn reject_render_and_new_cover_capacity_build_auth_and_banned() {
    let server = ProtocolVersion { major: 0, minor: 2 };
    let client = ProtocolVersion { major: 0, minor: 1 };
    let server_protocol = encode_version(server);
    let client_protocol = encode_version(client);
    let server_bitcode = encode_version(ProtocolVersion { major: 0, minor: 6 });
    let client_bitcode = encode_version(ProtocolVersion { major: 0, minor: 6 });
    let cases = [
        (
            REJECT_CAPACITY,
            RejectCode::Capacity,
            "SixM server is full. Server limit: {limit}.",
        ),
        (
            REJECT_BUILD,
            RejectCode::Build,
            "SixM game build mismatch. Update the client with the SixM Launcher. \
             Server limit: {limit}.",
        ),
        (
            REJECT_AUTH,
            RejectCode::Auth,
            "SixM authentication rejected. Server limit: {limit}.",
        ),
        (
            REJECT_BANNED,
            RejectCode::Banned,
            "SixM access denied: this client is banned from this server. \
             Server limit: {limit}.",
        ),
    ];
    for (code, code_kind, template) in cases {
        for (limit, limit_text) in [(0, "none"), (8, "8")] {
            let expected = template.replace("{limit}", limit_text);
            assert_eq!(
                Reject::render(
                    code,
                    server_protocol,
                    server_bitcode,
                    limit,
                    client_protocol,
                    client_bitcode,
                ),
                expected
            );
            let reject = Reject::new(
                code_kind,
                server,
                server_bitcode,
                limit,
                client,
                client_bitcode,
            );
            assert_eq!(reject.message, expected);
            assert_eq!(reject.code, code);
            assert_eq!(reject.server_protocol, server_protocol);
            assert_eq!(reject.server_bitcode, server_bitcode);
            assert_eq!(reject.limit, limit);
        }
    }
}

#[test]
fn resource_file_header_round_trips_field_for_field() {
    let header = ResourceFileHeader {
        package_digest: [0x11; 32],
        path: "ui/index.html".to_owned(),
        size: 0x1122_3344_5566_7788,
        sha256: [0x22; 32],
        offset: 0x0102_0304_0506_0708,
    };
    let bytes = bitcode::encode(&header);
    let decoded = ResourceFileHeader::read(&bytes).expect("decode header");
    assert_eq!(decoded, header);
}

#[test]
fn resource_file_paths_are_not_capped_at_the_name_limit() {
    let long_path = format!("ui/{}/index.html", "segment/".repeat(12));
    assert!(long_path.len() > MAX_NAME_BYTES);
    let messages = [
        ControlMessage::ResourceAdvertisement(Box::new(super::AdvertisedResource {
            name: "core".to_owned(),
            version: "1.0.0".to_owned(),
            package_digest: [1; 32],
            key_id: None,
            signature: None,
            capabilities: vec!["game.read".to_owned()],
            files: vec![super::AdvertisedFile {
                path: long_path.clone(),
                size: 10,
                sha256: [2; 32],
            }],
            part: 1,
            parts: 1,
            withheld: Vec::new(),
            statement: None,
        })),
        ControlMessage::ResourceWantList {
            wants: vec![super::ResourceWant {
                package_digest: [3; 32],
                files: vec![super::WantFile {
                    path: long_path.clone(),
                    have: 4,
                }],
            }],
        },
        ControlMessage::ResourceTransferFailed(Box::new(TransferFailure {
            resource: "core".to_owned(),
            digest: [4; 32],
            file: Some(long_path),
            reason: TransferFailReason::SignatureFailed,
        })),
    ];
    for message in messages {
        assert_eq!(round_trip(message.clone()), message);
    }
}

#[test]
fn resource_name_over_cap_is_rejected_for_owned_and_wire_messages() {
    let long_name = "r".repeat(MAX_NAME_BYTES + 1);
    let advertisement =
        ControlMessage::ResourceAdvertisement(Box::new(super::AdvertisedResource {
            name: long_name.clone(),
            version: "1.0.0".to_owned(),
            package_digest: [1; 32],
            key_id: None,
            signature: None,
            capabilities: Vec::new(),
            files: Vec::new(),
            part: 1,
            parts: 1,
            withheld: Vec::new(),
            statement: None,
        }));
    let expected = Err(Error::NameTooLong {
        len: MAX_NAME_BYTES + 1,
        max: MAX_NAME_BYTES,
    });
    assert_eq!(
        super::frame_control(&advertisement, &mut [0u8; MAX_CONTROL_FRAME]),
        expected
    );
    assert_eq!(
        read_control(&bitcode::encode(&advertisement)),
        Err(Error::NameTooLong {
            len: MAX_NAME_BYTES + 1,
            max: MAX_NAME_BYTES,
        })
    );

    let failed = ControlMessage::ResourceTransferFailed(Box::new(TransferFailure {
        resource: long_name,
        digest: [2; 32],
        file: Some("x".repeat(200)),
        reason: TransferFailReason::Truncated,
    }));
    assert_eq!(
        super::frame_control(&failed, &mut [0u8; MAX_CONTROL_FRAME]),
        expected
    );
    assert_eq!(
        read_control(&bitcode::encode(&failed)),
        Err(Error::NameTooLong {
            len: MAX_NAME_BYTES + 1,
            max: MAX_NAME_BYTES,
        })
    );
}

/// Every player has queues of these, made in advance.
#[test]
fn a_control_message_is_small() {
    assert!(size_of::<ControlMessage>() <= 64);
}

/// The box changed where the fields live, not what is sent: these are the bytes of before it.
#[test]
fn a_transfer_failure_is_sent_as_before_it_was_boxed() {
    let failed = ControlMessage::ResourceTransferFailed(Box::new(TransferFailure {
        resource: "core".to_owned(),
        digest: [5; 32],
        file: Some("client.lua".to_owned()),
        reason: TransferFailReason::HashMismatch {
            expected: [6; 32],
            actual: [7; 32],
        },
    }));
    let before = [
        18, 4, 99, 111, 114, 101, 9, 5, 0, 0, 0, 0, 1, 10, 99, 108, 105, 101, 110, 116, 46, 108,
        117, 97, 0, 9, 6, 0, 0, 0, 0, 9, 7, 0, 0, 0, 0,
    ];
    assert_eq!(super::encode_control(&failed).expect("fits"), before);
}

#[test]
fn a_convar_beyond_the_caps_is_not_read_and_not_sent() {
    let too_long = ControlMessage::Convar {
        name: "motd".to_owned(),
        value: Some("v".repeat(MAX_REPLICATED_CONVAR_BYTES + 1)),
    };
    let long_name = ControlMessage::Convar {
        name: "n".repeat(MAX_NAME_BYTES + 1),
        value: None,
    };
    for message in [too_long, long_name] {
        assert!(encode_control(&message).is_err(), "sent");
        // What a server that does not keep the caps would put on the wire.
        assert!(read_control(&bitcode::encode(&message)).is_err(), "read");
    }
}
