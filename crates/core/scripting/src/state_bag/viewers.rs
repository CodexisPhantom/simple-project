//! Who sees which bag: the same that see its owner.

use std::collections::HashSet;

use sixm_common::{EntityId, SessionId};
use sixm_proto::BagScope;

struct Viewer {
    session: SessionId,
    bucket: u16,
    /// The entities it was told of.
    entities: HashSet<u32>,
}

impl Viewer {
    fn sees(&self, bag: BagScope, bucket_of_player: Option<u16>) -> bool {
        match bag {
            BagScope::Global => true,
            BagScope::Player(_) => bucket_of_player == Some(self.bucket),
            BagScope::Entity(entity) => self.entities.contains(&entity),
        }
    }
}

/// The clients of a server.
#[derive(Default)]
pub(super) struct Viewers(Vec<Viewer>);

impl Viewers {
    fn find(&mut self, session: SessionId) -> Option<&mut Viewer> {
        self.0.iter_mut().find(|it| it.session == session)
    }

    pub(super) fn bucket(&self, session: u32) -> Option<u16> {
        let mut viewers = self.0.iter();
        viewers.find_map(|it| (it.session.0 == session).then_some(it.bucket))
    }

    pub(super) fn is_here(&self, session: u32) -> bool {
        self.bucket(session).is_some()
    }

    pub(super) fn join(&mut self, session: SessionId) {
        self.0.push(Viewer {
            session,
            bucket: 0,
            entities: HashSet::new(),
        });
    }

    pub(super) fn leave(&mut self, session: SessionId) {
        self.0.retain(|it| it.session != session);
    }

    pub(super) fn set_bucket(&mut self, session: SessionId, bucket: u16) {
        if let Some(viewer) = self.find(session) {
            viewer.bucket = bucket;
        }
    }

    /// Notes whether a client knows an entity. False when it is not there.
    pub(super) fn show(&mut self, session: SessionId, entity: EntityId, is_shown: bool) -> bool {
        let Some(viewer) = self.find(session) else {
            return false;
        };
        if is_shown {
            viewer.entities.insert(entity.bits());
        } else {
            viewer.entities.remove(&entity.bits());
        }
        true
    }

    pub(super) fn is_shown(&self, session: SessionId, entity: u32) -> bool {
        let mut viewers = self.0.iter();
        viewers.any(|it| it.session == session && it.entities.contains(&entity))
    }

    /// The clients that see a bag.
    pub(super) fn of(&self, bag: BagScope) -> impl Iterator<Item = SessionId> {
        let bucket = match bag {
            BagScope::Player(session) => self.bucket(session),
            BagScope::Global | BagScope::Entity(_) => None,
        };
        let viewers = self.0.iter().filter(move |it| it.sees(bag, bucket));
        viewers.map(|it| it.session)
    }

    /// The others in the routing bucket of a client.
    pub(super) fn beside(&self, session: SessionId) -> Vec<SessionId> {
        let others = self.of(BagScope::Player(session.0));
        others.filter(|it| *it != session).collect()
    }
}
