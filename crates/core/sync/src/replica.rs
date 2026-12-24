//! What a client knows of the world of its server: the other half of
//! [`Players`](crate::Players).
//!
//! It keeps the handles in step with the server's, reads snapshots and echoes, remembers the
//! states later snapshots are encoded against, and says what to ack.

use std::cell::OnceCell;

use sixm_common::{EntityId, Tick};
use sixm_proto::control::EntityKind;
use sixm_proto::echo::EchoDecoder;
use sixm_proto::record::{Baseline, Record};
use sixm_proto::snapshot::SnapshotDecoder;
use sixm_proto::update::{AckWindow, InputFrame, StateUpdateEncoder, StateUpdateHeader};
use sixm_proto::{
    DatagramDecoder, DatagramHeader, DatagramKind, EntityHandle, Error, HandleTable,
    HandleTableError, Result,
};

use crate::baseline::BaselineRing;
use crate::config::SnapshotConfig;
use crate::create::kind_from_wire;
use crate::snapshot::Sent;
use crate::state::EntityState;

/// An entity the server announced.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Known {
    /// Its id on the server.
    pub entity: EntityId,
    /// Ped or vehicle.
    pub kind: EntityKind,
    /// Model id.
    pub model: u64,
    /// Its newest state, and the server tick of it. `None` until a datagram had it.
    pub state: Option<(Tick, EntityState)>,
    /// The newest echo that had it.
    echoed: Option<Tick>,
}

/// What a datagram had.
#[derive(Clone, Copy, Debug)]
pub struct Received<'a> {
    /// The tick the server was in.
    pub tick: Tick,
    /// Of an echo, the low 16 bits of the input tick whose state the server has. The entities of an
    /// echo are simulated here, and those of a snapshot, which has `None`, are not.
    pub input: Option<u16>,
    /// Their states.
    pub records: &'a [Sent],
}

impl Received<'_> {
    /// Whether these entities are simulated here.
    pub const fn is_echo(&self) -> bool {
        self.input.is_some()
    }
}

/// The entities of one session. Make a new one for each.
#[derive(Debug)]
pub struct Replica {
    handles: HandleTable,
    /// By handle index.
    known: Vec<Option<Known>>,
    ring: BaselineRing,
    acks: AckWindow,
    /// The tick of the newest echo.
    echo: Option<Tick>,
    /// The records of the datagram being read.
    records: Vec<Sent>,
}

impl Replica {
    /// Knows nothing yet. `config` has the numbers of entities `Welcome` states.
    pub fn new(config: &SnapshotConfig) -> Self {
        // One more than the server keeps: the first datagram of a snapshot takes the place of the
        // oldest one here, which its other datagrams may still be encoded against.
        let ring = SnapshotConfig {
            baselines: config.baselines.saturating_add(1),
            ..*config
        };
        Self {
            handles: HandleTable::new(),
            known: Vec::new(),
            ring: BaselineRing::new(&ring),
            acks: AckWindow::default(),
            echo: None,
            records: Vec::with_capacity(config.records()),
        }
    }

    /// Handles an `EntitySpawned`. These and [`exited`](Self::exited) have to come in the order
    /// of the control stream: the handles depend on it.
    pub fn spawned(
        &mut self,
        entity: EntityId,
        kind: EntityKind,
        model: u64,
    ) -> std::result::Result<(), HandleTableError> {
        let index = usize::from(self.handles.handle_for(entity)?.index());
        if index >= self.known.len() {
            self.known.resize(index + 1, None);
        }
        self.known[index] = Some(Known {
            entity,
            kind,
            model,
            state: None,
            echoed: None,
        });
        Ok(())
    }

    /// Handles an `EntityExit`. `None` when it names nothing that is known.
    pub fn exited(&mut self, entity: EntityId) -> Option<Known> {
        let handle = self.handles.free(entity)?;
        self.ring.remove(handle);
        self.known[usize::from(handle.index())].take()
    }

    /// Reads a datagram of the server. One that cannot be read to its end changes nothing and is
    /// not acked: it may name an entity whose announcement is still on its way.
    pub fn receive(&mut self, datagram: &[u8]) -> Result<Received<'_>> {
        let kind = DatagramKind::of(datagram)?;
        let (tick, input) = match kind {
            DatagramKind::Snapshot => (self.receive_snapshot(datagram)?, None),
            DatagramKind::Echo => {
                let (tick, input) = self.receive_echo(datagram)?;
                (tick, Some(input))
            }
            DatagramKind::StateUpdate => {
                return Err(Error::WrongDatagramKind {
                    expected: DatagramKind::Snapshot,
                    found: kind,
                });
            }
        };
        Ok(Received {
            tick,
            input,
            records: &self.records,
        })
    }

    fn receive_snapshot(&mut self, datagram: &[u8]) -> Result<Tick> {
        let decoder = SnapshotDecoder::new(datagram)?;
        let header = *decoder.header();
        let baseline = header.baseline.and_then(|seq| self.ring.baseline(seq));
        let state = |handle, kind| baseline?.state(handle, kind_from_wire(kind));
        let (handles, known) = (&self.handles, &self.known);
        read(decoder, handles, known, state, &mut self.records)?;
        // What arrived is shown at once. The ack waits for the rest of the snapshot.
        if self
            .ring
            .add(header.seq, &self.records, header.part, header.is_last)
        {
            self.acks.record(header.seq);
        }
        self.apply(header.tick);
        Ok(header.tick)
    }

    fn receive_echo(&mut self, datagram: &[u8]) -> Result<(Tick, u16)> {
        let decoder = EchoDecoder::new(datagram)?;
        let (tick, input) = (decoder.header().tick, decoder.header().ack_input_seq);
        let (handles, known) = (&self.handles, &self.known);
        read(decoder, handles, known, |_, _| None, &mut self.records)?;
        if self.echo.is_none_or(|newest| newest < tick) {
            self.echo = Some(tick);
        }
        for sent in &self.records {
            if let Some(known) = &mut self.known[usize::from(sent.handle.index())] {
                known.echoed = Some(known.echoed.map_or(tick, |newest| newest.max(tick)));
            }
        }
        self.apply(tick);
        Ok((tick, input))
    }

    /// Keeps the states that were read, unless a datagram that overtook this one had newer ones.
    fn apply(&mut self, tick: Tick) {
        for sent in &self.records {
            if let Some(known) = &mut self.known[usize::from(sent.handle.index())]
                && known.state.is_none_or(|(newest, _)| newest < tick)
            {
                known.state = Some((tick, sent.state));
            }
        }
    }

    /// What is known of one entity.
    pub fn get(&self, entity: EntityId) -> Option<&Known> {
        let handle = self.handles.lookup(entity)?;
        self.known.get(usize::from(handle.index()))?.as_ref()
    }

    /// The entity a handle of the server names, for instance one in the occupancy of a vehicle.
    pub fn resolve(&self, handle: EntityHandle) -> Option<EntityId> {
        self.handles.resolve(handle)
    }

    /// The entities this client simulates, by the newest echo.
    pub fn own(&self) -> impl Iterator<Item = &Known> {
        self.entities().filter(|known| self.is_own(known))
    }

    /// The entities others simulate that a snapshot had: the ones to display.
    pub fn remote(&self) -> impl Iterator<Item = &Known> {
        self.entities()
            .filter(|known| known.state.is_some() && !self.is_own(known))
    }

    fn entities(&self) -> impl Iterator<Item = &Known> {
        self.known.iter().flatten()
    }

    fn is_own(&self, known: &Known) -> bool {
        known.echoed.is_some() && known.echoed == self.echo
    }

    /// Writes the state update of `tick`, with the entities this client simulates in full.
    /// Entities the server never announced are left out.
    pub fn write_update<'b>(
        &self,
        buffer: &'b mut [u8],
        tick: Tick,
        input: InputFrame,
        owned: &[(EntityId, EntityState)],
    ) -> Result<&'b [u8]> {
        let header = StateUpdateHeader {
            tick,
            ack: self.acks,
            input,
        };
        let mut out = StateUpdateEncoder::new(buffer, &header)?;
        for (entity, state) in owned {
            let Some(handle) = self.handles.lookup(*entity) else {
                continue;
            };
            let is_written = match state {
                EntityState::Ped(ped) => out.write_ped(handle, ped, None)?.is_some(),
                EntityState::Vehicle(vehicle) => {
                    out.write_vehicle(handle, vehicle, None)?.is_some()
                }
            };
            if !is_written {
                break;
            }
        }
        out.finish()
    }
}

/// Reads every record of a datagram into `out`, each against the state `baseline` has for it.
fn read<H: DatagramHeader>(
    mut decoder: DatagramDecoder<'_, H>,
    handles: &HandleTable,
    known: &[Option<Known>],
    baseline: impl Fn(EntityHandle, EntityKind) -> Option<EntityState>,
    out: &mut Vec<Sent>,
) -> Result<()> {
    out.clear();
    loop {
        // Outlives the closure, which hands out a borrow of it.
        let base = OnceCell::new();
        let kind_and_base = |handle: EntityHandle| {
            handles.resolve(handle)?;
            let known = known.get(usize::from(handle.index()))?.as_ref()?;
            Some(
                match (
                    known.kind,
                    base.get_or_init(|| baseline(handle, known.kind)),
                ) {
                    (EntityKind::Ped, Some(EntityState::Ped(ped))) => Baseline::Ped(Some(ped)),
                    (EntityKind::Ped, _) => Baseline::Ped(None),
                    (EntityKind::Vehicle, Some(EntityState::Vehicle(vehicle))) => {
                        Baseline::Vehicle(Some(vehicle))
                    }
                    (EntityKind::Vehicle, _) => Baseline::Vehicle(None),
                },
            )
        };
        let (handle, state) = match decoder.next(kind_and_base)? {
            Some(Record::Ped(handle, ped)) => (handle, EntityState::Ped(ped)),
            Some(Record::Vehicle(handle, vehicle)) => (handle, EntityState::Vehicle(vehicle)),
            None => return Ok(()),
        };
        if let Some(entity) = handles.resolve(handle) {
            out.push(Sent {
                entity,
                handle,
                state,
            });
        }
    }
}
