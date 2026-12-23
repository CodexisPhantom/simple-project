//! The central services as a launcher and a server see them (services.md §2).
//!
//! `api` has the JSON bodies, which the services use too: one struct is the contract. The messages
//! of the master list are in [`listing`](crate::listing), and what a server says of itself without any
//! of the services in [`info`]. The client itself is behind the feature
//! `services`, so that the client DLL, which never calls the services, has no HTTP in it.

pub mod api;
#[cfg(feature = "services")]
mod client;
pub mod info;
#[cfg(feature = "services")]
mod listed;
#[cfg(feature = "services")]
mod session;
mod store;

pub use api::{BrowseQuery, MAX_REPORT_TEXT_BYTES, ReportCategory, Sort};
#[cfg(feature = "services")]
pub use client::{ServicesClient, ServicesError};
pub use info::ServerInfo;
#[cfg(feature = "services")]
pub use listed::{Beat, Change, ListedServer};
#[cfg(feature = "services")]
pub use session::{Session, Surroundings};
pub use store::{Kept, TokenStore};

#[cfg(all(test, feature = "services"))]
mod tests;
