//! Caption import/export and grouping.
use crate::project::*;
/// Group words into readable captions (max ~42 chars, break on pauses and punctuation).
pub fn group_words(_words: &[CaptionWord], _project: &mut Project) -> Vec<Caption> { vec![] }
/// SRT in OUTPUT time, skipping what was cut.
pub fn to_srt(_p: &Project) -> String { String::new() }
pub fn to_vtt(_p: &Project) -> String { String::new() }
pub fn parse_srt(_s: &str, _project: &mut Project) -> anyhow::Result<Vec<Caption>> { Ok(vec![]) }
