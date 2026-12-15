//! Link detection: pure text logic, no UI. Positions are char indices into
//! the text, which match `LogicalLine::cells`.

pub mod chain;
pub mod paths;
pub mod scheme;
pub mod url;
