use crate::ssh::{self, shell_quote as q, Progress, SftpConn, SshHandle};
use anyhow::{anyhow, bail, Result};
use russh::ChannelMsg;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::OpenFlags;
use std::io::{Read, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

const PART: &str = ".burrow-part";
const CHUNK: usize = 256 * 1024;
const TAIL: u64 = 64 * 1024;
pub const PARALLEL: usize = 4;

pub fn remote_shell_path(p: &str) -> String {
    let p = p.trim();
    if p == "~" {
        "\"$HOME\"".into()
    } else if let Some(rest) = p.strip_prefix("~/") {
        format!("\"$HOME\"/{}", q(rest))
    } else if p.starts_with('-') {
        q(&format!("./{p}"))
    } else {
        q(p)
    }
}

async fn can_stream(h: &SshHandle) -> bool {
    ssh::exec(h, "command -v tar >/dev/null 2>&1 && command -v gzip >/dev/null 2>&1 && echo yes", std::time::Duration::from_secs(15), None)
        .await
        .is_ok_and(|r| r.stdout.trim() == "yes")
}

pub async fn upload(conn: &SftpConn, local: &Path, remote: &str, prog: &Progress) -> Result<()> {
    if local.is_dir() {
        if can_stream(&conn.handle).await {
            return upload_tree(&conn.handle, local, remote, prog).await;
        }
        return ssh::upload(&conn.sftp, local, remote, prog).await;
    }
    upload_file(&conn.sftp, local, remote, prog).await
}

pub async fn download(conn: &SftpConn, remote: &str, local: &Path, prog: &Progress) -> Result<()> {
    let meta = conn.sftp.metadata(remote.to_string()).await.map_err(|e| anyhow!("Cannot read {remote}: {e}"))?;
    if meta.is_dir() {
        let name = remote.trim_end_matches('/').rsplit('/').next().unwrap_or("");
        if !name.is_empty() && can_stream(&conn.handle).await {
            return download_tree(&conn.handle, remote, local, prog).await;
        }
        return ssh::download(&conn.sftp, remote, local, prog).await;
    }
    download_file(&conn.sftp, remote, local, prog).await
}

async fn read_exact_at<R: tokio::io::AsyncRead + tokio::io::AsyncSeek + Unpin>(r: &mut R, at: u64, len: usize) -> Option<Vec<u8>> {
    r.seek(SeekFrom::Start(at)).await.ok()?;
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).await.ok()?;
    Some(buf)
}

pub async fn upload_file(sftp: &SftpSession, local: &Path, remote: &str, prog: &Progress) -> Result<()> {
    let size = std::fs::metadata(local)?.len();
    prog.total.fetch_add(size, Ordering::Relaxed);
    let part = format!("{remote}{PART}");
    let mut src = tokio::fs::File::open(local).await?;
    let mut offset = sftp.metadata(part.clone()).await.ok().and_then(|m| m.size).filter(|s| *s > 0 && *s <= size).unwrap_or(0);
    if offset > 0 {
        let n = offset.min(TAIL);
        let same = match sftp.open(part.clone()).await {
            Ok(mut rf) => {
                let theirs = read_exact_at(&mut rf, offset - n, n as usize).await;
                let ours = read_exact_at(&mut src, offset - n, n as usize).await;
                theirs.is_some() && theirs == ours
            }
            Err(_) => false,
        };
        if !same {
            offset = 0;
        }
    }
    let dst = if offset > 0 {
        let mut f = sftp.open_with_flags(part.clone(), OpenFlags::WRITE).await.map_err(|e| anyhow!("Cannot write {remote}: {e}"))?;
        f.seek(SeekFrom::Start(offset)).await?;
        src.seek(SeekFrom::Start(offset)).await?;
        prog.done.fetch_add(offset, Ordering::Relaxed);
        f
    } else {
        src.seek(SeekFrom::Start(0)).await?;
        sftp.create(part.clone()).await.map_err(|e| anyhow!("Cannot write {remote}: {e}"))?
    };
    ssh::copy_stream(src, dst, prog).await?;
    if sftp.rename(part.clone(), remote.to_string()).await.is_err() {
        let _ = sftp.remove_file(remote.to_string()).await;
        sftp.rename(part, remote.to_string()).await.map_err(|e| anyhow!("Cannot finish {remote}: {e}"))?;
    }
    prog.files.fetch_add(1, Ordering::Relaxed);
    Ok(())
}

pub async fn download_file(sftp: &SftpSession, remote: &str, local: &Path, prog: &Progress) -> Result<()> {
    let size = sftp.metadata(remote.to_string()).await.map_err(|e| anyhow!("Cannot read {remote}: {e}"))?.size.unwrap_or(0);
    prog.total.fetch_add(size, Ordering::Relaxed);
    let mut part_name = local.file_name().unwrap_or_default().to_os_string();
    part_name.push(PART);
    let part = local.with_file_name(part_name);
    let mut src = sftp.open(remote.to_string()).await.map_err(|e| anyhow!("Cannot read {remote}: {e}"))?;
    let mut offset = std::fs::metadata(&part).map(|m| m.len()).ok().filter(|s| *s > 0 && *s <= size).unwrap_or(0);
    if offset > 0 {
        let n = offset.min(TAIL);
        let ours = match tokio::fs::File::open(&part).await {
            Ok(mut f) => read_exact_at(&mut f, offset - n, n as usize).await,
            Err(_) => None,
        };
        let theirs = read_exact_at(&mut src, offset - n, n as usize).await;
        if ours.is_none() || ours != theirs {
            offset = 0;
        }
    }
    let dst = if offset > 0 {
        src.seek(SeekFrom::Start(offset)).await?;
        prog.done.fetch_add(offset, Ordering::Relaxed);
        tokio::fs::OpenOptions::new().append(true).open(&part).await?
    } else {
        src.seek(SeekFrom::Start(0)).await?;
        tokio::fs::File::create(&part).await?
    };
    ssh::copy_stream(src, dst, prog).await?;
    std::fs::rename(&part, local)?;
    prog.files.fetch_add(1, Ordering::Relaxed);
    Ok(())
}

enum Piece {
    Data(Vec<u8>),
    File(u64),
}

struct ChunkWriter {
    tx: tokio::sync::mpsc::Sender<Piece>,
    buf: Vec<u8>,
}

impl ChunkWriter {
    fn send(&mut self) -> std::io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let data = std::mem::replace(&mut self.buf, Vec::with_capacity(CHUNK));
        self.tx.blocking_send(Piece::Data(data)).map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "transfer stopped"))
    }
}

impl Write for ChunkWriter {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(b);
        if self.buf.len() >= CHUNK {
            self.send()?;
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.send()
    }
}

fn tree_size(root: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(e.path()),
                Ok(t) if t.is_file() => total += e.metadata().map(|m| m.len()).unwrap_or(0),
                _ => {}
            }
        }
    }
    total
}

fn pack_tree(root: &Path, tx: tokio::sync::mpsc::Sender<Piece>) -> Result<()> {
    let writer = ChunkWriter { tx: tx.clone(), buf: Vec::with_capacity(CHUNK) };
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(writer, flate2::Compression::fast()));
    tar.follow_symlinks(false);
    let mut stack = vec![(root.to_path_buf(), PathBuf::new())];
    while let Some((dir, rel)) = stack.pop() {
        for e in std::fs::read_dir(&dir)?.flatten() {
            let name = rel.join(e.file_name());
            let ft = e.file_type()?;
            if ft.is_dir() {
                tar.append_dir(&name, e.path())?;
                stack.push((e.path(), name));
            } else {
                tar.append_path_with_name(e.path(), &name).map_err(|err| anyhow!("{}: {err}", e.path().display()))?;
                if ft.is_file() {
                    let _ = tx.blocking_send(Piece::File(e.metadata().map(|m| m.len()).unwrap_or(0)));
                }
            }
        }
    }
    tar.into_inner()?.finish()?.flush()?;
    Ok(())
}

async fn finish(ch: &mut russh::Channel<russh::client::Msg>) -> (Option<u32>, String) {
    let (mut code, mut err) = (None, Vec::new());
    while let Some(msg) = ch.wait().await {
        match msg {
            ChannelMsg::ExtendedData { data, .. } => err.extend_from_slice(&data),
            ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
            ChannelMsg::Close => break,
            _ => {}
        }
    }
    (code, String::from_utf8_lossy(&err).trim().to_string())
}

pub async fn upload_tree(h: &SshHandle, local: &Path, remote: &str, prog: &Progress) -> Result<()> {
    prog.total.fetch_add(tree_size(local), Ordering::Relaxed);
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    let root = local.to_path_buf();
    let packer = tokio::task::spawn_blocking(move || pack_tree(&root, tx));
    let mut ch = h.channel_open_session().await?;
    let dest = remote_shell_path(remote);
    ch.exec(true, format!("mkdir -p -- {dest} && tar -xzf - -C {dest}")).await?;
    let mut writer = ch.make_writer();
    let send = async move {
        while let Some(piece) = rx.recv().await {
            if prog.cancel.load(Ordering::Relaxed) {
                break;
            }
            match piece {
                Piece::Data(d) => {
                    if writer.write_all(&d).await.is_err() {
                        break;
                    }
                }
                Piece::File(n) => {
                    prog.done.fetch_add(n, Ordering::Relaxed);
                    prog.files.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
        drop(rx);
        let _ = writer.shutdown().await;
    };
    let ((), (code, err)) = tokio::join!(send, finish(&mut ch));
    let packed = packer.await.map_err(|e| anyhow!("{e}"))?;
    if prog.cancel.load(Ordering::Relaxed) {
        bail!("Cancelled");
    }
    if code != Some(0) {
        bail!("Unpacking on the server failed: {}", if err.is_empty() { "no error message".into() } else { err });
    }
    packed
}

struct ChunkReader {
    rx: tokio::sync::mpsc::Receiver<Vec<u8>>,
    cur: Vec<u8>,
    pos: usize,
}

impl Read for ChunkReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.pos >= self.cur.len() {
            match self.rx.blocking_recv() {
                Some(v) => {
                    self.cur = v;
                    self.pos = 0;
                }
                None => return Ok(0),
            }
        }
        let n = out.len().min(self.cur.len() - self.pos);
        out[..n].copy_from_slice(&self.cur[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

fn archive_target(dest: &Path, top: &str, path: &Path) -> Result<Option<PathBuf>> {
    let mut parts = vec![];
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::Normal(s) => {
                let s = s.to_str().ok_or_else(|| anyhow!("Refusing a file name that is not valid text: {path:?}"))?;
                parts.push(ssh::safe_local_name(s)?.to_string());
            }
            _ => bail!("Refusing unsafe path from the server: {path:?}"),
        }
    }
    match parts.split_first() {
        Some((first, rest)) if first == top => Ok(Some(rest.iter().fold(dest.to_path_buf(), |p, s| p.join(s)))),
        _ => Ok(None),
    }
}

fn unpack_tree(reader: ChunkReader, dest: &Path, top: &str, done: &AtomicU64, files: &AtomicUsize) -> Result<()> {
    std::fs::create_dir_all(dest)?;
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(reader));
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        let Some(target) = archive_target(dest, top, &path)? else { continue };
        match entry.header().entry_type() {
            tar::EntryType::Directory => std::fs::create_dir_all(&target)?,
            tar::EntryType::Regular | tar::EntryType::Continuous => {
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let size = entry.size();
                entry.unpack(&target)?;
                done.fetch_add(size, Ordering::Relaxed);
                files.fetch_add(1, Ordering::Relaxed);
            }
            _ => {}
        }
    }
    Ok(())
}

pub async fn download_tree(h: &SshHandle, remote: &str, local: &Path, prog: &Progress) -> Result<()> {
    let trimmed = remote.trim_end_matches('/');
    let parent = ssh::parent_remote(trimmed);
    let top = trimmed.rsplit('/').next().unwrap_or(trimmed).to_string();
    ssh::safe_local_name(&top)?;
    let (parent_q, top_q) = (remote_shell_path(&parent), remote_shell_path(&top));
    let size_cmd = format!(
        "cd {parent_q} && S=$(find {top_q} -type f -printf '%s\\n' 2>/dev/null | awk '{{s+=$1}} END {{print s+0}}'); \
         if [ \"${{S:-0}}\" -gt 0 ]; then echo \"$S\"; else echo $(( $(du -sk -- {top_q} 2>/dev/null | cut -f1) * 1024 )); fi"
    );
    let estimate = match ssh::exec(h, &size_cmd, std::time::Duration::from_secs(60), None).await {
        Ok(r) => r.stdout.trim().parse::<u64>().unwrap_or(0),
        Err(_) => 0,
    };
    prog.total.fetch_add(estimate, Ordering::Relaxed);
    let mut ch = h.channel_open_session().await?;
    ch.exec(true, format!("cd {parent_q} && tar -cf - -- {top_q} | gzip -1")).await?;
    let _ = ch.eof().await;
    let (tx, rx) = tokio::sync::mpsc::channel(16);
    let (done, files) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicUsize::new(0)));
    let (dest, top2, done2, files2) = (local.to_path_buf(), top.clone(), done.clone(), files.clone());
    let unpacker = tokio::task::spawn_blocking(move || unpack_tree(ChunkReader { rx, cur: vec![], pos: 0 }, &dest, &top2, &done2, &files2));
    let (mut code, mut err) = (None, Vec::new());
    let mut seen = (0u64, 0usize);
    let mut cancelled = false;
    loop {
        if prog.cancel.load(Ordering::Relaxed) {
            cancelled = true;
            let _ = ch.close().await;
            break;
        }
        let Some(msg) = ch.wait().await else { break };
        match msg {
            ChannelMsg::Data { data } => {
                if tx.send(data.to_vec()).await.is_err() {
                    break;
                }
            }
            ChannelMsg::ExtendedData { data, .. } => err.extend_from_slice(&data),
            ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
            ChannelMsg::Close => break,
            _ => {}
        }
        let now = (done.load(Ordering::Relaxed), files.load(Ordering::Relaxed));
        prog.done.fetch_add(now.0 - seen.0, Ordering::Relaxed);
        prog.files.fetch_add(now.1 - seen.1, Ordering::Relaxed);
        seen = now;
    }
    drop(tx);
    let unpacked = unpacker.await.map_err(|e| anyhow!("{e}"))?;
    let now = (done.load(Ordering::Relaxed), files.load(Ordering::Relaxed));
    prog.done.fetch_add(now.0 - seen.0, Ordering::Relaxed);
    prog.files.fetch_add(now.1 - seen.1, Ordering::Relaxed);
    let _ = prog.total.try_update(Ordering::Relaxed, Ordering::Relaxed, |t| Some(t.saturating_sub(estimate) + now.0));
    if cancelled {
        bail!("Cancelled");
    }
    if code.is_some_and(|c| c != 0) {
        bail!("Packing on the server failed: {}", String::from_utf8_lossy(&err).trim());
    }
    unpacked
}

pub async fn upload_many(conn: &SftpConn, items: Vec<(PathBuf, String)>, prog: &Progress) -> Result<()> {
    use futures::StreamExt;
    let results: Vec<Result<()>> = futures::stream::iter(items).map(|(l, r)| async move { upload(conn, &l, &r, prog).await }).buffer_unordered(PARALLEL).collect().await;
    results.into_iter().collect()
}

pub async fn download_many(conn: &SftpConn, items: Vec<(String, PathBuf)>, prog: &Progress) -> Result<()> {
    use futures::StreamExt;
    let results: Vec<Result<()>> = futures::stream::iter(items).map(|(r, l)| async move { download(conn, &r, &l, prog).await }).buffer_unordered(PARALLEL).collect().await;
    results.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_paths() {
        assert_eq!(remote_shell_path("~"), "\"$HOME\"");
        assert_eq!(remote_shell_path("~/a b"), "\"$HOME\"/'a b'");
        assert_eq!(remote_shell_path("-x"), "'./-x'");
        assert_eq!(remote_shell_path("/srv/app"), "'/srv/app'");
    }

    #[test]
    fn archive_paths_stay_inside() {
        let dest = Path::new("dl");
        assert_eq!(archive_target(dest, "site", Path::new("site/a/b.txt")).unwrap(), Some(dest.join("a").join("b.txt")));
        assert_eq!(archive_target(dest, "site", Path::new("./site")).unwrap(), Some(dest.to_path_buf()));
        assert_eq!(archive_target(dest, "site", Path::new("other/x")).unwrap(), None);
        assert!(archive_target(dest, "site", Path::new("site/../../x")).is_err());
        assert!(archive_target(dest, "site", Path::new("/etc/passwd")).is_err());
    }

    #[test]
    fn packed_tree_unpacks_the_same() {
        let base = std::env::temp_dir().join(format!("burrow-tree-{}", uuid::Uuid::new_v4().simple()));
        let src = base.join("site");
        std::fs::create_dir_all(src.join("css")).unwrap();
        std::fs::write(src.join("index.html"), b"<h1>hi</h1>").unwrap();
        std::fs::write(src.join("css").join("a.css"), vec![b'x'; 300_000]).unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel(64);
        let root = src.clone();
        let packer = std::thread::spawn(move || pack_tree(&root, tx));
        let mut data = vec![];
        while let Some(p) = rx.blocking_recv() {
            if let Piece::Data(d) = p {
                data.extend(d);
            }
        }
        packer.join().unwrap().unwrap();
        let mut wrapped = vec![];
        {
            let mut b = tar::Builder::new(flate2::write::GzEncoder::new(&mut wrapped, flate2::Compression::fast()));
            let mut inner = tar::Archive::new(flate2::read::GzDecoder::new(&data[..]));
            for e in inner.entries().unwrap() {
                let mut e = e.unwrap();
                let mut h = e.header().clone();
                let p = Path::new("site").join(e.path().unwrap());
                let mut buf = vec![];
                e.read_to_end(&mut buf).unwrap();
                b.append_data(&mut h, p, &buf[..]).unwrap();
            }
            b.into_inner().unwrap().finish().unwrap();
        }
        let (tx2, rx2) = tokio::sync::mpsc::channel(4);
        tx2.blocking_send(wrapped).unwrap();
        drop(tx2);
        let out = base.join("out");
        let (done, files) = (AtomicU64::new(0), AtomicUsize::new(0));
        unpack_tree(ChunkReader { rx: rx2, cur: vec![], pos: 0 }, &out, "site", &done, &files).unwrap();
        assert_eq!(std::fs::read(out.join("index.html")).unwrap(), b"<h1>hi</h1>");
        assert_eq!(std::fs::read(out.join("css").join("a.css")).unwrap().len(), 300_000);
        assert_eq!(files.load(Ordering::Relaxed), 2);
        let _ = std::fs::remove_dir_all(&base);
    }
}
