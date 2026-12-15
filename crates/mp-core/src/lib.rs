//! Core types shared by every part of PlasmLogic: geometry, toolpaths,
//! machine configuration and cutting parameters. Everything is metric
//! internally (mm, mm/min, ms, V); imperial is a display concern only.

pub mod cam;
pub mod config;
pub mod geom;
pub mod heightmap;
pub mod legacy;
pub mod toolpath;

pub use config::{CutParams, MachineConfig};
pub use geom::{Point, Polyline};
pub use toolpath::{Job, Op};
