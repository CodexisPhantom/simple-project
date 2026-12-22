//! The event schema model: one accept and one refuse case per field type, one
//! case per refusal reason, the size, field and depth caps, and the allocation
//! count of a validation.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use sixm_common::{EntityId, SessionId};
use sixm_net::PlayerId;
use sixm_security::event::decode::tag;
use sixm_security::{
    BucketKey, DeclarationError, DeclaredEvents, Direction, ElementType, Error, EventDeclaration,
    EventId, EventSchema, Field, FieldType, FloatKind, FloatRange, IntKind, IntRange, Limits,
    RatePolicy, ResourceId, Scalar, TextBounds, Value, ViolationKind,
};

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

struct CountingAllocator;

// SAFETY: every method forwards to the system allocator with unchanged layout
// and pointer arguments.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.with(Cell::get) {
            ALLOCATIONS.with(|count| count.set(count.get() + 1));
        }
        // SAFETY: forwarded unchanged from this allocator method.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: forwarded unchanged from this allocator method.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

/// One table: `u8` count, then the entries.
fn table(entries: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = vec![entries.len() as u8];
    bytes.extend(entries.iter().flatten());
    bytes
}

/// One named value: `u8` name length, name, tag, body.
fn entry(name: &str, value_tag: u8, body: &[u8]) -> Vec<u8> {
    let mut bytes = vec![name.len() as u8];
    bytes.extend(name.as_bytes());
    bytes.push(value_tag);
    bytes.extend(body);
    bytes
}

fn text(value: &str) -> Vec<u8> {
    let mut bytes = (value.len() as u16).to_le_bytes().to_vec();
    bytes.extend(value.as_bytes());
    bytes
}

fn event(fields: Vec<Field>) -> EventDeclaration {
    EventDeclaration::new("bank:deposit", Direction::ClientToServer, fields)
}

fn schema(fields: Vec<Field>) -> EventSchema {
    EventSchema::declare(event(fields), &Limits::default()).expect("valid declaration")
}

/// An event whose only field is `value`.
fn one(ty: FieldType) -> EventSchema {
    schema(vec![Field::required("value", ty)])
}

fn int(kind: IntKind, min: i64, max: i64) -> FieldType {
    FieldType::Int(IntRange { kind, min, max })
}

fn refusal(schema: &EventSchema, payload: &[u8]) -> (String, ViolationKind, String) {
    let refused = schema.validate(payload).expect_err("must be refused");
    (
        refused.field.as_str().to_owned(),
        refused.kind,
        refused.to_string(),
    )
}

/// Type, boundary body accepted, what it decodes to, body one past refused, why.
type TypeCase = (
    FieldType,
    u8,
    Vec<u8>,
    Scalar<'static>,
    Vec<u8>,
    ViolationKind,
);

fn number_cases() -> Vec<TypeCase> {
    let range = ViolationKind::OutOfRange;
    let floats = |kind| {
        FieldType::Float(FloatRange {
            kind,
            min: -1.5,
            max: 2.5,
        })
    };
    vec![
        (
            int(IntKind::U8, 0, 200),
            tag::U8,
            vec![200],
            Scalar::Int(200),
            vec![201],
            range,
        ),
        (
            int(IntKind::U16, 5, 65_535),
            tag::U16,
            5u16.to_le_bytes().into(),
            Scalar::Int(5),
            4u16.to_le_bytes().into(),
            range,
        ),
        (
            int(IntKind::U32, 0, 100_000),
            tag::U32,
            100_000u32.to_le_bytes().into(),
            Scalar::Int(100_000),
            100_001u32.to_le_bytes().into(),
            range,
        ),
        (
            int(IntKind::I64, -7, 7),
            tag::I64,
            (-7i64).to_le_bytes().into(),
            Scalar::Int(-7),
            (-8i64).to_le_bytes().into(),
            range,
        ),
        (
            floats(FloatKind::F32),
            tag::F32,
            2.5f32.to_le_bytes().into(),
            Scalar::Float(2.5),
            2.5f32.next_up().to_le_bytes().into(),
            range,
        ),
        (
            floats(FloatKind::F64),
            tag::F64,
            (-1.5f64).to_le_bytes().into(),
            Scalar::Float(-1.5),
            (-1.5f64).next_down().to_le_bytes().into(),
            range,
        ),
        (
            FieldType::Vector3,
            tag::VECTOR3,
            [1.0f32, -2.0, f32::MAX]
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect(),
            Scalar::Position([1.0, -2.0, f32::MAX]),
            [1.0f32, -2.0, f32::INFINITY]
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect(),
            range,
        ),
    ]
}

fn other_cases() -> Vec<TypeCase> {
    let bounds = TextBounds { min: 1, max: 5 };
    vec![
        (
            FieldType::Bool,
            tag::TRUE,
            vec![],
            Scalar::Bool(true),
            vec![0],
            ViolationKind::TrailingBytes(1),
        ),
        (
            FieldType::Text(bounds),
            tag::TEXT,
            text("héll"),
            Scalar::Text("héll"),
            text("héllo"),
            ViolationKind::TextLength {
                len: 6,
                min: 1,
                max: 5,
            },
        ),
        (
            FieldType::Player,
            tag::PLAYER,
            vec![0xFF; 4],
            Scalar::Player(PlayerId(u32::MAX)),
            vec![0xFF; 3],
            ViolationKind::Truncated,
        ),
        (
            FieldType::Entity,
            tag::ENTITY,
            vec![0xFF; 4],
            Scalar::Entity(EntityId::new(0xF_FFFF, 0xFFF).expect("largest id")),
            vec![0xFF; 3],
            ViolationKind::Truncated,
        ),
        (
            FieldType::Enum(vec!["dial".into(), "hangup".into()]),
            tag::ENUM,
            vec![1],
            Scalar::Literal("hangup"),
            vec![2],
            ViolationKind::UnknownLiteral(2),
        ),
    ]
}

#[test]
fn every_type_accepts_its_boundary_and_refuses_one_past_it() {
    for (ty, value_tag, good, decoded, bad, why) in number_cases().into_iter().chain(other_cases())
    {
        let schema = one(ty.clone());
        let payload = table(&[entry("value", value_tag, &good)]);
        let accepted = schema.validate(&payload).expect("boundary value");
        assert_eq!(accepted.get("value"), Some(decoded), "{ty:?}");

        let (field, kind, message) = refusal(&schema, &table(&[entry("value", value_tag, &bad)]));
        assert_eq!(kind, why, "{ty:?}");
        // Bytes left over belong to no field.
        if !matches!(kind, ViolationKind::TrailingBytes(_)) {
            assert_eq!(field, "value", "{ty:?}");
            assert!(message.contains("field `value`"), "{message}");
        }

        let (field, kind, message) = refusal(&schema, &table(&[entry("value", 0x7F, &good)]));
        assert_eq!(field, "value");
        assert!(
            matches!(kind, ViolationKind::WrongType { found: 0x7F, .. }),
            "{ty:?}: {kind:?}"
        );
        assert!(message.contains("wrong type"), "{message}");
    }
}

#[test]
fn a_float_that_is_not_finite_is_refused_without_bounds() {
    let schema = one(FieldType::Float(FloatRange::full(FloatKind::F64)));
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let payload = table(&[entry("value", tag::F64, &value.to_le_bytes())]);
        assert_eq!(refusal(&schema, &payload).1, ViolationKind::OutOfRange);
    }
}

#[test]
fn a_list_holds_sixty_four_checked_elements() {
    let schema = one(FieldType::List(ElementType::Int(IntRange {
        kind: IntKind::U8,
        min: 0,
        max: 9,
    })));
    let list = |element: u8, values: &[u8]| {
        let mut body = vec![element, values.len() as u8];
        body.extend(values);
        table(&[entry("value", tag::LIST, &body)])
    };

    let payload = list(tag::U8, &[9; 64]);
    let accepted = schema.validate(&payload).expect("64 elements");
    let Some(Scalar::List(values)) = accepted.get("value") else {
        panic!("not a list");
    };
    assert_eq!(values.len(), 64);
    assert!(values.iter().eq([Scalar::Int(9); 64]));

    assert_eq!(
        refusal(&schema, &list(tag::U8, &[9; 65])).1,
        ViolationKind::TooManyElements { count: 65, max: 64 }
    );
    assert_eq!(
        refusal(&schema, &list(tag::U8, &[9, 10])).1,
        ViolationKind::OutOfRange
    );
    assert_eq!(
        refusal(&schema, &list(tag::TEXT, &[])).1,
        ViolationKind::WrongType {
            expected: "u8",
            found: tag::TEXT
        }
    );
}

#[test]
fn lists_of_strings_and_entities_decode_in_order() {
    let schema = schema(vec![
        Field::required("names", FieldType::List(ElementType::Text(TextBounds::ANY))),
        Field::required("peds", FieldType::List(ElementType::Entity)),
    ]);
    let mut names = vec![tag::TEXT, 2];
    names.extend(text("ana"));
    names.extend(text(""));
    let payload = table(&[
        entry("names", tag::LIST, &names),
        entry("peds", tag::LIST, &[tag::ENTITY, 1, 7, 0, 0x10, 0]),
    ]);
    let accepted = schema.validate(&payload).expect("valid");
    let lists: Vec<Vec<Scalar<'_>>> = accepted
        .iter()
        .map(|(_, value)| match value {
            Scalar::List(list) => list.iter().collect(),
            other => panic!("not a list: {other:?}"),
        })
        .collect();
    assert_eq!(
        lists,
        [
            vec![Scalar::Text("ana"), Scalar::Text("")],
            vec![Scalar::Entity(EntityId::new(7, 1).expect("valid id"))],
        ]
    );
}

/// `amount` is a required `u8`, `target.id` a required player, `note` optional.
fn transfer() -> EventSchema {
    schema(vec![
        Field::required("target.id", FieldType::Player),
        Field::optional("note", FieldType::Text(TextBounds::ANY)),
        Field::required("amount", FieldType::Int(IntRange::full(IntKind::U8))),
    ])
}

fn target(entries: &[Vec<u8>]) -> Vec<u8> {
    entry("target", tag::TABLE, &table(entries))
}

#[test]
fn a_payload_is_refused_field_by_field() {
    let schema = transfer();
    let amount = || entry("amount", tag::U8, &[5]);
    let id = || entry("id", tag::PLAYER, &[1, 0, 0, 0]);

    let payload = table(&[target(&[id()]), amount()]);
    let accepted = schema.validate(&payload).expect("optional field absent");
    assert_eq!(accepted.get("target.id"), Some(Scalar::Player(PlayerId(1))));
    assert_eq!(accepted.get("note"), None);
    assert_eq!(
        accepted.iter().map(|(name, _)| name).collect::<Vec<_>>(),
        ["amount", "target.id"]
    );

    let long = "n".repeat(60);
    let cases = [
        (table(&[amount()]), "target.id", ViolationKind::MissingField),
        (
            table(&[amount(), target(&[id(), entry("ip", tag::TRUE, &[])])]),
            "target.ip",
            ViolationKind::UnknownField,
        ),
        (
            table(&[amount(), amount()]),
            "amount",
            ViolationKind::DuplicateField,
        ),
        (
            table(&[amount(), target(&[id()]), target(&[id()])]),
            "target.id",
            ViolationKind::DuplicateField,
        ),
        (
            table(&[target(&[entry("id", tag::U32, &[1, 0, 0, 0])])]),
            "target.id",
            ViolationKind::WrongType {
                expected: "player",
                found: tag::U32,
            },
        ),
        (table(&[target(&[])]), "target", ViolationKind::EmptyTable),
        (
            table(&[entry("target.id", tag::PLAYER, &[1, 0, 0, 0])]),
            "",
            ViolationKind::InvalidName,
        ),
        (
            table(&[entry("", tag::TRUE, &[])]),
            "",
            ViolationKind::InvalidName,
        ),
        (vec![1, 1, 0xFF, tag::TRUE], "", ViolationKind::InvalidName),
        (
            table(&[entry(
                &long,
                tag::TABLE,
                &table(&[entry("abcd", tag::TRUE, &[])]),
            )]),
            &long,
            ViolationKind::NameTooLong,
        ),
        (
            table(&[entry("note", tag::TEXT, &[1, 0, 0xFF])]),
            "note",
            ViolationKind::InvalidText,
        ),
        (vec![], "", ViolationKind::Truncated),
        (
            vec![33],
            "",
            ViolationKind::TooManyFields { count: 33, max: 32 },
        ),
    ];
    for (payload, field, kind) in cases {
        let (got_field, got_kind, message) = refusal(&schema, &payload);
        assert_eq!((got_field.as_str(), got_kind), (field, kind), "{payload:?}");
        if !field.is_empty() {
            assert!(message.contains(field), "{message}");
        }
    }
}

#[test]
fn an_oversized_payload_is_refused_before_any_field_is_read() {
    let mut declaration = event(vec![Field::required(
        "value",
        FieldType::Text(TextBounds::ANY),
    )]);
    declaration.max_payload = Some(32);
    let schema = EventSchema::declare(declaration, &Limits::default()).expect("valid");

    // 1 count + 1 name length + 5 name + 1 tag + 2 length leaves 22 bytes.
    let payload = table(&[entry("value", tag::TEXT, &text(&"x".repeat(22)))]);
    assert_eq!(payload.len(), 32);
    assert!(schema.validate(&payload).is_ok());

    // Garbage from the first byte on: only its length is reported.
    assert_eq!(
        refusal(&schema, &[0xFF; 33]),
        (
            String::new(),
            ViolationKind::PayloadTooLarge { len: 33, max: 32 },
            "payload: 33 bytes, over the 32-byte maximum".to_owned()
        )
    );
}

fn declaration_error(declaration: EventDeclaration, limits: &Limits) -> DeclarationError {
    match EventSchema::declare(declaration, limits) {
        Err(Error::InvalidEvent { event, reason }) => {
            assert_eq!(event, "bank:deposit");
            reason
        }
        other => panic!("declaration accepted or refused otherwise: {other:?}"),
    }
}

#[test]
fn a_resource_cannot_widen_its_own_payload_allowance() {
    let declare = |max_payload, limits: &Limits| {
        let mut declaration = event(vec![]);
        declaration.max_payload = Some(max_payload);
        EventSchema::declare(declaration, limits)
    };
    let limits = Limits::default();
    assert_eq!(declare(1024, &limits).expect("ceiling").max_payload(), 1024);
    for (declared, ceiling, limits) in [
        (1025, 1024, limits.clone()),
        (0, 1024, limits.clone()),
        (
            257,
            256,
            Limits {
                max_event_payload_bytes: 256,
                ..limits.clone()
            },
        ),
        // An operator cannot raise a protocol cap either.
        (
            1025,
            1024,
            Limits {
                max_event_payload_bytes: 4096,
                ..limits
            },
        ),
    ] {
        let Err(Error::InvalidEvent { reason, .. }) = declare(declared, &limits) else {
            panic!("{declared} accepted");
        };
        assert_eq!(reason, DeclarationError::MaxPayload { declared, ceiling });
    }
}

#[test]
fn a_bad_declaration_names_its_field() {
    let limits = Limits {
        // Above the protocol cap, so that the cap is what refuses 33 fields.
        max_event_fields: 100,
        ..Limits::default()
    };
    let bool_field = |name: &str| Field::required(name, FieldType::Bool);
    let long = "n".repeat(65);
    let cases = [
        (
            (0..33).map(|i| bool_field(&format!("f{i}"))).collect(),
            DeclarationError::TooManyFields { count: 33, max: 32 },
        ),
        (
            vec![bool_field(&long)],
            DeclarationError::FieldName {
                field: long,
                max: 64,
            },
        ),
        (
            vec![bool_field("a..b")],
            DeclarationError::FieldName {
                field: "a..b".into(),
                max: 64,
            },
        ),
        (
            vec![bool_field("a.b.c.d.e")],
            DeclarationError::TooDeep {
                field: "a.b.c.d.e".into(),
                depth: 5,
            },
        ),
        (
            vec![bool_field("b"), bool_field("a"), bool_field("b")],
            DeclarationError::DuplicateField { field: "b".into() },
        ),
        (
            vec![Field::required("n", int(IntKind::U8, 0, 256))],
            DeclarationError::Bounds { field: "n".into() },
        ),
        (
            vec![Field::required(
                "n",
                FieldType::Float(FloatRange {
                    kind: FloatKind::F64,
                    min: f64::NAN,
                    max: 1.0,
                }),
            )],
            DeclarationError::Bounds { field: "n".into() },
        ),
        (
            vec![Field::required(
                "n",
                FieldType::Text(TextBounds { min: 2, max: 1 }),
            )],
            DeclarationError::Bounds { field: "n".into() },
        ),
        (
            vec![Field::required("n", FieldType::Enum(vec![]))],
            DeclarationError::EnumLiterals {
                field: "n".into(),
                count: 0,
            },
        ),
    ];
    for (fields, reason) in cases {
        assert_eq!(declaration_error(event(fields), &limits), reason);
    }
}

#[test]
fn a_table_may_nest_to_the_documented_depth_and_no_deeper() {
    let schema = one(FieldType::Bool);
    let deepest = self::schema(vec![Field::required("a.b.c.d", FieldType::Bool)]);
    let nest = |names: &[&str]| {
        let (last, parents) = names.split_last().expect("a name");
        parents
            .iter()
            .rfold(table(&[entry(last, tag::TRUE, &[])]), |inner, name| {
                table(&[entry(name, tag::TABLE, &inner)])
            })
    };

    let payload = nest(&["a", "b", "c", "d"]);
    let accepted = deepest.validate(&payload).expect("four levels");
    assert_eq!(accepted.get("a.b.c.d"), Some(Scalar::Bool(true)));

    let (field, kind, message) = refusal(&deepest, &nest(&["a", "b", "c", "d", "e"]));
    assert_eq!(field, "a.b.c.d");
    assert_eq!(kind, ViolationKind::TooDeep { depth: 5, max: 4 });
    assert!(message.contains("5 levels deep"), "{message}");

    // Ten thousand levels are 40 000 bytes, stopped by the length; as many as
    // fit are stopped by the depth. `decode` has the test without the length.
    let level = [1, 1, b'a', tag::TABLE];
    assert_eq!(
        refusal(&schema, &level.repeat(10_000)).1,
        ViolationKind::PayloadTooLarge {
            len: 40_000,
            max: 1024
        }
    );
    assert_eq!(
        refusal(&schema, &level.repeat(256)).1,
        ViolationKind::TooDeep { depth: 5, max: 4 }
    );
}

#[test]
fn a_registry_finds_declared_events_and_their_bucket() {
    let limits = Limits::default();
    let mut slow = EventDeclaration::new("bank:audit", Direction::ServerToClient, vec![]);
    slow.rate = Some(RatePolicy::new(1, 2));
    let events = DeclaredEvents::declare(ResourceId(3), [event(vec![]), slow.clone()], &limits)
        .expect("valid");
    let client = SessionId(9);

    let audit = events.id("bank:audit").expect("declared");
    assert_eq!(audit, EventId(1));
    let found = events
        .lookup(audit, Direction::ServerToClient, client)
        .expect("declared");
    assert_eq!(found.schema.name(), "bank:audit");
    assert_eq!(*found.schema.rate(), RatePolicy::new(1, 2));
    assert_eq!(
        found.bucket,
        BucketKey::Event {
            resource: ResourceId(3),
            event: audit,
            client
        }
    );
    assert_eq!(*events.events()[0].rate(), RatePolicy::new(8, 16));

    assert_eq!(
        events.id("bank:withdraw").expect_err("undeclared"),
        Error::UndeclaredEvent {
            event: "bank:withdraw".into()
        }
    );
    for id in [2, u32::MAX] {
        assert_eq!(
            events
                .lookup(EventId(id), Direction::ClientToServer, client)
                .expect_err("undeclared"),
            Error::UndeclaredEventId(EventId(id))
        );
    }
    assert_eq!(
        events
            .lookup(audit, Direction::ClientToServer, client)
            .expect_err("a client cannot send it"),
        Error::WrongDirection(audit)
    );
    assert_eq!(
        DeclaredEvents::declare(ResourceId(3), [slow.clone(), slow], &limits)
            .expect_err("declared twice"),
        Error::DuplicateEvent {
            event: "bank:audit".into()
        }
    );
}

#[test]
fn validation_allocates_nothing_accepted_or_refused() {
    let schema = transfer();
    let good = table(&[
        entry("amount", tag::U8, &[5]),
        target(&[entry("id", tag::PLAYER, &[1, 0, 0, 0])]),
        entry("note", tag::TEXT, &text("thanks")),
    ]);
    let bad = table(&[target(&[entry("ip", tag::TRUE, &[])])]);

    COUNTING.with(|counting| counting.set(true));
    let accepted = (0..1_000)
        .filter(|_| schema.validate(&good).is_ok())
        .count();
    let refused = (0..1_000)
        .filter(|_| schema.validate(&bad).is_err())
        .count();
    COUNTING.with(|counting| counting.set(false));

    assert_eq!((accepted, refused), (1_000, 1_000));
    assert_eq!(ALLOCATIONS.with(Cell::get), 0);
}

/// A cheap stand-in for the fuzz target where nightly is absent: every
/// truncation and every single-byte change of a valid payload.
#[test]
fn a_damaged_payload_never_panics() {
    let schema = transfer();
    let good = table(&[
        target(&[entry("id", tag::PLAYER, &[1, 0, 0, 0])]),
        entry("note", tag::TEXT, &text("thanks")),
        entry("amount", tag::U8, &[5]),
    ]);
    for end in 0..good.len() {
        assert!(schema.validate(&good[..end]).is_err(), "cut at {end}");
    }
    for index in 0..good.len() {
        for byte in 0..=u8::MAX {
            let mut damaged = good.clone();
            damaged[index] = byte;
            if let Ok(payload) = schema.validate(&damaged) {
                assert!(payload.get("amount").is_some());
            }
        }
    }
}

/// Every field type at once, nested to the documented depth.
fn everything() -> EventSchema {
    let text = |min, max| TextBounds { min, max };
    let literals = vec!["left".to_owned(), "right".to_owned()];
    let levels = [
        Field::required("a.b.c.d", FieldType::Bool),
        Field::optional("a.b.c.e", FieldType::Bool),
        Field::optional("a.x", FieldType::Bool),
        // Sorts between `a` and `a.b`, and must not split the table of `a`.
        Field::required("a-b", FieldType::Bool),
    ];
    let mut fields = vec![
        Field::required("u8", int(IntKind::U8, 0, 200)),
        Field::required("u16", int(IntKind::U16, 0, 65_535)),
        Field::required("u32", int(IntKind::U32, 0, 100_000)),
        Field::required("i64", int(IntKind::I64, i64::MIN, i64::MAX)),
        Field::required("f32", FieldType::Float(FloatRange::full(FloatKind::F32))),
        Field::required("f64", FieldType::Float(FloatRange::full(FloatKind::F64))),
        Field::required("text", FieldType::Text(text(1, 8))),
        Field::required("side", FieldType::Enum(literals)),
        Field::required("at", FieldType::Vector3),
        Field::required("who", FieldType::Player),
        Field::required("what", FieldType::Entity),
        Field::required(
            "ids",
            FieldType::List(ElementType::Int(IntRange::full(IntKind::U16))),
        ),
        Field::required("names", FieldType::List(ElementType::Text(text(0, 4)))),
        Field::required("cars", FieldType::List(ElementType::Entity)),
    ];
    fields.extend(levels);
    schema(fields)
}

#[test]
fn what_is_encoded_validates_to_the_same_values() {
    let schema = everything();
    let entity = EntityId::new(7, 9).expect("valid id");
    let ids = [Value::Int(0), Value::Int(65_535)];
    let names = [Value::Text(""), Value::Text("é")];
    let cars = [Value::Entity(entity)];
    // In no particular order.
    let values = [
        ("who", Value::Player(PlayerId(3))),
        ("a.b.c.d", Value::Bool(true)),
        ("a-b", Value::Bool(false)),
        ("u8", Value::Int(200)),
        ("u16", Value::Int(65_535)),
        ("u32", Value::Int(100_000)),
        ("i64", Value::Int(i64::MIN)),
        ("f32", Value::Float(0.5)),
        ("f64", Value::Float(-0.1)),
        ("text", Value::Text("bonjour")),
        ("side", Value::Text("right")),
        ("at", Value::Position([1.0, -2.0, 3.5])),
        ("what", Value::Entity(entity)),
        ("ids", Value::List(&ids)),
        ("names", Value::List(&names)),
        ("cars", Value::List(&cars)),
    ];
    let encoded = schema.encode(&values).expect("valid values");
    let payload = schema.validate(encoded.as_bytes()).expect("valid payload");
    assert_eq!(payload.iter().count(), values.len());
    let same = |sent: &Value<'_>, received: Scalar<'_>| match (*sent, received) {
        (Value::Bool(a), Scalar::Bool(b)) => a == b,
        (Value::Int(a), Scalar::Int(b)) => a == b,
        (Value::Float(a), Scalar::Float(b)) => a == b,
        (Value::Text(a), Scalar::Text(b) | Scalar::Literal(b)) => a == b,
        (Value::Position(a), Scalar::Position(b)) => a == b,
        (Value::Entity(a), Scalar::Entity(b)) => a == b,
        (Value::Player(a), Scalar::Player(b)) => a == b,
        _ => false,
    };
    for (name, sent) in &values {
        let received = payload.get(name).expect("present");
        let equal = match (sent, received) {
            (Value::List(sent), Scalar::List(received)) => {
                sent.len() == received.len()
                    && sent.iter().zip(received.iter()).all(|(a, b)| same(a, b))
            }
            _ => same(sent, received),
        };
        assert!(equal, "{name}: {sent:?} became {received:?}");
    }
    for absent in ["a.b.c.e", "a.x"] {
        assert_eq!(payload.get(absent), None);
    }
    // One value set has one encoding, whatever its order.
    let mut reversed = values;
    reversed.reverse();
    assert_eq!(schema.encode(&reversed), Ok(encoded));
}

#[test]
fn an_encoded_payload_has_the_documented_bytes() {
    let encoded = transfer()
        .encode(&[
            ("target.id", Value::Player(PlayerId(1))),
            ("amount", Value::Int(5)),
        ])
        .expect("valid values");
    let expected = table(&[
        entry("amount", tag::U8, &[5]),
        target(&[entry("id", tag::PLAYER, &[1, 0, 0, 0])]),
    ]);
    assert_eq!(encoded.as_bytes(), expected);
}

#[test]
fn a_value_that_would_be_refused_is_not_sent() {
    let schema = everything();
    let refused = |name: &str, value: Value<'_>| {
        let error = schema
            .encode(&[(name, value)])
            .expect_err("must be refused");
        assert_eq!(error.field.as_str(), name, "{error}");
        error.kind
    };
    let wrong = |expected, found| ViolationKind::WrongType { expected, found };
    let long = "x".repeat(70_000);
    let many = [Value::Int(1); 65];
    for (name, value, kind) in [
        // Past the declared range, and past the width.
        ("u8", Value::Int(201), ViolationKind::OutOfRange),
        ("u8", Value::Int(256), ViolationKind::OutOfRange),
        ("u16", Value::Int(-1), ViolationKind::OutOfRange),
        ("u32", Value::Int(1 << 32), ViolationKind::OutOfRange),
        ("f32", Value::Float(1e300), ViolationKind::OutOfRange),
        ("f64", Value::Float(f64::NAN), ViolationKind::OutOfRange),
        (
            "at",
            Value::Position([0.0, f32::INFINITY, 0.0]),
            ViolationKind::OutOfRange,
        ),
        ("side", Value::Text("up"), ViolationKind::NotALiteral),
        ("u8", Value::Text("1"), wrong("u8", tag::TEXT)),
        ("text", Value::Int(1), wrong("string", tag::I64)),
        ("who", Value::Int(1), wrong("player", tag::I64)),
        ("ids", Value::Int(1), wrong("list", tag::I64)),
        ("ids", Value::List(&[Value::Bool(true)]), wrong("u16", 1)),
        (
            "ids",
            Value::List(&many),
            ViolationKind::TooManyElements { count: 65, max: 64 },
        ),
        ("nobody", Value::Int(1), ViolationKind::UnknownField),
        ("a", Value::Int(1), ViolationKind::UnknownField),
    ] {
        assert_eq!(refused(name, value), kind, "{name} {value:?}");
    }
    assert!(matches!(
        refused("text", Value::Text(&long)),
        ViolationKind::PayloadTooLarge { .. }
    ));
    let bounds = ViolationKind::TextLength {
        len: 9,
        min: 1,
        max: 8,
    };
    assert_eq!(refused("text", Value::Text("123456789")), bounds);

    let amount = ("amount", Value::Int(1));
    let error = |values: &[(&str, Value<'_>)]| transfer().encode(values).unwrap_err();
    assert_eq!(
        error(&[amount, amount]).to_string(),
        "field `amount`: sent twice"
    );
    assert_eq!(error(&[amount]).to_string(), "field `target.id`: missing");
}

#[test]
fn one_byte_over_the_payload_cap_names_the_field_that_does_not_fit() {
    let schema = schema(vec![
        Field::required("a", FieldType::Bool),
        Field::required("note", FieldType::Text(TextBounds::ANY)),
    ]);
    // 1 count, 3 for `a`, then 5 of name, a tag and 2 of length.
    let fits = "x".repeat(1024 - 12);
    let values = |note| [("a", Value::Bool(true)), ("note", Value::Text(note))];
    let encoded = schema.encode(&values(&fits)).expect("1024 bytes");
    assert_eq!(encoded.as_bytes().len(), 1024);

    let over = format!("{fits}x");
    let error = schema.encode(&values(&over)).expect_err("1025 bytes");
    assert_eq!(
        error.to_string(),
        "field `note`: 1025 bytes, over the 1024-byte maximum"
    );
}

#[test]
fn encoding_allocates_nothing_accepted_or_refused() {
    let schema = transfer();
    let big = "x".repeat(1_025);
    let target = ("target.id", Value::Player(PlayerId(1)));
    let good = [target, ("amount", Value::Int(5))];
    let too_long = [
        target,
        ("amount", Value::Int(5)),
        ("note", Value::Text(&big)),
    ];
    let too_many = [target; 33];

    COUNTING.with(|counting| counting.set(true));
    let accepted = schema.encode(&good).is_ok();
    let long = schema.encode(&too_long).map(|_| ());
    let many = schema.encode(&too_many).map(|_| ());
    COUNTING.with(|counting| counting.set(false));

    assert!(accepted);
    assert_eq!(long.unwrap_err().field.as_str(), "note");
    assert_eq!(
        many.unwrap_err().kind,
        ViolationKind::TooManyFields { count: 33, max: 32 }
    );
    assert_eq!(ALLOCATIONS.with(Cell::get), 0);
}
