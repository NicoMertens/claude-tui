//! Dispatcher für Build- und Testläufe: Sessions fragen vor einem Lauf an und bekommen „lokal“,
//! „auf Rechner X“ oder „warten“. claude-tui kennt dabei keine Projekte — welche Arten von Läufen
//! es gibt, wie viele lokal zugleich laufen und woran man sie in der Prozessliste erkennt, steht in
//! `dispatch.json`.

pub mod broker;
pub mod client;
pub mod config;
pub mod load;
pub mod server;
