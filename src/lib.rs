//! A desktop Rex client. The server runs every shell, owns every PTY and keeps
//! all scrollback; everything here exists to show it and to send input back.

pub mod backend;
pub mod blockinfo;
pub mod capture;
pub mod components;
pub mod control;
pub mod creators;
pub mod data;
pub mod http;
pub mod icons;
pub mod keymap;
pub mod launch;
pub mod link;
pub mod matcher;
pub mod menu;
pub mod notices;
pub mod actions;
pub mod palette;
pub mod ghostty;
pub mod grid;
pub mod panel;
pub mod panes;
pub mod pictures;
pub mod popup;
pub mod prompt;
pub mod proto;
pub mod session;
pub mod shelf;
pub mod state;
pub mod sidebar;
pub mod tabs;
pub mod stream;
pub mod terminal;
pub mod theme;
pub mod transport;
pub mod ui;
