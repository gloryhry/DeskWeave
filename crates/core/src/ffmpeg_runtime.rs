use crate::{AppPaths, SyncService, sync::replace_file_atomically};
use anyhow::{Context, Result, bail, ensure};
use flate2::read::{DeflateDecoder, GzDecoder};
use std::{
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

pub const FFMPEG_RUNTIME_TAG: &str = "ffmpeg-8.1-lgpl";
pub const FFMPEG_REQUIRED_DLLS: [&str; 5] = [
    "avutil-60.dll",
    "swresample-6.dll",
    "swscale-9.dll",
    "avcodec-62.dll",
    "avformat-62.dll",
];

const PACK_MAGIC: &[u8; 8] = b"DWFFPK01";
const FFMPEG_ZIP_NAME: &str = "ffmpeg-n8.1-latest-win64-lgpl-shared-8.1.zip";
const FFMPEG_BASE_URL: &str = "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/";
const MAX_FFMPEG_ZIP_BYTES: u64 = 256 * 1024 * 1024;
const MAX_DLL_BYTES: u64 = 120 * 1024 * 1024;

pub fn ffmpeg_runtime_dir(paths: &AppPaths) -> PathBuf {
    paths.runtime_dir().join(FFMPEG_RUNTIME_TAG)
}

pub fn has_required_ffmpeg_dlls(dir: &Path) -> bool {
    FFMPEG_REQUIRED_DLLS
        .iter()
        .all(|name| dir.join(name).is_file())
}

/// Find an already installed FFmpeg runtime directory without unpacking or downloading.
pub fn find_existing_ffmpeg_runtime(paths: &AppPaths) -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
        && has_required_ffmpeg_dlls(dir)
    {
        return Some(dir.to_path_buf());
    }
    let runtime = ffmpeg_runtime_dir(paths);
    if has_required_ffmpeg_dlls(&runtime) {
        return Some(runtime);
    }
    if let Ok(cwd) = std::env::current_dir() {
        let dev = cwd.join(".tools").join("ffmpeg").join("bin");
        if has_required_ffmpeg_dlls(&dev) {
            return Some(dev);
        }
    }
    None
}

/// Resolve an available FFmpeg runtime directory, unpacking the embedded bundle when available.
pub fn resolve_ffmpeg_runtime(
    paths: &AppPaths,
    embedded_pack: Option<&[u8]>,
) -> Result<Option<PathBuf>> {
    if let Some(dir) = find_existing_ffmpeg_runtime(paths) {
        return Ok(Some(dir));
    }
    let Some(pack) = embedded_pack else {
        return Ok(None);
    };
    let target = ffmpeg_runtime_dir(paths);
    unpack_ffmpeg_pack(pack, &target)?;
    ensure!(
        has_required_ffmpeg_dlls(&target),
        "内置解码组件解包后缺少必要 DLL"
    );
    Ok(Some(target))
}

pub fn unpack_ffmpeg_pack(pack_gz: &[u8], destination: &Path) -> Result<()> {
    fs::create_dir_all(destination)?;
    let mut decoder = GzDecoder::new(pack_gz);
    let mut magic = [0u8; 8];
    decoder
        .read_exact(&mut magic)
        .context("内置解码组件包头损坏")?;
    ensure!(&magic == PACK_MAGIC, "内置解码组件格式不匹配");
    let count = read_u32_le(&mut decoder)?;
    ensure!((5..=16).contains(&count), "内置解码组件条目数异常");

    for _ in 0..count {
        let name_len = read_u32_le(&mut decoder)? as usize;
        ensure!(name_len > 0 && name_len <= 128, "组件文件名长度异常");
        let mut name_bytes = vec![0u8; name_len];
        decoder.read_exact(&mut name_bytes)?;
        let name = String::from_utf8(name_bytes).context("组件文件名不是 UTF-8")?;
        ensure!(
            allowed_runtime_file(&name),
            "拒绝解压未知或非法组件文件：{name}"
        );
        let expected_crc = read_u32_le(&mut decoder)?;
        let data_len = read_u64_le(&mut decoder)?;
        ensure!(
            data_len > 0 && data_len <= MAX_DLL_BYTES,
            "组件文件 {name} 体积异常"
        );

        let target = destination.join(&name);
        let pending = destination.join(format!("{name}.pending"));
        let write_res = (|| -> Result<()> {
            let mut out = fs::File::create(&pending)?;
            let mut hasher = crc32fast::Hasher::new();
            let mut remaining = data_len;
            let mut buf = [0u8; 64 * 1024];
            while remaining > 0 {
                let want = (remaining as usize).min(buf.len());
                decoder.read_exact(&mut buf[..want])?;
                hasher.update(&buf[..want]);
                out.write_all(&buf[..want])?;
                remaining -= want as u64;
            }
            ensure!(
                hasher.finalize() == expected_crc,
                "组件文件 {name} CRC32 校验失败"
            );
            out.sync_all()?;
            Ok(())
        })();
        if let Err(err) = write_res {
            let _ = fs::remove_file(&pending);
            return Err(err);
        }
        replace_file_atomically(&pending, &target)?;
    }
    Ok(())
}

/// Download, SHA-256 verify, and extract FFmpeg 8.1 LGPL runtime DLLs into `runtime/ffmpeg-8.1-lgpl`.
pub fn download_ffmpeg_runtime(
    paths: &AppPaths,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(u64, Option<u64>),
) -> Result<PathBuf> {
    let target = ffmpeg_runtime_dir(paths);
    if has_required_ffmpeg_dlls(&target) {
        return Ok(target);
    }
    paths.ensure()?;
    fs::create_dir_all(&target)?;

    let agent = SyncService::streaming_agent();
    let checksum_url = format!("{FFMPEG_BASE_URL}checksums.sha256");
    let mut sum_resp = agent
        .get(&checksum_url)
        .call()
        .context("无法连接 GitHub 获取 FFmpeg 校验清单")?;
    ensure!(
        sum_resp.status().is_success(),
        "获取校验清单失败：HTTP {}",
        sum_resp.status()
    );
    let mut sum_bytes = Vec::new();
    sum_resp
        .body_mut()
        .as_reader()
        .take(512 * 1024)
        .read_to_end(&mut sum_bytes)?;
    let sum_text = std::str::from_utf8(&sum_bytes).context("校验清单编码无效")?;
    let expected_sha256 = parse_sha256_manifest(sum_text, FFMPEG_ZIP_NAME)
        .context("校验清单中未找到 FFmpeg 8.1 LGPL 共享版哈希")?;

    let zip_url = format!("{FFMPEG_BASE_URL}{FFMPEG_ZIP_NAME}");
    let mut zip_resp = agent
        .get(&zip_url)
        .call()
        .context("下载 FFmpeg 8.1 解码组件失败")?;
    ensure!(
        zip_resp.status().is_success(),
        "下载解码组件失败：HTTP {}",
        zip_resp.status()
    );
    let total_bytes = zip_resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if let Some(total) = total_bytes {
        ensure!(total <= MAX_FFMPEG_ZIP_BYTES, "FFmpeg 压缩包超出大小限制");
    }

    let pending_zip = paths.runtime_dir().join("ffmpeg-download.zip.pending");
    let download_res = (|| -> Result<String> {
        let mut reader = zip_resp.body_mut().as_reader();
        let mut out = fs::File::create(&pending_zip)?;
        let mut sha = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut downloaded = 0u64;
        on_progress(0, total_bytes);
        loop {
            if cancel.load(Ordering::Relaxed) {
                bail!("已取消下载解码组件");
            }
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            downloaded = downloaded.saturating_add(n as u64);
            ensure!(
                downloaded <= MAX_FFMPEG_ZIP_BYTES,
                "FFmpeg 压缩包超过大小限制"
            );
            sha.update(&buf[..n]);
            out.write_all(&buf[..n])?;
            on_progress(downloaded, total_bytes);
        }
        out.sync_all()?;
        Ok(sha.finalize_hex())
    })();
    let actual_sha256 = match download_res {
        Ok(hash) => hash,
        Err(err) => {
            let _ = fs::remove_file(&pending_zip);
            return Err(err);
        }
    };
    if !actual_sha256.eq_ignore_ascii_case(&expected_sha256) {
        let _ = fs::remove_file(&pending_zip);
        bail!("FFmpeg 压缩包 SHA-256 校验不匹配");
    }

    let extract_res = extract_ffmpeg_dlls_from_zip(&pending_zip, &target);
    let _ = fs::remove_file(&pending_zip);
    extract_res?;
    ensure!(
        has_required_ffmpeg_dlls(&target),
        "下载的 FFmpeg 包缺少必需的 8.1 ABI 动态库"
    );
    Ok(target)
}

fn allowed_runtime_file(name: &str) -> bool {
    if name.contains('/') || name.contains('\\') || name.contains("..") {
        return false;
    }
    FFMPEG_REQUIRED_DLLS
        .iter()
        .any(|dll| dll.eq_ignore_ascii_case(name))
        || name.eq_ignore_ascii_case("LICENSE.txt")
}

fn parse_sha256_manifest(manifest: &str, filename: &str) -> Option<String> {
    for line in manifest.lines() {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        if name == filename && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn extract_ffmpeg_dlls_from_zip(zip_path: &Path, destination: &Path) -> Result<()> {
    let mut file = fs::File::open(zip_path)?;
    let len = file.metadata()?.len();
    ensure!(len >= 22, "ZIP 文件损坏");

    let tail_len = len.min(65536 + 22) as usize;
    file.seek(SeekFrom::End(-(tail_len as i64)))?;
    let mut tail = vec![0u8; tail_len];
    file.read_exact(&mut tail)?;
    let eocd_pos = (0..=tail.len() - 22)
        .rev()
        .find(|&i| &tail[i..i + 4] == b"PK\x05\x06")
        .context("无法定位 ZIP 中央目录结束标记")?;
    let cd_entries = u16::from_le_bytes([tail[eocd_pos + 10], tail[eocd_pos + 11]]) as usize;
    let cd_size = u32::from_le_bytes([
        tail[eocd_pos + 12],
        tail[eocd_pos + 13],
        tail[eocd_pos + 14],
        tail[eocd_pos + 15],
    ]) as usize;
    let cd_offset = u32::from_le_bytes([
        tail[eocd_pos + 16],
        tail[eocd_pos + 17],
        tail[eocd_pos + 18],
        tail[eocd_pos + 19],
    ]) as u64;
    ensure!(cd_size <= 16 * 1024 * 1024, "ZIP 中央目录异常");

    file.seek(SeekFrom::Start(cd_offset))?;
    let mut cd = vec![0u8; cd_size];
    file.read_exact(&mut cd)?;

    let mut pos = 0usize;
    for _ in 0..cd_entries {
        ensure!(
            pos + 46 <= cd.len() && &cd[pos..pos + 4] == b"PK\x01\x02",
            "ZIP 中央目录项损坏"
        );
        let method = u16::from_le_bytes([cd[pos + 10], cd[pos + 11]]);
        let expected_crc =
            u32::from_le_bytes([cd[pos + 16], cd[pos + 17], cd[pos + 18], cd[pos + 19]]);
        let comp_size =
            u32::from_le_bytes([cd[pos + 20], cd[pos + 21], cd[pos + 22], cd[pos + 23]]) as u64;
        let uncomp_size =
            u32::from_le_bytes([cd[pos + 24], cd[pos + 25], cd[pos + 26], cd[pos + 27]]) as u64;
        let name_len = u16::from_le_bytes([cd[pos + 28], cd[pos + 29]]) as usize;
        let extra_len = u16::from_le_bytes([cd[pos + 30], cd[pos + 31]]) as usize;
        let comment_len = u16::from_le_bytes([cd[pos + 32], cd[pos + 33]]) as usize;
        let local_offset =
            u32::from_le_bytes([cd[pos + 42], cd[pos + 43], cd[pos + 44], cd[pos + 45]]) as u64;
        ensure!(pos + 46 + name_len <= cd.len(), "ZIP 文件名越界");
        let entry_name = std::str::from_utf8(&cd[pos + 46..pos + 46 + name_len]).unwrap_or("");
        pos += 46 + name_len + extra_len + comment_len;

        let base = entry_name.rsplit('/').next().unwrap_or("");
        let want = FFMPEG_REQUIRED_DLLS
            .iter()
            .any(|dll| entry_name.ends_with(&format!("/bin/{dll}")) || entry_name == *dll)
            || (base.eq_ignore_ascii_case("LICENSE.txt") && entry_name.matches('/').count() <= 1);
        if !want {
            continue;
        }
        ensure!(uncomp_size <= MAX_DLL_BYTES, "解压文件 {base} 超出限制");

        file.seek(SeekFrom::Start(local_offset))?;
        let mut lfh = [0u8; 30];
        file.read_exact(&mut lfh)?;
        ensure!(&lfh[0..4] == b"PK\x03\x04", "ZIP 本地文件头损坏");
        let lfh_name_len = u16::from_le_bytes([lfh[26], lfh[27]]) as u64;
        let lfh_extra_len = u16::from_le_bytes([lfh[28], lfh[29]]) as u64;
        file.seek(SeekFrom::Start(
            local_offset + 30 + lfh_name_len + lfh_extra_len,
        ))?;

        let target = destination.join(base);
        let pending = destination.join(format!("{base}.pending"));
        let res = (|| -> Result<()> {
            let mut out = fs::File::create(&pending)?;
            let mut hasher = crc32fast::Hasher::new();
            let mut written = 0u64;
            let mut limited = (&mut file).take(comp_size);
            let mut buf = [0u8; 64 * 1024];
            match method {
                0 => loop {
                    let n = limited.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    written += n as u64;
                    ensure!(written <= MAX_DLL_BYTES, "解压文件超出限制");
                    hasher.update(&buf[..n]);
                    out.write_all(&buf[..n])?;
                },
                8 => {
                    let mut inflater = DeflateDecoder::new(limited);
                    loop {
                        let n = inflater.read(&mut buf)?;
                        if n == 0 {
                            break;
                        }
                        written += n as u64;
                        ensure!(written <= MAX_DLL_BYTES, "解压文件超出限制");
                        hasher.update(&buf[..n]);
                        out.write_all(&buf[..n])?;
                    }
                }
                _ => bail!("不支持的 ZIP 压缩算法：{method}"),
            }
            ensure!(written == uncomp_size, "解压大小不匹配：{base}");
            ensure!(
                hasher.finalize() == expected_crc,
                "ZIP CRC32 校验失败：{base}"
            );
            out.sync_all()?;
            Ok(())
        })();
        if let Err(err) = res {
            let _ = fs::remove_file(&pending);
            return Err(err);
        }
        replace_file_atomically(&pending, &target)?;
    }
    Ok(())
}

fn read_u32_le(reader: &mut impl Read) -> Result<u32> {
    let mut b = [0u8; 4];
    reader.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn read_u64_le(reader: &mut impl Read) -> Result<u64> {
    let mut b = [0u8; 8];
    reader.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}

/// Minimal FIPS 180-4 SHA-256 implementation for release checksum verification without extra crates.
struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    buffer_len: usize,
    total_len: u64,
}

impl Sha256 {
    fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buffer: [0; 64],
            buffer_len: 0,
            total_len: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.buffer_len > 0 {
            let take = (64 - self.buffer_len).min(data.len());
            self.buffer[self.buffer_len..self.buffer_len + take].copy_from_slice(&data[..take]);
            self.buffer_len += take;
            data = &data[take..];
            if self.buffer_len == 64 {
                let block = self.buffer;
                self.compress(&block);
                self.buffer_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buffer[..data.len()].copy_from_slice(data);
            self.buffer_len = data.len();
        }
    }

    fn finalize_hex(mut self) -> String {
        let bit_len = self.total_len.wrapping_mul(8);
        self.update(&[0x80]);
        if self.buffer_len > 56 {
            let zeros = [0u8; 64];
            let pad = 64 - self.buffer_len;
            self.update(&zeros[..pad]);
        }
        let zeros = [0u8; 56];
        let pad = 56 - self.buffer_len;
        if pad > 0 {
            self.update(&zeros[..pad]);
        }
        self.update(&bit_len.to_be_bytes());
        let mut out = String::with_capacity(64);
        for word in self.state {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "{word:08x}");
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        const K: [u32; 64] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
            0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
            0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
            0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
            0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
            0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
            0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
            0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
            0xc67178f2,
        ];
        let mut w = [0u32; 64];
        for (i, chunk) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (slot, delta) in self.state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(delta);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};

    #[test]
    fn sha256_matches_standard_vectors() {
        let mut s = Sha256::new();
        s.update(b"abc");
        assert_eq!(
            s.finalize_hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let manifest = format!(
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  {FFMPEG_ZIP_NAME}\n"
        );
        assert_eq!(
            parse_sha256_manifest(&manifest, FFMPEG_ZIP_NAME).as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
    }

    #[test]
    fn embedded_pack_unpacks_and_verifies_crc() {
        let mut raw = Vec::new();
        raw.extend_from_slice(PACK_MAGIC);
        raw.extend_from_slice(&(FFMPEG_REQUIRED_DLLS.len() as u32).to_le_bytes());
        for dll in FFMPEG_REQUIRED_DLLS {
            let payload = format!("stub-{dll}").into_bytes();
            raw.extend_from_slice(&(dll.len() as u32).to_le_bytes());
            raw.extend_from_slice(dll.as_bytes());
            raw.extend_from_slice(&crc32fast::hash(&payload).to_le_bytes());
            raw.extend_from_slice(&(payload.len() as u64).to_le_bytes());
            raw.extend_from_slice(&payload);
        }
        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        gz.write_all(&raw).unwrap();
        let compressed = gz.finish().unwrap();

        let root = std::env::temp_dir().join(format!(
            "deskweave-ffmpeg-pack-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let paths = AppPaths::at(&root);
        let resolved = resolve_ffmpeg_runtime(&paths, Some(&compressed))
            .unwrap()
            .unwrap();
        assert!(has_required_ffmpeg_dlls(&resolved));
        assert_eq!(
            fs::read(resolved.join("avcodec-62.dll")).unwrap(),
            b"stub-avcodec-62.dll"
        );
        fs::remove_dir_all(root).unwrap();
    }
}
