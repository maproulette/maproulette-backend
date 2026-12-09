//! Integration tests. Each test starts the service on a local port and talks to it over HTTP.

mod utils;

mod auth;
mod challenge_access;
mod challenge_writes;
mod challenges;
mod comments;
mod cors;
mod db;
mod events;
mod health;
mod routing;
mod tokens;
mod uploads;
