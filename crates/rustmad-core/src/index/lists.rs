//! Файлы групп IVF: `<k>.i8` — записи векторов подряд, `<k>.ids` — id (16 байт)
//! в том же порядке. Запись — дописывание в конец; чтение — `pread`, без mmap.

use crate::index::quant::record_len;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const ID_LEN: usize = 16;

/// `pread`: read exactly `buf.len()` bytes at `off`, without moving a cursor
/// shared with other readers (Unix `read_exact_at`, Windows `seek_read`).
fn read_at(f: &File, buf: &mut [u8], off: u64) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        f.read_exact_at(buf, off)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let mut done = 0;
        while done < buf.len() {
            let n = f.seek_read(&mut buf[done..], off + done as u64)?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "short read"));
            }
            done += n;
        }
        Ok(())
    }
}

pub struct Lists {
    dir: PathBuf,
    rec: usize,
}

impl Lists {
    pub fn open(dir: &Path, dim: usize) -> io::Result<Lists> {
        std::fs::create_dir_all(dir)?;
        Ok(Lists {
            dir: dir.to_path_buf(),
            rec: record_len(dim),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn paths(&self, k: u32) -> (PathBuf, PathBuf) {
        (
            self.dir.join(format!("{k}.i8")),
            self.dir.join(format!("{k}.ids")),
        )
    }

    /// Число целых записей в файлах группы (по файлу id).
    pub fn len(&self, k: u32) -> io::Result<u64> {
        let (_, ids) = self.paths(k);
        match std::fs::metadata(ids) {
            Ok(m) => Ok(m.len() / ID_LEN as u64),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(0),
            Err(e) => Err(e),
        }
    }

    /// Дописывает записи в конец группы `k` и ждёт записи на диск.
    /// Возвращает номер слота первой записи.
    pub fn append(&self, k: u32, recs: &[([u8; 16], Vec<u8>)]) -> io::Result<u64> {
        self.append_inner(k, recs, true)
    }

    /// Как `append`, но без ожидания диска: для перестройки, `sync` — в конце.
    pub fn append_unsynced(&self, k: u32, recs: &[([u8; 16], Vec<u8>)]) -> io::Result<u64> {
        self.append_inner(k, recs, false)
    }

    /// Ждёт записи файлов группы на диск. Нет файлов — ничего не делает.
    pub fn sync(&self, k: u32) -> io::Result<()> {
        let (vp, ip) = self.paths(k);
        for p in [vp, ip] {
            match File::open(&p) {
                Ok(f) => f.sync_all()?,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn append_inner(&self, k: u32, recs: &[([u8; 16], Vec<u8>)], sync: bool) -> io::Result<u64> {
        let first = self.len(k)?;
        let (vp, ip) = self.paths(k);
        let mut v = Vec::with_capacity(recs.len() * self.rec);
        let mut ids = Vec::with_capacity(recs.len() * ID_LEN);
        for (id, rec) in recs {
            if rec.len() != self.rec {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "vector record has wrong length",
                ));
            }
            v.extend_from_slice(rec);
            ids.extend_from_slice(id);
        }
        let open = |p: &Path| OpenOptions::new().create(true).append(true).open(p);
        let mut fv = open(&vp)?;
        let mut fi = open(&ip)?;
        // Файлы могут быть длиннее `first` после сбоя: выравниваем по id.
        fv.set_len(first * self.rec as u64)?;
        fi.set_len(first * ID_LEN as u64)?;
        fv.write_all(&v)?;
        fi.write_all(&ids)?;
        if sync {
            fv.sync_data()?;
            fi.sync_data()?;
        }
        Ok(first)
    }

    /// Первые `count` записей группы: id и записи векторов подряд.
    pub fn read(&self, k: u32, count: u64) -> io::Result<(Vec<[u8; 16]>, Vec<u8>)> {
        if count == 0 {
            return Ok((Vec::new(), Vec::new()));
        }
        let (vp, ip) = self.paths(k);
        let mut v = vec![0u8; count as usize * self.rec];
        read_at(&File::open(vp)?, &mut v, 0)?;
        let mut raw = vec![0u8; count as usize * ID_LEN];
        read_at(&File::open(ip)?, &mut raw, 0)?;
        let ids = raw.as_chunks::<ID_LEN>().0.to_vec();
        Ok((ids, v))
    }

    /// Одна запись вектора по номеру слота.
    pub fn read_one(&self, k: u32, slot: u64) -> io::Result<Vec<u8>> {
        let (vp, _) = self.paths(k);
        let mut v = vec![0u8; self.rec];
        read_at(&File::open(vp)?, &mut v, slot * self.rec as u64)?;
        Ok(v)
    }

    /// Обрезает группу до `count` записей. Нет файлов — ничего не делает.
    pub fn truncate(&self, k: u32, count: u64) -> io::Result<()> {
        let (vp, ip) = self.paths(k);
        for (p, unit) in [(vp, self.rec), (ip, ID_LEN)] {
            match OpenOptions::new().write(true).open(&p) {
                Ok(f) => {
                    f.set_len(count * unit as u64)?;
                    f.sync_data()?;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Переписывает первые `count` записей группы без тех, где `keep(slot)` ложно:
    /// во временные файлы, затем `rename`. Возвращает число оставленных записей.
    pub fn rewrite(&self, k: u32, count: u64, keep: impl Fn(u64) -> bool) -> io::Result<u64> {
        let (ids, v) = self.read(k, count)?;
        let mut nv = Vec::with_capacity(v.len());
        let mut ni = Vec::with_capacity(ids.len() * ID_LEN);
        let mut kept = 0;
        for (slot, id) in ids.iter().enumerate() {
            if keep(slot as u64) {
                nv.extend_from_slice(&v[slot * self.rec..(slot + 1) * self.rec]);
                ni.extend_from_slice(id);
                kept += 1;
            }
        }
        let (vp, ip) = self.paths(k);
        for (p, data) in [(&vp, &nv), (&ip, &ni)] {
            let tmp = p.with_extension(format!(
                "{}.tmp",
                p.extension().and_then(|e| e.to_str()).unwrap_or("")
            ));
            let mut f = File::create(&tmp)?;
            f.write_all(data)?;
            f.sync_data()?;
            std::fs::rename(&tmp, p)?;
        }
        Ok(kept)
    }

    fn new_paths(&self, k: u32) -> (PathBuf, PathBuf) {
        (
            self.dir.join(format!("{k}.i8.new")),
            self.dir.join(format!("{k}.ids.new")),
        )
    }

    /// Первая фаза сжатия: оставленные записи — в `<k>.i8.new` / `<k>.ids.new`
    /// (с fsync). Возвращает число оставленных записей.
    pub fn rewrite_new(&self, k: u32, count: u64, keep: impl Fn(u64) -> bool) -> io::Result<u64> {
        let (ids, v) = self.read(k, count)?;
        let mut nv = Vec::with_capacity(v.len());
        let mut ni = Vec::with_capacity(ids.len() * ID_LEN);
        let mut kept = 0;
        for (slot, id) in ids.iter().enumerate() {
            if keep(slot as u64) {
                nv.extend_from_slice(&v[slot * self.rec..(slot + 1) * self.rec]);
                ni.extend_from_slice(id);
                kept += 1;
            }
        }
        let (vn, inn) = self.new_paths(k);
        for (p, data) in [(&vn, &nv), (&inn, &ni)] {
            let mut f = File::create(p)?;
            f.write_all(data)?;
            f.sync_data()?;
        }
        Ok(kept)
    }

    /// Вторая фаза: `.new` становятся файлами группы. Нет `.new` — ничего.
    pub fn swap_new(&self, k: u32) -> io::Result<()> {
        let (vp, ip) = self.paths(k);
        let (vn, inn) = self.new_paths(k);
        for (n, p) in [(vn, vp), (inn, ip)] {
            match std::fs::rename(&n, &p) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Удаляет все `.new` (первая фаза без коммита).
    pub fn drop_all_new(&self) -> io::Result<()> {
        for e in std::fs::read_dir(&self.dir)? {
            let p = e?.path();
            if p.extension().is_some_and(|x| x == "new") {
                std::fs::remove_file(p)?;
            }
        }
        Ok(())
    }
}
