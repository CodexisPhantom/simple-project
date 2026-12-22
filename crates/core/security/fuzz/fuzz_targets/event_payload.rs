#![no_main]

use std::sync::LazyLock;

use libfuzzer_sys::fuzz_target;
use sixm_security::{
    Direction, ElementType, EventDeclaration, EventSchema, Field, FieldType, FloatKind, FloatRange,
    IntKind, IntRange, Limits, Scalar, TextBounds,
};

// Every field type once, half of them optional so that short payloads get through.
static SCHEMA: LazyLock<EventSchema> = LazyLock::new(|| {
    let text = TextBounds { min: 1, max: 280 };
    let fields = vec![
        Field::required("a", FieldType::Bool),
        Field::optional("b", FieldType::Int(IntRange::full(IntKind::I64))),
        Field::optional("c", FieldType::Float(FloatRange::full(FloatKind::F32))),
        Field::optional("d", FieldType::Text(text)),
        Field::optional("e", FieldType::Player),
        Field::optional("f", FieldType::Entity),
        Field::optional("g", FieldType::Vector3),
        Field::optional("h", FieldType::Enum(vec!["x".into(), "y".into()])),
        Field::optional("i", FieldType::List(ElementType::Text(text))),
        Field::optional("j.a.b.c", FieldType::List(ElementType::Entity)),
    ];
    let event = EventDeclaration::new("fuzz:event", Direction::ClientToServer, fields);
    EventSchema::declare(event, &Limits::default()).expect("valid declaration")
});

// Fuzz target 3 (security.md §6): arbitrary bytes as an event payload.
//
// Validation must never panic, and an accepted payload must keep every bound the schema declares.
fuzz_target!(|data: &[u8]| {
    let Ok(payload) = SCHEMA.validate(data) else {
        return;
    };
    assert!(payload.get("a").is_some(), "a required field is missing");
    for (_, value) in payload.iter() {
        match value {
            Scalar::Float(value) => assert!(value.is_finite()),
            Scalar::Text(text) => assert!((1..=280).contains(&text.len())),
            Scalar::List(list) => {
                assert!(list.len() <= 64);
                assert_eq!(list.iter().count(), list.len());
            }
            _ => {}
        }
    }
});
