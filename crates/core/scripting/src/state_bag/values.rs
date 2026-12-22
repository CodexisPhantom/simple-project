//! What a bag holds and what a script gives are the same values in two forms.

use sixm_proto::limits::{MAX_BAG_VALUE, MAX_NAME_BYTES};
use sixm_proto::{BagScope, BagValue};

use super::invalid;
use crate::call::HostResult;
use crate::generated::types::{BagKey, EntityId, PlayerId, Scalar, Vector3};

pub(super) fn scope(bag: &BagKey) -> HostResult<BagScope> {
    Ok(match bag {
        BagKey::Global => BagScope::Global,
        BagKey::Player(player) => BagScope::Player(player.0),
        BagKey::Entity(entity) => BagScope::Entity(bits(*entity)?),
    })
}

fn bits(entity: EntityId) -> HostResult<u32> {
    let bits = u32::try_from(entity.0);
    bits.map_err(|_| invalid(format!("there is no entity {}", entity.0)))
}

/// Checks what does not depend on the bag. A number that is none would be different from itself, so
/// it is kept where it was made.
pub(super) fn check(key: &str, value: Option<&BagValue>, is_replicated: bool) -> HostResult<()> {
    if key.is_empty() || key.len() > MAX_NAME_BYTES {
        let why = format!("`{key}`: a key has 1 to {MAX_NAME_BYTES} bytes");
        return Err(invalid(why));
    }
    let Some(value) = value else {
        return Ok(());
    };
    if value.size() > MAX_BAG_VALUE {
        let why = format!("`{key}`: a value has at most {MAX_BAG_VALUE} bytes");
        return Err(invalid(why));
    }
    let is_finite = match value {
        BagValue::Float(number) => number.is_finite(),
        BagValue::Position(position) => position.iter().all(|it| it.is_finite()),
        _ => true,
    };
    if is_replicated && !is_finite {
        return Err(invalid(format!("`{key}`: a replicated number is finite")));
    }
    Ok(())
}

pub(super) fn stored(value: Scalar) -> HostResult<BagValue> {
    Ok(match value {
        Scalar::Boolean(value) => BagValue::Boolean(value),
        Scalar::Int(value) => BagValue::Int(value),
        Scalar::Float(value) => BagValue::Float(value),
        Scalar::Text(value) => BagValue::Text(value),
        Scalar::Position(Vector3 { x, y, z }) => BagValue::Position([x, y, z]),
        Scalar::Entity(entity) => BagValue::Entity(bits(entity)?),
        Scalar::Player(player) => BagValue::Player(player.0),
        Scalar::Texts(values) => BagValue::Texts(values),
        Scalar::Ints(values) => BagValue::Ints(values),
        Scalar::Entities(entities) => {
            let entities = entities.into_iter().map(bits);
            BagValue::Entities(entities.collect::<HostResult<_>>()?)
        }
    })
}

pub(super) fn read(value: &BagValue) -> Scalar {
    let entity = |bits: u32| EntityId(bits.into());
    match value {
        BagValue::Boolean(value) => Scalar::Boolean(*value),
        BagValue::Int(value) => Scalar::Int(*value),
        BagValue::Float(value) => Scalar::Float(*value),
        BagValue::Text(value) => Scalar::Text(value.clone()),
        BagValue::Position([x, y, z]) => Scalar::Position(Vector3 {
            x: *x,
            y: *y,
            z: *z,
        }),
        BagValue::Entity(bits) => Scalar::Entity(entity(*bits)),
        BagValue::Player(session) => Scalar::Player(PlayerId(*session)),
        BagValue::Texts(values) => Scalar::Texts(values.clone()),
        BagValue::Ints(values) => Scalar::Ints(values.clone()),
        BagValue::Entities(entities) => {
            Scalar::Entities(entities.iter().map(|it| entity(*it)).collect())
        }
    }
}
