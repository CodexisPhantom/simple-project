//! Client logic, independent of the game.
//!
//! # Owns
//! What a client does between the game API and the network: connection, prediction input and
//! entity display.
//!
//! # Must not
//! Use anything except `sixm-game-api`, `sixm-net`, `sixm-sync`, `sixm-proto`, `sixm-common`,
//! `sixm-telemetry`, `sixm-resources`, `sixm-scripting`, `sixm-security` and `sixm-ui`.
//! Touch native code, a layer or a Windows API.
//! Use `unsafe`.
//!
//! # Depends on
//! `sixm-game-api` for the game, `sixm-sync` for the state of the server, `sixm-proto` for its
//! `Welcome`, `sixm-net` for the connection, `sixm-common` for ids and ticks, `sixm-telemetry` for
//! the time, `sixm-resources` for the packages of the server and `sixm-scripting` for the client
//! scripts in them, `sixm-security` for the ids of their resources,
//! `sixm-ui` for the bridge to their pages.
//!
//! # Entry points
//! [`connect`](connect::connect) (module `connect`), up to the `Welcome`; [`visit`](visit::visit) (module
//! `visit`), from the address of a server to the end of the connection; [`ClientFrame`] (module
//! `frame`), what a client does in each frame of the game; [`queues`](queue::queues) (module `queue`),
//! between the network thread and the game thread; [`Play`] (module `play`), the sessions of
//! [`visit`](visit::visit) on the game thread; [`Session`] (module
//! `session`), one session from its `Welcome` on; [`RemoteEntities`] (module
//! `entity`), the entities of the others in this game; [`Cleanup`], what removes them when a
//! session ends; [`Environment`] (module `environment`), the
//! server's time of day and weather in it; [`SeatState`] (module `ownership`), the seat of this
//! player; [`ClientMetrics`] (module `metrics`), what is counted of all that; [`OwnerLog`] and [`ObserverLog`] (module
//! `position_log`), what the exit test compares; [`ClientScripts`] (module `script`), the scripts of
//! the resources and the game they reach.
#![forbid(unsafe_code)]

mod body;
#[cfg(unix)]
pub mod bridge;
pub mod connect;
pub mod entity;
pub mod environment;
pub mod frame;
mod local;
pub mod metrics;
pub mod ownership;
mod pace;
pub mod play;
pub mod position_log;
pub mod queue;
pub mod script;
mod sent;
pub mod session;
pub mod visit;

pub use body::Cleanup;
pub use connect::{ConnectError, ConnectState, connect};
pub use entity::{Change, FrameMoves, RemoteEntities};
pub use environment::Environment;
pub use frame::{ClientFrame, FrameStats, Held, Link};
pub use local::OwnPed;
pub use metrics::ClientMetrics;
pub use ownership::{SeatRefusal, SeatState};
pub use play::{Joins, NewBrowser, Play, play};
pub use position_log::{LogInfo, ObserverLog, OwnerLog, PositionLogs};
pub use queue::{GameEnd, NetEnd, Outgoing, queues};
pub use script::{ClientScripts, FetchEnd, PackageFeed, PageFiles, package_feed};
pub use sent::{Sent, SentUpdates};
pub use session::{Echoed, Session};
pub use visit::{News, Trouble, visit};
