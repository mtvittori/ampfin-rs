//! Ampfin's engine, without any screen: the Jellyfin client, the library with its merged
//! artists, and the sync onto a Rockbox iPod.

pub mod api;
pub mod cache;
pub mod config;
pub mod covers;
pub mod dr;
pub mod eq;
pub mod info;
pub mod ipod;
pub mod library;
pub mod merge;
pub mod mix;
pub mod models;
pub mod stats;
pub mod timeutil;
