//! Linux can't block a single app without administrator rules for each one, so this isn't offered there.
use std::collections::BTreeSet;

#[derive(Default, Clone, Debug)]
pub struct Blocked { pub paths: BTreeSet<String>, pub on: bool }

pub fn blockable(_: &str) -> bool { false }
