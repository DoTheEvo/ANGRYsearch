//! Full-path search by brute force over the folded names.
//!
//! A word matches a path if it occurs anywhere in it. Each directory gets a bit
//! mask of the words its own path contains, inherited from its parent, so only
//! names are ever scanned, never whole paths.

use crate::fold::{fold, fold_with_origin};
use crate::index::{Index, Kind, Names};
use memchr::memmem::Finder;
use rayon::prelude::*;
use std::fmt;
use std::ops::Range;

const CHUNK: usize = 16 * 1024;
const MAX_WORDS: usize = 32;

#[derive(Debug)]
pub enum QueryError {
    TooManyWords,
    Regex(regex::Error),
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            QueryError::TooManyWords => write!(f, "more than {MAX_WORDS} words"),
            QueryError::Regex(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for QueryError {}

/// Matching ids. Ascending, which is by path, until sorted otherwise.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Hits {
    pub dirs: Vec<u32>,
    pub files: Vec<u32>,
    /// Show files above folders instead of below.
    pub files_first: bool,
}

impl Hits {
    pub fn len(&self) -> usize {
        self.dirs.len() + self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn groups(&self) -> [(Kind, &[u32]); 2] {
        let (dirs, files) = ((Kind::Dir, self.dirs.as_slice()), (Kind::File, self.files.as_slice()));
        if self.files_first { [files, dirs] } else { [dirs, files] }
    }

    pub fn get(&self, row: usize) -> Option<(Kind, u32)> {
        let [(first, a), (second, b)] = self.groups();
        match a.get(row) {
            Some(id) => Some((first, *id)),
            None => Some((second, *b.get(row - a.len())?)),
        }
    }

    pub fn row_of(&self, kind: Kind, id: u32) -> Option<usize> {
        let [(first, a), (_, b)] = self.groups();
        let (list, above) = if kind == first { (a, 0) } else { (b, a.len()) };
        list.iter().position(|i| *i == id).map(|row| above + row)
    }
}

enum Term {
    Plain(Box<Finder<'static>>),
    /// A word containing `/`, split on it: the first part must end a name, the
    /// last must start one, those between must be whole names.
    Slashed(Vec<Vec<u8>>),
}

enum Mode {
    Words { terms: Vec<Term>, wanted: u32, unwanted: u32 },
    Regex(regex::bytes::Regex),
}

pub struct Query(Mode);

impl Query {
    /// Words in any order. `-word` excludes, `"two words"` keeps spaces.
    pub fn words(text: &str) -> Result<Query, QueryError> {
        let (mut terms, mut wanted, mut unwanted) = (Vec::new(), 0u32, 0u32);
        for (word, negative) in split_words(text) {
            if terms.len() == MAX_WORDS {
                return Err(QueryError::TooManyWords);
            }
            let bit = 1 << terms.len();
            if negative {
                unwanted |= bit
            } else {
                wanted |= bit
            }
            let word = fold(word.as_bytes());
            terms.push(if word.contains(&b'/') {
                Term::Slashed(word.split(|b| *b == b'/').map(<[u8]>::to_vec).collect())
            } else {
                Term::Plain(Box::new(Finder::new(&word).into_owned()))
            });
        }
        Ok(Query(Mode::Words { terms, wanted, unwanted }))
    }

    /// Case-insensitive regular expression on names only, not whole paths.
    pub fn regex(pattern: &str) -> Result<Query, QueryError> {
        regex::bytes::RegexBuilder::new(pattern)
            .case_insensitive(true)
            .build()
            .map(|r| Query(Mode::Regex(r)))
            .map_err(QueryError::Regex)
    }

    /// Byte ranges of `path` to highlight, sorted and not overlapping.
    pub fn highlights(&self, path: &[u8]) -> Vec<Range<usize>> {
        let mut found: Vec<Range<usize>> = Vec::new();
        match &self.0 {
            Mode::Regex(re) => {
                let name = path.iter().rposition(|b| *b == b'/').map_or(0, |i| i + 1);
                found.extend(re.find_iter(&path[name..]).map(|m| m.start() + name..m.end() + name));
            }
            Mode::Words { terms, wanted, .. } => {
                let (folded, origin) = fold_with_origin(path);
                for (_, term) in terms.iter().enumerate().filter(|(i, _)| wanted & (1 << i) != 0) {
                    let joined;
                    let word = match term {
                        Term::Plain(f) => f.needle(),
                        Term::Slashed(parts) => {
                            joined = parts.join(&b'/');
                            &joined
                        }
                    };
                    if !word.is_empty() {
                        found.extend(
                            memchr::memmem::find_iter(&folded, word)
                                .map(|at| origin[at].start..origin[at + word.len() - 1].end),
                        );
                    }
                }
            }
        }
        found.retain(|r| !r.is_empty());
        found.sort_unstable_by_key(|r| r.start);
        let mut merged: Vec<Range<usize>> = Vec::new();
        for r in found {
            match merged.last_mut() {
                Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
                _ => merged.push(r),
            }
        }
        merged
    }

    pub fn run(&self, index: &Index) -> Hits {
        match &self.0 {
            Mode::Words { terms, wanted, unwanted } => run_words(index, terms, *wanted, *unwanted),
            Mode::Regex(re) => Hits {
                dirs: regex_names(&index.dirs, re),
                files: regex_names(&index.files, re),
                files_first: false,
            },
        }
    }
}

fn split_words(text: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        if chars.peek().is_none() {
            return out;
        }
        let negative = chars.next_if_eq(&'-').is_some();
        let (mut word, mut quoted) = (String::new(), false);
        while let Some(c) = chars.next_if(|c| quoted || !c.is_whitespace()) {
            if c == '"' { quoted = !quoted } else { word.push(c) }
        }
        // A lone `-` or an open quote is a word still being typed.
        if !word.is_empty() {
            out.push((word, negative));
        }
    }
}

fn run_words(index: &Index, terms: &[Term], wanted: u32, unwanted: u32) -> Hits {
    if terms.is_empty() {
        let all = |n: usize| (0..n as u32).into_par_iter().collect();
        return Hits { dirs: all(index.dirs.len()), files: all(index.files.len()), files_first: false };
    }
    let [dirs_folded, files_folded] = index.folded();
    let keep = |mask: u32| mask & wanted == wanted && mask & unwanted == 0;

    let endings: Vec<Option<Vec<bool>>> = terms
        .iter()
        .map(|t| match t {
            Term::Plain(_) => None,
            Term::Slashed(parts) => Some(slash_parents(index, parts)),
        })
        .collect();

    let scan = |names: &Names, parents: &[u32], start: usize| {
        let end = (start + CHUNK).min(names.len());
        let mut masks = vec![0u32; end - start];
        for (i, term) in terms.iter().enumerate() {
            match term {
                Term::Plain(f) => mark_plain(names, start, &mut masks, f, 1 << i),
                Term::Slashed(parts) => {
                    let ok = endings[i].as_ref().unwrap();
                    let last = parts.last().unwrap();
                    for (k, mask) in masks.iter_mut().enumerate() {
                        let e = start + k;
                        // The root is its own parent but has no `/` before it.
                        let is_root = std::ptr::eq(names, dirs_folded) && e == 0;
                        if !is_root && ok[parents[e] as usize] && names.get(e).starts_with(last) {
                            *mask |= 1 << i;
                        }
                    }
                }
            }
        }
        masks
    };

    let mut dir_masks: Vec<u32> =
        chunk_starts(index.dirs.len()).flat_map_iter(|s| scan(dirs_folded, &index.dir_parent, s)).collect();
    // Parents come first, so one pass carries bits all the way down.
    for d in 1..dir_masks.len() {
        dir_masks[d] |= dir_masks[index.dir_parent[d] as usize];
    }

    let files: Vec<Vec<u32>> = chunk_starts(index.files.len())
        .map(|start| {
            let masks = scan(files_folded, &index.file_parent, start);
            let parents = &index.file_parent[start..];
            (start as u32..)
                .zip(masks.iter().zip(parents))
                .filter(|(_, (m, p))| keep(**m | dir_masks[**p as usize]))
                .map(|(id, _)| id)
                .collect()
        })
        .collect();

    Hits {
        dirs: (0..).zip(&dir_masks).filter(|(_, m)| keep(**m)).map(|(id, _)| id).collect(),
        files: files.concat(),
        files_first: false,
    }
}

fn chunk_starts(n: usize) -> impl IndexedParallelIterator<Item = usize> {
    (0..n.div_ceil(CHUNK)).into_par_iter().map(|c| c * CHUNK)
}

/// Set `bit` for every name in the chunk that contains the needle.
fn mark_plain(names: &Names, first: usize, masks: &mut [u32], finder: &Finder, bit: u32) {
    let offsets = &names.offsets[first..=first + masks.len()];
    let end = offsets[masks.len()] as usize;
    let (mut entry, mut pos) = (0, offsets[0] as usize);
    while let Some(hit) = finder.find(&names.blob[pos..end]) {
        let at = (pos + hit) as u32;
        // Usually a near neighbor; otherwise jump.
        let near = (entry + 8).min(masks.len());
        entry = match (entry..near).find(|e| offsets[e + 1] > at) {
            Some(e) => e,
            None => near + offsets[near + 1..].partition_point(|o| *o <= at),
        };
        masks[entry] |= bit;
        entry += 1;
        if entry == masks.len() {
            break;
        }
        pos = offsets[entry] as usize;
    }
}

/// Directories whose children complete the word if their name starts with its
/// last part.
fn slash_parents(index: &Index, parts: &[Vec<u8>]) -> Vec<bool> {
    let names = &index.folded()[0];
    let mut ok: Vec<bool> = (0..names.len()).map(|d| names.get(d).ends_with(&parts[0])).collect();
    for part in &parts[1..parts.len() - 1] {
        ok = (0..names.len())
            .map(|d| d != 0 && ok[index.dir_parent[d] as usize] && names.get(d) == part.as_slice())
            .collect();
    }
    ok
}

fn regex_names(names: &Names, re: &regex::bytes::Regex) -> Vec<u32> {
    let parts: Vec<Vec<u32>> = chunk_starts(names.len())
        .map(|s| {
            (s..(s + CHUNK).min(names.len()))
                .filter(|i| re.is_match(names.get(*i)))
                .map(|i| i as u32)
                .collect()
        })
        .collect();
    parts.concat()
}
