//! Showing only one kind of result.

use crate::index::{Index, Names};
use crate::search::Hits;
use rayon::prelude::*;

/// In the order of the buttons shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Folders,
    Video,
    Audio,
    Images,
    Documents,
}

impl Filter {
    pub const ALL: [Filter; 6] =
        [Filter::All, Filter::Folders, Filter::Video, Filter::Audio, Filter::Images, Filter::Documents];

    /// Judged by the name alone, as opening millions of files would take hours.
    /// `.ts` is no video here: nearly all of them are TypeScript.
    fn extensions(self) -> &'static str {
        match self {
            Filter::All | Filter::Folders => "",
            Filter::Video => {
                "mkv mp4 avi webm mov m4v mpg mpeg wmv flv vob ogv m2ts mts 3gp divx rmvb rm asf f4v m2v"
            }
            Filter::Audio => {
                "mp3 flac ogg opus m4a m4b wav aac wma ape wv aiff aif alac mka oga mid midi dsf dff ac3 dts mpc"
            }
            Filter::Images => {
                "jpg jpeg png gif webp svg bmp tif tiff heic heif avif jxl ico psd xcf raw cr2 cr3 nef arw dng \
                 orf rw2 raf kra"
            }
            Filter::Documents => {
                "pdf doc docx odt rtf txt md tex xls xlsx ods csv ppt pptx odp epub mobi azw azw3 fb2 djvu ps \
                 pages numbers key"
            }
        }
    }
}

/// An extension as a number, which compares fast. 0 for none or a long one.
fn pack(extension: &[u8]) -> u64 {
    if extension.len() > 8 {
        return 0;
    }
    extension.iter().fold(0, |n, b| n << 8 | u64::from(*b))
}

fn extension(names: &Names, id: u32) -> u64 {
    let name = names.get(id as usize);
    // No need to look further back than the longest one.
    let tail = name.len().saturating_sub(9);
    match name[tail..].iter().rposition(|b| *b == b'.') {
        // A dot at the start makes a hidden file, not an extension.
        Some(dot) if tail + dot > 0 => pack(&name[tail + dot + 1..]),
        _ => 0,
    }
}

impl Hits {
    /// Expects and keeps any order.
    pub fn keep_only(&mut self, index: &Index, filter: Filter) {
        match filter {
            Filter::All => {}
            Filter::Folders => self.files.clear(),
            _ => {
                self.dirs.clear();
                let wanted: Vec<u64> =
                    filter.extensions().split_whitespace().map(|e| pack(e.as_bytes())).collect();
                let names = &index.folded()[1];
                let parts: Vec<Vec<u32>> = self
                    .files
                    .par_chunks(16 * 1024)
                    .map(|ids| {
                        ids.iter().copied().filter(|id| wanted.contains(&extension(names, *id))).collect()
                    })
                    .collect();
                self.files = parts.concat();
            }
        }
    }
}
