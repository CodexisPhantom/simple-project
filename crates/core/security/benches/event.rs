//! Criterion benchmark for one event payload, received and sent.
//!
//! Budget: `event/validate` <= 5 us for eight fields (scripting.md work order
//! row 8). Run with `cargo bench -p sixm-security --bench event`.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use sixm_net::PlayerId;
use sixm_security::{
    Direction, ElementType, EventDeclaration, EventSchema, Field, FieldType, FloatKind, FloatRange,
    IntKind, IntRange, Limits, TextBounds, Value,
};

fn event(c: &mut Criterion) {
    let int = |kind| FieldType::Int(IntRange::full(kind));
    let ids = ElementType::Int(IntRange::full(IntKind::U32));
    let fields = vec![
        Field::required("amount", int(IntKind::U32)),
        Field::required("at", FieldType::Vector3),
        Field::required("cash", FieldType::Bool),
        Field::required("items", FieldType::List(ids)),
        Field::required("note", FieldType::Text(TextBounds::ANY)),
        Field::required("rate", FieldType::Float(FloatRange::full(FloatKind::F64))),
        Field::required("target.id", FieldType::Player),
        Field::required("target.slot", int(IntKind::U8)),
    ];
    let declaration = EventDeclaration::new("bank:deposit", Direction::ClientToServer, fields);
    let schema = EventSchema::declare(declaration, &Limits::default()).expect("valid");
    let items = [Value::Int(1); 16];
    let values = [
        ("amount", Value::Int(100)),
        ("at", Value::Position([1.0, 2.0, 3.0])),
        ("cash", Value::Bool(true)),
        ("items", Value::List(&items)),
        ("note", Value::Text("for the car, thank you")),
        ("rate", Value::Float(0.5)),
        ("target.id", Value::Player(PlayerId(4))),
        ("target.slot", Value::Int(2)),
    ];
    let payload = schema.encode(&values).expect("valid values");

    c.bench_function("event/validate", |b| {
        b.iter(|| black_box(schema.validate(black_box(payload.as_bytes()))).is_ok());
    });
    c.bench_function("event/encode", |b| {
        b.iter(|| black_box(schema.encode(black_box(&values))).is_ok());
    });
}

criterion_group!(benches, event);
criterion_main!(benches);
