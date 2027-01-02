//! Reading a gate log for a person: the run's outline (its stages, its
//! failures, the programs that used the most CPU) and its lines by number,
//! without the gate's process lines. [`reader`] goes through the file once
//! and then through what is appended, keeping each line's place, not its text;
//! [`view`] serves what it finds to a client.

mod failure;
mod find;
mod index;
mod line;
mod outline;
mod reader;
pub(crate) mod view;
