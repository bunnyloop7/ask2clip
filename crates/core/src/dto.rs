//! Data that crosses the IPC border (docs/02 §4.3, §4.4). The TypeScript types are generated from
//! here with `npm run gen:types`.

mod ai;
mod app;
mod error;
mod job;
mod settings;
mod source;
mod tool;

pub use ai::*;
pub use app::*;
pub use error::*;
pub use job::*;
pub use settings::*;
pub use source::*;
pub use tool::*;
