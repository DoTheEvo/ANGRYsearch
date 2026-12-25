//! Index file: magic, counts, arrays in little endian, CRC-32 of all of it.
//!
//! Files are replaced atomically, and a damaged one is reported as
//! `InvalidData`, so the caller can simply rebuild it.

use crate::areas::{Area, State};
use crate::index::{Columns, Index, Names};
use rayon::prelude::*;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 8] = b"ANGRYix3";

struct Summed<W> {
    inner: W,
    crc: crc32fast::Hasher,
}

impl<W: Write> Write for Summed<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.crc.update(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl Index {
    /// Readable only by its owner, since it lists every file they can see.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(format!(".tmp{}", std::process::id()));
        let result = self.write_file(Path::new(&tmp)).and_then(|()| fs::rename(&tmp, path));
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }

    fn write_file(&self, path: &Path) -> io::Result<()> {
        let file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
        let mut w = BufWriter::with_capacity(1 << 20, file);
        self.write_to(&mut w)?;
        w.into_inner().map_err(|e| e.into_error())?.sync_all()
    }

    pub fn write_to(&self, out: impl Write) -> io::Result<()> {
        let mut w = Summed { inner: out, crc: Default::default() };
        w.write_all(MAGIC)?;
        for n in [self.dirs.len(), self.files.len(), self.dirs.blob.len(), self.files.blob.len()] {
            w.write_all(&(n as u64).to_le_bytes())?;
        }
        w.write_all(&(self.areas.len() as u64).to_le_bytes())?;
        for a in &self.areas {
            let path = a.path.as_os_str().as_bytes();
            w.write_all(&(path.len() as u64).to_le_bytes())?;
            w.write_all(path)?;
            w.write_all(&[a.network as u8, a.state as u8])?;
            w.write_all(&a.scanned_at.to_le_bytes())?;
            w.write_all(&a.full_at.to_le_bytes())?;
            w.write_all(&a.fingerprint.to_le_bytes())?;
            w.write_all(&a.stuck_pid.to_le_bytes())?;
        }
        for m in &self.dir_mtime {
            w.write_all(&m.to_le_bytes())?;
        }
        for size in &self.file_size {
            w.write_all(&size.to_le_bytes())?;
        }
        for list in [
            &self.dir_parent,
            &self.dir_date,
            &self.file_parent,
            &self.file_date,
            &self.dirs.offsets,
            &self.files.offsets,
        ] {
            for n in list {
                w.write_all(&n.to_le_bytes())?;
            }
        }
        w.write_all(&self.dirs.blob)?;
        w.write_all(&self.files.blob)?;
        let crc = w.crc.finalize();
        w.inner.write_all(&crc.to_le_bytes())?;
        w.inner.flush()
    }

    pub fn load(path: &Path) -> io::Result<Index> {
        read(&File::open(path)?)
    }

    pub fn from_bytes(data: &[u8]) -> io::Result<Index> {
        read(data)
    }
}

/// Where an index is read from, by several threads at once.
trait Source: Sync {
    fn size(&self) -> io::Result<u64>;
    fn read_at(&self, at: u64, buf: &mut [u8]) -> io::Result<()>;
}

impl Source for File {
    fn size(&self) -> io::Result<u64> {
        Ok(self.metadata()?.len())
    }

    fn read_at(&self, at: u64, buf: &mut [u8]) -> io::Result<()> {
        self.read_exact_at(buf, at)
    }
}

impl Source for [u8] {
    fn size(&self) -> io::Result<u64> {
        Ok(self.len() as u64)
    }

    fn read_at(&self, at: u64, buf: &mut [u8]) -> io::Result<()> {
        let part = usize::try_from(at).ok().and_then(|at| self.get(at..)?.get(..buf.len()));
        buf.copy_from_slice(part.ok_or(io::ErrorKind::UnexpectedEof)?);
        Ok(())
    }
}

/// Reads one thing after another, and sums up what it read.
struct Reader<'a, S: ?Sized> {
    source: &'a S,
    at: u64,
    /// Where the checksum starts.
    end: u64,
    crc: crc32fast::Hasher,
}

/// How much a thread reads at once. Fits into the cache of a core.
const PIECE: usize = 256 * 1024;

impl<S: Source + ?Sized> Reader<'_, S> {
    /// Before making room for it, so that damaged counts cannot ask for too much.
    fn advance(&mut self, count: usize, size: usize) -> io::Result<u64> {
        let start = self.at;
        let end = count.checked_mul(size).and_then(|n| start.checked_add(n as u64));
        self.at = end.filter(|end| *end <= self.end).ok_or_else(damaged)?;
        Ok(start)
    }

    fn small(&mut self, len: usize) -> io::Result<Vec<u8>> {
        let start = self.advance(len, 1)?;
        let mut out = vec![0; len];
        self.source.read_at(start, &mut out)?;
        self.crc.update(&out);
        Ok(out)
    }

    fn int(&mut self) -> io::Result<u64> {
        Ok(u64::from_le_bytes(self.small(8)?.try_into().expect("8 bytes")))
    }

    fn count(&mut self) -> io::Result<usize> {
        usize::try_from(self.int()?).map_err(|_| damaged())
    }

    fn add(&mut self, sums: Vec<crc32fast::Hasher>) {
        for sum in &sums {
            self.crc.combine(sum);
        }
    }

    fn bytes(&mut self, len: usize) -> io::Result<Vec<u8>> {
        let start = self.advance(len, 1)?;
        let mut out = vec![0; len];
        let source = self.source;
        let sums = out.par_chunks_mut(PIECE).enumerate().map(|(i, part)| {
            source.read_at(start + (i * PIECE) as u64, part)?;
            let mut crc = crc32fast::Hasher::new();
            crc.update(part);
            Ok(crc)
        });
        let sums = sums.collect::<io::Result<_>>()?;
        self.add(sums);
        Ok(out)
    }

    fn numbers<T, const N: usize>(&mut self, count: usize, from: fn([u8; N]) -> T) -> io::Result<Vec<T>>
    where
        T: Copy + Default + Send,
    {
        let start = self.advance(count, N)?;
        let mut out = vec![T::default(); count];
        let source = self.source;
        let sums = out.par_chunks_mut(PIECE / N).enumerate().map_init(
            || vec![0; PIECE],
            |buf, (i, part)| {
                let buf = &mut buf[..part.len() * N];
                source.read_at(start + (i * PIECE) as u64, buf)?;
                let mut crc = crc32fast::Hasher::new();
                crc.update(buf);
                for (n, bytes) in part.iter_mut().zip(buf.as_chunks::<N>().0) {
                    *n = from(*bytes);
                }
                Ok(crc)
            },
        );
        let sums = sums.collect::<io::Result<_>>()?;
        self.add(sums);
        Ok(out)
    }
}

fn damaged() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "index file is damaged or from another version")
}

fn read<S: Source + ?Sized>(source: &S) -> io::Result<Index> {
    let end = source.size()?.checked_sub(4).ok_or_else(damaged)?;
    let mut r = Reader { source, at: 0, end, crc: Default::default() };
    if r.small(MAGIC.len())? != MAGIC {
        return Err(damaged());
    }
    let [dirs, files, dir_bytes, file_bytes, area_count] =
        [r.count()?, r.count()?, r.count()?, r.count()?, r.count()?];
    let mut areas = Vec::new();
    for _ in 0..area_count {
        let len = r.count()?;
        areas.push(Area {
            path: PathBuf::from(OsString::from_vec(r.small(len)?)),
            network: r.small(1)?[0] != 0,
            state: State::from_byte(r.small(1)?[0]).ok_or_else(damaged)?,
            scanned_at: r.int()? as i64,
            full_at: r.int()? as i64,
            fingerprint: r.numbers(1, u32::from_le_bytes)?[0],
            stuck_pid: r.numbers(1, u32::from_le_bytes)?[0],
        });
    }
    let offsets = |n: usize| n.checked_add(1).ok_or_else(damaged);
    let dir_mtime = r.numbers(dirs, i64::from_le_bytes)?;
    let file_size = r.numbers(files, u64::from_le_bytes)?;
    let dir_parent = r.numbers(dirs, u32::from_le_bytes)?;
    let dir_date = r.numbers(dirs, u32::from_le_bytes)?;
    let file_parent = r.numbers(files, u32::from_le_bytes)?;
    let file_date = r.numbers(files, u32::from_le_bytes)?;
    let dir_offsets = r.numbers(offsets(dirs)?, u32::from_le_bytes)?;
    let file_offsets = r.numbers(offsets(files)?, u32::from_le_bytes)?;
    let dirs = Names { blob: r.bytes(dir_bytes)?, offsets: dir_offsets };
    let files = Names { blob: r.bytes(file_bytes)?, offsets: file_offsets };
    let mut crc = [0; 4];
    source.read_at(end, &mut crc)?;
    if r.at != end || r.crc.finalize() != u32::from_le_bytes(crc) {
        return Err(damaged());
    }

    // Search indexes by these values, so check them even though the CRC passed.
    let names_ok = |n: &Names| {
        n.offsets[0] == 0
            && n.offsets[n.len()] as usize == n.blob.len()
            && n.offsets.par_windows(2).all(|w| w[0] < w[1] && n.blob.get(w[1] as usize - 1) == Some(&0))
    };
    let ok = !dirs.is_empty()
        && names_ok(&dirs)
        && names_ok(&files)
        && dir_parent[0] == 0
        && dir_parent.par_iter().enumerate().skip(1).all(|(i, p)| (*p as usize) < i)
        && file_parent.par_iter().all(|p| (*p as usize) < dirs.len());
    if !ok {
        return Err(damaged());
    }
    let mut index = Index::from_columns(Columns {
        dirs,
        dir_parent,
        dir_mtime,
        dir_date,
        files,
        file_parent,
        file_size,
        file_date,
    })?;
    index.set_areas(areas);
    Ok(index)
}
