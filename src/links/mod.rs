//! Link detection: pure text logic, no UI. Positions are char indices into
//! the text, which match `LogicalLine::cells`.

pub mod chain;
pub mod file_url;
pub mod open;
pub mod paths;
pub mod preview;
pub mod read;
pub mod resolve;
pub mod scheme;
pub mod url;
