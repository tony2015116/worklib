//! 文件系统小工具：长路径、哈希、云盘占位文件。
use std::fs::{self, File, Metadata};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// 供系统调用使用的路径。Windows 上加 \\?\ 前缀以支持超过 260 字符的路径。
#[cfg(windows)]
pub fn long(p: &Path) -> PathBuf {
    let s = p.to_string_lossy().replace('/', "\\");
    if s.starts_with(r"\\?\") {
        PathBuf::from(s)
    } else if let Some(r) = s.strip_prefix(r"\\") {
        PathBuf::from(format!(r"\\?\UNC\{r}"))
    } else if s.as_bytes().get(1) == Some(&b':') && s.as_bytes().get(2) == Some(&b'\\') {
        PathBuf::from(format!(r"\\?\{s}"))
    } else {
        PathBuf::from(s)
    }
}
#[cfg(not(windows))]
pub fn long(p: &Path) -> PathBuf {
    p.to_path_buf()
}

/// 供显示和存储使用的路径，不带 \\?\ 前缀。
pub fn plain(p: &Path) -> String {
    let s = p.to_string_lossy().to_string();
    if let Some(r) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{r}")
    } else if let Some(r) = s.strip_prefix(r"\\?\") {
        r.to_string()
    } else {
        s
    }
}

pub fn join_rel(root: &str, rel: &str) -> PathBuf {
    let mut p = PathBuf::from(root);
    for c in rel.split('/').filter(|c| !c.is_empty()) {
        p.push(c);
    }
    p
}

/// 比较路径用的键：Windows 不区分大小写。
pub fn key(p: &str) -> String {
    let s = p.replace('\\', "/");
    let s = s.trim_end_matches('/').to_string();
    if cfg!(windows) { s.to_lowercase() } else { s }
}

pub fn is_within(child: &str, parent: &str) -> bool {
    let (c, p) = (key(child), key(parent));
    c == p || c.starts_with(&format!("{p}/"))
}

pub fn mtime_ms(m: &Metadata) -> i64 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 云盘里只有占位、内容尚未下载的文件。读取它会触发下载。
#[cfg(windows)]
pub fn is_cloud_only(m: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    // OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS
    m.file_attributes() & (0x1000 | 0x40000 | 0x400000) != 0
}
#[cfg(not(windows))]
pub fn is_cloud_only(_: &Metadata) -> bool {
    false
}

const EDGE: u64 = 64 * 1024;

/// 快速指纹：大小 + 开头 64K + 结尾 64K。第二个返回值表示是否已覆盖全部内容。
pub fn quick_hash(p: &Path, size: u64) -> io::Result<(String, bool)> {
    let mut f = File::open(long(p))?;
    let mut h = blake3::Hasher::new();
    let mut buf = Vec::new();
    if size <= EDGE * 2 {
        f.read_to_end(&mut buf)?;
        h.update(&buf);
        return Ok((h.finalize().to_hex().to_string(), true));
    }
    h.update(&size.to_le_bytes());
    (&mut f).take(EDGE).read_to_end(&mut buf)?;
    f.seek(SeekFrom::End(-(EDGE as i64)))?;
    f.take(EDGE).read_to_end(&mut buf)?;
    h.update(&buf);
    Ok((format!("q{}", h.finalize().to_hex()), false))
}

pub fn full_hash(p: &Path) -> io::Result<String> {
    let mut f = File::open(long(p))?;
    let mut h = blake3::Hasher::new();
    io::copy(&mut f, &mut h)?;
    Ok(h.finalize().to_hex().to_string())
}

pub fn exists(p: &Path) -> bool {
    fs::symlink_metadata(long(p)).is_ok()
}

/// 先写临时文件再替换，避免写到一半留下坏文件。
pub fn write_atomic(p: &Path, data: &[u8]) -> io::Result<()> {
    let tmp = p.with_extension("tmp~");
    fs::write(long(&tmp), data)?;
    fs::rename(long(&tmp), long(p)).inspect_err(|_| {
        let _ = fs::remove_file(long(&tmp));
    })
}
