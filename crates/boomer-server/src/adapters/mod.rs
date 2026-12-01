//! External I/O adapters implementing server ports (HTTP, WebSocket, PostgreSQL, SMTP, Google, Anthropic, Memory).

pub mod admin;
pub mod anthropic;
pub mod db;
pub mod google;
pub mod http;
pub mod improve;
pub mod mail;
pub mod memory;
pub mod ws;
