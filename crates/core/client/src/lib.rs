//! Client logic, independent of the game.
//!
//! # Owns
//! What a client does between the game API and the network: connection, prediction input and
//! entity display.
//!
//! # Must not
//! Use anything except `sixm-game-api`, `sixm-net`, `sixm-sync`, `sixm-proto`, `sixm-common` and
//! `sixm-telemetry` (`sixm-ui` and `sixm-scripting` once they exist).
//! Touch native code, a layer or a Windows API.
//! Use `unsafe`.
//!
//! # Depends on
//! `sixm-game-api` for the game, `sixm-sync` for the state of the server, `sixm-proto` for its
//! `Welcome`, `sixm-net` for the connection, `sixm-common` for ids and ticks, `sixm-telemetry` for
//! the time.
//!
//! # Entry points
//! [`connect`](connect::connect) (module `connect`), up to the `Welcome`; [`ClientFrame`] (module
//! `frame`), what a client does in each frame of the game; [`queues`](queue::queues) (module `queue`),
//! between the network thread and the game thread; [`Session`] (module
//! `session`), one session from its `Welcome` on; [`RemoteEntities`] (module
//! `entity`), the entities of the others in this game; [`Environment`] (module `environment`), the
//! server's time of day and weather in it; [`SeatState`] (module `ownership`), the seat of this
//! player; [`ClientMetrics`] (module `metrics`), what is counted of all that; [`OwnerLog`] and [`ObserverLog`] (module
//! `position_log`), what the exit test compares.
#![forbid(unsafe_code)]

mod body;
pub mod connect;
pub mod entity;
pub mod environment;
pub mod frame;
mod local;
pub mod metrics;
pub mod ownership;
mod pace;
pub mod position_log;
pub mod queue;
mod sent;
pub mod session;

pub use connect::{ConnectError, ConnectState, connect};
pub use entity::{Change, FrameMoves, RemoteEntities};
pub use environment::Environment;
pub use frame::{ClientFrame, FrameStats, Held, Link};
pub use local::OwnPed;
pub use metrics::ClientMetrics;
pub use ownership::{SeatRefusal, SeatState};
pub use position_log::{LogInfo, ObserverLog, OwnerLog, PositionLogs};
pub use queue::{GameEnd, NetEnd, Outgoing, queues};
pub use sent::{Sent, SentUpdates};
pub use session::{Echoed, Session};
