use crate::{
    AppPaths, HolidayDay, Store, VideoPreset, VideoQualityMode, config::atomic_write,
    trusted_apple_aerial_url, video_preset_cache_path, video_thumbnail_cache_path,
};
use anyhow::{Context, Result, bail, ensure};
use chrono::{Datelike, Local, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

const MAX_JSON_BYTES: u64 = 1024 * 1024;
const MAX_IMAGE_BYTES: u64 = 40 * 1024 * 1024;
const MAX_THUMBNAIL_BYTES: u64 = 2 * 1024 * 1024;
const MAX_VIDEO_THUMBNAIL_BYTES: u64 = 4 * 1024 * 1024;
const MAX_VIDEO_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAX_CACHE_BYTES: u64 = 256 * 1024 * 1024;

// Apple's official root certificates, also published in its macOS trust-store sources:
// https://github.com/apple-oss-distributions/security_certificates/tree/main/certificates/roots
// SHA-256: B0B1730ECBC7FF4505142C49F1295E6EDA6BCAED7E2C68C5BE91B5A11001F024
const APPLE_ROOT_CA_G1_DER: &[u8] = include_bytes!("../assets/AppleIncRootCertificate.cer");
// SHA-256: C2B9B042DD57830E7D117DAC55AC8AE19407D38E41D88F3215BC3A890444A050
const APPLE_ROOT_CA_G2_DER: &[u8] = include_bytes!("../assets/AppleRootCA-G2.cer");
// SHA-256: 63343ABFB89A6A03EBB57E9B3F5FA7BE7C4F5C756F3017B3A8C488C3653E9179
const APPLE_ROOT_CA_G3_DER: &[u8] = include_bytes!("../assets/AppleRootCA-G3.cer");

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VideoCacheSummary {
    pub file_count: usize,
    pub total_bytes: u64,
    pub unused_count: usize,
    pub unused_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BingImage {
    pub date: NaiveDate,
    pub title: String,
    pub copyright: String,
    pub copyright_link: String,
    pub url: String,
    pub url_base: String,
    pub cached_path: Option<PathBuf>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SyncReport {
    pub year: i32,
    /// updated / unchanged / cached / not_published / error.
    pub status: String,
    pub message: String,
    pub count: usize,
}

#[derive(Clone, Debug, Deserialize)]
pub struct HolidayDataset {
    pub year: i32,
    pub papers: Vec<String>,
    pub days: Vec<HolidaySourceDay>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct HolidaySourceDay {
    pub date: NaiveDate,
    pub name: String,
    #[serde(rename = "isOffDay")]
    pub is_off_day: bool,
}

impl HolidayDataset {
    pub fn parse(json: &str, expected_year: i32) -> Result<Self> {
        let dataset: Self = serde_json::from_str(json).context("节假日数据格式无效")?;
        ensure!(dataset.year == expected_year, "下载数据的公告年份不匹配");
        ensure!(
            dataset.papers.len() <= 100 && dataset.days.len() <= 400,
            "节假日数据条目数量异常"
        );
        if dataset.papers.is_empty() && dataset.days.is_empty() {
            return Ok(dataset);
        }
        ensure!(
            !dataset.papers.is_empty() && !dataset.days.is_empty(),
            "节假日公告或日期列表缺失"
        );
        ensure!(
            dataset.papers.iter().all(|paper| official_paper(paper)),
            "缺少可核验的国务院官方公告链接"
        );
        let mut dates = HashSet::new();
        for day in &dataset.days {
            ensure!(
                (expected_year - 1..=expected_year + 1).contains(&day.date.year()),
                "节假日日期超出公告合理范围"
            );
            ensure!(
                !day.name.trim().is_empty() && day.name.chars().count() <= 100,
                "节假日名称无效"
            );
            ensure!(dates.insert(day.date), "节假日数据存在重复日期");
        }
        Ok(dataset)
    }

    pub fn is_published(&self) -> bool {
        !self.papers.is_empty() && !self.days.is_empty()
    }

    pub fn holidays(&self) -> Vec<HolidayDay> {
        self.days
            .iter()
            .map(|day| HolidayDay {
                date: day.date,
                name: day.name.clone(),
                is_off_day: day.is_off_day,
                source_year: self.year,
            })
            .collect()
    }
}

/// Bounded blocking jobs. Invoke on a worker, never the native window message loop.
pub struct SyncService {
    agent: ureq::Agent,
    apple_agent: ureq::Agent,
}

impl SyncService {
    pub fn new() -> Result<Self> {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .provider(ureq::tls::TlsProvider::NativeTls)
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            )
            .build()
            .new_agent();
        Ok(Self {
            agent,
            apple_agent: Self::apple_aerial_agent(false),
        })
    }

    pub(crate) fn streaming_agent() -> ureq::Agent {
        ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            // Body timeout is the entire transfer budget, not an idle timeout.
            .timeout_per_read(Some(Duration::from_secs(60)))
            .timeout_recv_body(Some(Duration::from_secs(3600)))
            .http_status_as_error(false)
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .provider(ureq::tls::TlsProvider::NativeTls)
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            )
            .build()
            .new_agent()
    }

    fn apple_root_certs() -> ureq::tls::RootCerts {
        ureq::tls::RootCerts::new_with_certs(&[
            ureq::tls::Certificate::from_der(APPLE_ROOT_CA_G1_DER),
            ureq::tls::Certificate::from_der(APPLE_ROOT_CA_G2_DER),
            ureq::tls::Certificate::from_der(APPLE_ROOT_CA_G3_DER),
        ])
    }

    fn apple_aerial_agent(streaming: bool) -> ureq::Agent {
        // sylvan.apple.com uses Apple's private PKI, absent from many Windows root stores.
        // These roots are scoped to Aerials requests; hostname/chain/date checks remain on.
        let mut config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .provider(ureq::tls::TlsProvider::NativeTls)
                    .root_certs(Self::apple_root_certs())
                    .build(),
            );
        config = if streaming {
            config
                .timeout_connect(Some(Duration::from_secs(20)))
                .timeout_recv_response(Some(Duration::from_secs(30)))
                .timeout_per_read(Some(Duration::from_secs(60)))
                .timeout_recv_body(Some(Duration::from_secs(3600)))
        } else {
            config.timeout_global(Some(Duration::from_secs(30)))
        };
        config.build().new_agent()
    }

    fn get_apple_aerial(
        primary: &ureq::Agent,
        fallback: impl FnOnce() -> ureq::Agent,
        url: &str,
    ) -> Result<ureq::http::Response<ureq::Body>> {
        ensure!(trusted_apple_aerial_url(url), "动态壁纸地址不受信任");
        match primary.get(url).call() {
            // A future public-CA chain or a Windows-trusted corporate proxy still must
            // pass the platform's normal verification. Never retry HTTP or I/O errors.
            Err(ureq::Error::NativeTls(_) | ureq::Error::Tls(_)) => {
                Ok(fallback().get(url).call()?)
            }
            result => Ok(result?),
        }
    }

    pub fn sync_current_holidays(&self, store: &mut Store, force: bool) -> Result<Vec<SyncReport>> {
        let year = Local::now().year();
        let mut reports = Vec::new();
        for year in [year, year + 1] {
            match self.sync_holidays(store, year, force) {
                Ok(report) => reports.push(report),
                Err(error) => reports.push(SyncReport {
                    year,
                    status: "error".into(),
                    message: error.to_string(),
                    count: 0,
                }),
            }
        }
        Ok(reports)
    }

    pub fn sync_holidays(&self, store: &mut Store, year: i32, force: bool) -> Result<SyncReport> {
        ensure!((2007..=2200).contains(&year), "节假日同步年份超出范围");
        let previous = store.sync_status(year)?;
        if !force
            && let Some(previous) = &previous
            && let Some(checked) = previous
                .last_checked
                .as_deref()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        {
            let age = Utc::now().signed_duration_since(checked);
            let interval = if previous.status == "error" {
                chrono::Duration::hours(6)
            } else {
                chrono::Duration::days(7)
            };
            if age < interval && age >= chrono::Duration::zero() {
                return Ok(SyncReport {
                    year,
                    status: "cached".into(),
                    message: if previous.last_success.is_some() {
                        "使用本地节假日缓存".into()
                    } else {
                        "等待公告或下次同步，可手动重试".into()
                    },
                    count: 0,
                });
            }
        }
        // Both URLs distribute the same upstream repository; do not silently mix independent calendars.
        let endpoints = [
            format!("https://cdn.jsdelivr.net/gh/NateScarlet/holiday-cn@master/{year}.json"),
            format!("https://raw.githubusercontent.com/NateScarlet/holiday-cn/master/{year}.json"),
        ];
        let mut failures = Vec::new();
        let mut not_found = 0;
        for url in endpoints {
            let result = (|| -> Result<Option<SyncReport>> {
                let mut request = self.agent.get(&url).header(
                    "User-Agent",
                    concat!(
                        "DeskWeave/",
                        env!("CARGO_PKG_VERSION"),
                        " (+Windows desktop calendar)"
                    ),
                );
                if let Some(previous) = &previous
                    && previous.source_url == url
                    && let Some(etag) = &previous.etag
                {
                    request = request.header("If-None-Match", etag);
                }
                let mut response = request.call()?;
                if response.status().as_u16() == 404 {
                    not_found += 1;
                    return Ok(None);
                }
                if response.status().as_u16() == 304 {
                    ensure!(
                        previous.as_ref().is_some_and(|p| p.last_success.is_some()),
                        "服务器返回无缓存的 304 响应"
                    );
                    store.mark_sync(year, "ready", None)?;
                    return Ok(Some(SyncReport {
                        year,
                        status: "unchanged".into(),
                        message: "官方公告镜像未变化".into(),
                        count: 0,
                    }));
                }
                ensure!(response.status().is_success(), "HTTP {}", response.status());
                let etag = response
                    .headers()
                    .get("etag")
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned);
                let bytes = read_bounded(response.body_mut().as_reader(), MAX_JSON_BYTES)?;
                let text = std::str::from_utf8(&bytes).context("节假日数据不是 UTF-8")?;
                let dataset = HolidayDataset::parse(text, year)?;
                if !dataset.is_published() {
                    not_found += 1;
                    return Ok(None);
                }
                let days = dataset.holidays();
                store.replace_holidays(
                    year,
                    &dataset.papers,
                    &days,
                    &url,
                    etag.as_deref(),
                    &stable_hash(&bytes),
                )?;
                Ok(Some(SyncReport {
                    year,
                    status: "updated".into(),
                    message: format!("已同步 {year} 年安排，可在设置中核验国务院公告"),
                    count: days.len(),
                }))
            })();
            match result {
                Ok(Some(report)) => return Ok(report),
                Ok(None) => {}
                Err(error) => failures.push(format!("{url}: {error:#}")),
            }
        }
        if not_found > 0 && failures.is_empty() {
            store.mark_sync(year, "not_published", None)?;
            return Ok(SyncReport {
                year,
                status: "not_published".into(),
                message: "该年份节假日安排尚未公布或镜像尚未收录，保留现有缓存".into(),
                count: 0,
            });
        }
        let error = failures.join("；");
        store.mark_sync(year, "error", Some(&error))?;
        bail!("节假日同步失败，已保留本地缓存：{error}")
    }

    pub fn bing_history(&self, paths: &AppPaths, market: &str) -> Result<Vec<BingImage>> {
        self.refresh_bing_history(paths, market, false)
    }

    pub fn refresh_bing_history(
        &self,
        paths: &AppPaths,
        market: &str,
        force: bool,
    ) -> Result<Vec<BingImage>> {
        ensure!(valid_market(market), "Bing 地区码无效");
        paths.ensure()?;
        let metadata = paths
            .wallpapers
            .join("bing")
            .join(format!("history-{market}.json"));
        let cached = read_history(&metadata, paths);
        if !force
            && fs::metadata(&metadata)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age < Duration::from_secs(6 * 3600))
            && let Ok(history) = &cached
            && !history.is_empty()
        {
            return Ok(history.clone());
        }
        let result = (|| -> Result<Vec<BingImage>> {
            let url = format!(
                "https://www.bing.com/HPImageArchive.aspx?format=js&idx=0&n=7&mkt={market}"
            );
            let mut response = self.agent.get(&url).call()?;
            ensure!(
                response.status().is_success(),
                "Bing HTTP {}",
                response.status()
            );
            let body = read_bounded(response.body_mut().as_reader(), MAX_JSON_BYTES)?;
            let data: BingResponse =
                serde_json::from_slice(&body).context("Bing 壁纸响应格式无效")?;
            let mut history = Vec::new();
            for entry in data.images.into_iter().take(7) {
                // wp=false indicates that Bing does not offer this image as a wallpaper.
                if entry.wp == Some(false) {
                    continue;
                }
                let date = NaiveDate::parse_from_str(&entry.startdate, "%Y%m%d")?;
                let url = bing_url(&entry.url)?;
                let url_base = bing_url(&entry.urlbase)?;
                let copyright_link = if entry.copyrightlink.is_empty() {
                    String::new()
                } else {
                    bing_url(&entry.copyrightlink)?
                };
                let mut image = BingImage {
                    date,
                    title: entry.title,
                    copyright: entry.copyright,
                    copyright_link,
                    url,
                    url_base,
                    cached_path: None,
                };
                let path = bing_cache_path(paths, &image);
                if path.exists() {
                    image.cached_path = Some(path);
                }
                history.push(image);
            }
            ensure!(!history.is_empty(), "Bing 暂未返回可用壁纸");
            atomic_write(&metadata, &serde_json::to_vec_pretty(&history)?)?;
            Ok(history)
        })();
        match result {
            Ok(history) => Ok(history),
            Err(error) => match cached {
                Ok(history) if !history.is_empty() => Ok(history),
                _ => Err(error),
            },
        }
    }

    pub fn download_bing(&self, paths: &AppPaths, image: &BingImage) -> Result<PathBuf> {
        paths.ensure()?;
        let path = bing_cache_path(paths, image);
        if path.exists() && validate_image_file(&path).is_ok() {
            return Ok(path);
        }
        let uhd = format!("{}_UHD.jpg", image.url_base);
        let mut last_error = None;
        for url in [&uhd, &image.url] {
            let result = (|| -> Result<()> {
                ensure!(trusted_bing_url(url), "Bing 图片地址不受信任");
                let mut response = self.agent.get(url).call()?;
                ensure!(
                    response.status().is_success(),
                    "壁纸 HTTP {}",
                    response.status()
                );
                let bytes = read_bounded(response.body_mut().as_reader(), MAX_IMAGE_BYTES)?;
                validate_image_bytes(&bytes)?;
                atomic_write(&path, &bytes)?;
                Ok(())
            })();
            match result {
                Ok(()) => {
                    self.prune_bing_cache(paths, &path)?;
                    return Ok(path);
                }
                Err(error) => last_error = Some(error),
            }
        }
        Err(last_error.unwrap_or_else(|| anyhow::anyhow!("Bing 下载失败")))
    }

    pub fn download_bing_thumbnail(&self, paths: &AppPaths, image: &BingImage) -> Result<PathBuf> {
        paths.ensure()?;
        let path = bing_thumbnail_cache_path(paths, image.date);
        let cached = (|| -> Result<()> {
            let bytes = read_bounded(fs::File::open(&path)?, MAX_THUMBNAIL_BYTES)?;
            validate_image_bytes(&bytes)?;
            Ok(())
        })();
        if cached.is_ok() {
            self.prune_bing_thumbnail_cache(paths, &path)?;
            return Ok(path);
        }
        let mut last_error = None;
        for size in ["400x240", "320x240"] {
            let url = format!("{}_{size}.jpg", image.url_base);
            let result = (|| -> Result<()> {
                ensure!(trusted_bing_url(&url), "Bing 缩略图地址不受信任");
                let mut response = self.agent.get(&url).call()?;
                ensure!(
                    response.status().is_success(),
                    "缩略图 HTTP {}",
                    response.status()
                );
                let bytes = read_bounded(response.body_mut().as_reader(), MAX_THUMBNAIL_BYTES)?;
                validate_image_bytes(&bytes)?;
                atomic_write(&path, &bytes)?;
                Ok(())
            })();
            match result {
                Ok(()) => {
                    self.prune_bing_thumbnail_cache(paths, &path)?;
                    return Ok(path);
                }
                Err(error) => last_error = Some(error),
            }
        }
        Err(last_error.unwrap_or_else(|| anyhow::anyhow!("Bing 缩略图下载失败")))
    }

    /// Import a validated copy. User-owned source images are never moved or modified.
    pub fn import_local(paths: &AppPaths, source: &Path) -> Result<PathBuf> {
        ensure!(source.is_file(), "所选图片不存在");
        ensure!(
            fs::metadata(source)?.len() <= MAX_IMAGE_BYTES,
            "图片文件超过 40 MB"
        );
        let bytes = fs::read(source)?;
        let format = validate_image_bytes(&bytes)?;
        let extension = match format {
            image::ImageFormat::Jpeg => "jpg",
            image::ImageFormat::Png => "png",
            image::ImageFormat::Bmp => "bmp",
            image::ImageFormat::WebP => "webp",
            _ => bail!("不支持的图片格式"),
        };
        paths.ensure()?;
        let path =
            paths
                .wallpapers
                .join("local")
                .join(format!("{}.{}", stable_hash(&bytes), extension));
        if !path.exists() {
            atomic_write(&path, &bytes)?;
        }
        Ok(path)
    }

    pub fn download_video_thumbnail(
        &self,
        paths: &AppPaths,
        preset: &VideoPreset,
    ) -> Result<PathBuf> {
        paths.ensure()?;
        let path = video_thumbnail_cache_path(paths, preset);
        if path.is_file() {
            let valid = (|| -> Result<()> {
                let bytes = read_bounded(fs::File::open(&path)?, MAX_VIDEO_THUMBNAIL_BYTES)?;
                validate_image_bytes(&bytes)?;
                Ok(())
            })();
            if valid.is_ok() {
                return Ok(path);
            }
            let _ = fs::remove_file(&path);
        }
        ensure!(
            trusted_apple_aerial_url(&preset.thumbnail_url),
            "动态壁纸预览图地址不受信任"
        );
        let mut response = Self::get_apple_aerial(
            &self.apple_agent,
            || self.agent.clone(),
            &preset.thumbnail_url,
        )?;
        ensure!(
            response.status().is_success(),
            "预览图 HTTP {}",
            response.status()
        );
        let bytes = read_bounded(response.body_mut().as_reader(), MAX_VIDEO_THUMBNAIL_BYTES)?;
        validate_image_bytes(&bytes)?;
        atomic_write(&path, &bytes)?;
        Ok(path)
    }

    /// Stream an Apple Aerials .mov preset directly to disk without buffering it in RAM.
    pub fn download_video_preset(
        paths: &AppPaths,
        preset: &VideoPreset,
        cancel: &AtomicBool,
        mut on_progress: impl FnMut(u64, Option<u64>),
    ) -> Result<PathBuf> {
        paths.ensure()?;
        let destination = video_preset_cache_path(paths, preset);
        if destination.is_file() && validate_video_file(&destination).is_ok() {
            let len = fs::metadata(&destination)?.len();
            on_progress(len, Some(len));
            return Ok(destination);
        }
        ensure!(
            trusted_apple_aerial_url(&preset.video_url),
            "动态壁纸视频地址不受信任"
        );
        let agent = Self::apple_aerial_agent(true);
        let mut response =
            Self::get_apple_aerial(&agent, Self::streaming_agent, &preset.video_url)?;
        ensure!(
            response.status().is_success(),
            "视频下载 HTTP {}",
            response.status()
        );
        let total_bytes = response
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok());
        if let Some(total) = total_bytes {
            ensure!(
                total > 0 && total <= MAX_VIDEO_BYTES,
                "视频文件大小超出限制"
            );
        }
        let pending = destination.with_extension("mov.pending");
        let stream_result = (|| -> Result<()> {
            let mut reader = response.body_mut().as_reader();
            let mut output = fs::File::create(&pending)?;
            let mut buffer = vec![0u8; 64 * 1024];
            let mut downloaded = 0u64;
            let mut header = Vec::with_capacity(64);
            on_progress(0, total_bytes);
            loop {
                if cancel.load(Ordering::Relaxed) {
                    bail!("已取消下载");
                }
                let read = reader.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                if header.len() < 64 {
                    let take = (64 - header.len()).min(read);
                    header.extend_from_slice(&buffer[..take]);
                }
                downloaded = downloaded.saturating_add(read as u64);
                ensure!(downloaded <= MAX_VIDEO_BYTES, "下载视频超过 4 GB 限制");
                output.write_all(&buffer[..read])?;
                on_progress(downloaded, total_bytes);
            }
            ensure!(downloaded >= 1024, "下载的视频文件不完整");
            if let Some(total) = total_bytes {
                ensure!(downloaded == total, "下载中断，文件大小与预期不符");
            }
            validate_video_header(&header, "mov")?;
            output.sync_all()?;
            Ok(())
        })();
        if let Err(error) = stream_result {
            let _ = fs::remove_file(&pending);
            return Err(error);
        }
        replace_file_atomically(&pending, &destination)?;
        Ok(destination)
    }

    /// Stream-copy a user-selected local video into wallpapers/videos/local without moving the source.
    pub fn import_local_video(
        paths: &AppPaths,
        source: &Path,
        cancel: &AtomicBool,
        mut on_progress: impl FnMut(u64, Option<u64>),
    ) -> Result<PathBuf> {
        ensure!(source.is_file(), "所选视频文件不存在");
        let ext = source
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .filter(|e| is_supported_video_extension(e))
            .context("只支持 MP4、MOV、MKV、WebM、M4V 和 AVI 视频格式")?;
        let total = fs::metadata(source)?.len();
        ensure!(total > 0, "视频文件为空");
        ensure!(total <= MAX_VIDEO_BYTES, "视频文件超过 4 GB 限制");
        paths.ensure()?;

        let mut input = fs::File::open(source)?;
        let temp_name = format!(
            "import-{}-{}.pending",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        );
        let pending = paths.video_local_dir().join(temp_name);
        let copy_result = (|| -> Result<String> {
            let mut output = fs::File::create(&pending)?;
            let mut buffer = vec![0u8; 256 * 1024];
            let mut copied = 0u64;
            let mut hash = 0xcbf29ce484222325_u64;
            let mut header = Vec::with_capacity(64);
            on_progress(0, Some(total));
            loop {
                if cancel.load(Ordering::Relaxed) {
                    bail!("已取消导入本地视频");
                }
                let read = input.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                if header.len() < 64 {
                    let take = (64 - header.len()).min(read);
                    header.extend_from_slice(&buffer[..take]);
                }
                for byte in &buffer[..read] {
                    hash ^= u64::from(*byte);
                    hash = hash.wrapping_mul(0x100000001b3);
                }
                copied = copied.saturating_add(read as u64);
                ensure!(copied <= MAX_VIDEO_BYTES, "视频文件超过 4 GB 限制");
                output.write_all(&buffer[..read])?;
                on_progress(copied, Some(total));
            }
            ensure!(copied > 0, "视频文件为空");
            validate_video_header(&header, &ext)?;
            output.sync_all()?;
            Ok(format!("{hash:016x}"))
        })();
        let hash = match copy_result {
            Ok(hash) => hash,
            Err(error) => {
                let _ = fs::remove_file(&pending);
                return Err(error);
            }
        };
        let destination = paths.video_local_dir().join(format!("{hash}.{ext}"));
        if destination.is_file() {
            let _ = fs::remove_file(&pending);
            return Ok(destination);
        }
        replace_file_atomically(&pending, &destination)?;
        Ok(destination)
    }

    pub fn video_cache_summary(
        paths: &AppPaths,
        active_path: Option<&Path>,
        quality: VideoQualityMode,
    ) -> VideoCacheSummary {
        let mut summary = VideoCacheSummary::default();
        for dir in [paths.video_presets_dir(), paths.video_local_dir()] {
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.filter_map(|e| e.ok()) {
                let path = entry.path();
                if !is_cached_video_file(&path) {
                    continue;
                }
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                let len = meta.len();
                summary.file_count += 1;
                summary.total_bytes = summary.total_bytes.saturating_add(len);
                if !same_path_opt(active_path, &path) {
                    summary.unused_count += 1;
                    summary.unused_bytes = summary.unused_bytes.saturating_add(len);
                }
            }
        }
        let active_optimized =
            active_path.and_then(|path| video_optimized_cache_path(paths, path, quality));
        if let Ok(entries) = fs::read_dir(paths.video_optimized_dir()) {
            for entry in entries.filter_map(|entry| entry.ok()) {
                let path = entry.path();
                if !is_optimized_video_file(&path) {
                    continue;
                }
                if let Ok(meta) = entry.metadata()
                    && meta.is_file()
                {
                    summary.total_bytes = summary.total_bytes.saturating_add(meta.len());
                    if !protected_optimized_path(active_path, active_optimized.as_deref(), &path) {
                        summary.unused_count += 1;
                        summary.unused_bytes = summary.unused_bytes.saturating_add(meta.len());
                    }
                }
            }
        }
        summary
    }

    pub fn delete_cached_video(
        paths: &AppPaths,
        target: &Path,
        active_path: Option<&Path>,
        quality: VideoQualityMode,
    ) -> Result<u64> {
        ensure!(
            !same_path_opt(active_path, target),
            "当前正在播放该动态视频，请先切换其他壁纸后再删除"
        );
        ensure!(
            target.starts_with(paths.video_presets_dir())
                || target.starts_with(paths.video_local_dir()),
            "拒绝删除视频缓存目录之外的文件"
        );
        if !target.is_file() {
            return Ok(0);
        }
        let optimized = all_video_optimized_cache_paths(paths, target);
        let active_optimized =
            active_path.and_then(|path| video_optimized_cache_path(paths, path, quality));
        let mut len = fs::metadata(target)?.len();
        fs::remove_file(target).context("删除视频缓存失败")?;
        for proxy in &optimized {
            for path in [proxy, &proxy.with_extension("mp4.pending")] {
                if !protected_optimized_path(active_path, active_optimized.as_deref(), path) {
                    match fs::metadata(path) {
                        Ok(meta) => {
                            fs::remove_file(path).context("删除节能视频缓存失败")?;
                            len = len.saturating_add(meta.len());
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => return Err(error.into()),
                    }
                }
            }
        }
        Ok(len)
    }

    pub fn prune_unused_videos(
        paths: &AppPaths,
        active_path: Option<&Path>,
        quality: VideoQualityMode,
    ) -> Result<(usize, u64)> {
        let mut removed_count = 0usize;
        let mut removed_bytes = 0u64;
        let active_optimized =
            active_path.and_then(|path| video_optimized_cache_path(paths, path, quality));
        for dir in [
            paths.video_presets_dir(),
            paths.video_local_dir(),
            paths.video_optimized_dir(),
        ] {
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.filter_map(|e| e.ok()) {
                let path = entry.path();
                if !is_cached_video_file(&path)
                    && path.extension().and_then(|e| e.to_str()) != Some("pending")
                {
                    continue;
                }
                if protected_optimized_path(active_path, active_optimized.as_deref(), &path) {
                    continue;
                }
                if let Ok(meta) = entry.metadata()
                    && meta.is_file()
                    && fs::remove_file(&path).is_ok()
                {
                    removed_count += 1;
                    removed_bytes = removed_bytes.saturating_add(meta.len());
                }
            }
        }
        Ok((removed_count, removed_bytes))
    }

    fn prune_bing_cache(&self, paths: &AppPaths, current: &Path) -> Result<()> {
        let directory = paths.wallpapers.join("bing");
        let mut files = fs::read_dir(&directory)?
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| {
                let path = entry.path();
                if path.extension().is_none_or(|ext| ext != "jpg") {
                    return None;
                }
                let metadata = entry.metadata().ok()?;
                if !metadata.is_file() {
                    return None;
                }
                Some((path, metadata.len(), metadata.modified().ok()))
            })
            .collect::<Vec<_>>();
        files.sort_by_key(|entry| std::cmp::Reverse(entry.2));
        let mut retained = 0;
        let mut total = 0;
        for (path, size, _) in files {
            if path == current || (retained < 7 && total + size <= MAX_CACHE_BYTES) {
                retained += 1;
                total += size;
            } else {
                let _ = fs::remove_file(path);
            }
        }
        Ok(())
    }

    fn prune_bing_thumbnail_cache(&self, paths: &AppPaths, current: &Path) -> Result<()> {
        let directory = paths.wallpapers.join("bing").join("thumbs");
        let mut files = fs::read_dir(&directory)?
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| {
                let path = entry.path();
                if path == current || path.extension().is_none_or(|ext| ext != "jpg") {
                    return None;
                }
                let metadata = entry.metadata().ok()?;
                metadata.is_file().then(|| (path, metadata.modified().ok()))
            })
            .collect::<Vec<_>>();
        files.sort_by_key(|entry| std::cmp::Reverse(entry.1));
        // Reserve one slot for the thumbnail returned to the caller, including on a cache hit.
        for (path, _) in files.into_iter().skip(13) {
            let _ = fs::remove_file(path);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct BingResponse {
    images: Vec<BingSourceImage>,
}
#[derive(Deserialize)]
struct BingSourceImage {
    startdate: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    copyright: String,
    #[serde(default)]
    copyrightlink: String,
    url: String,
    urlbase: String,
    wp: Option<bool>,
}

fn read_history(path: &Path, paths: &AppPaths) -> Result<Vec<BingImage>> {
    let mut history: Vec<BingImage> = serde_json::from_slice(&fs::read(path)?)?;
    history.truncate(7);
    for image in &mut history {
        ensure!(
            trusted_bing_url(&image.url) && trusted_bing_url(&image.url_base),
            "缓存中 Bing 地址无效"
        );
        // Reconstruct paths; never trust a deserialized filesystem path from cached metadata.
        let path = bing_cache_path(paths, image);
        image.cached_path = path.is_file().then_some(path);
    }
    Ok(history)
}

fn read_bounded(mut reader: impl Read, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.by_ref().take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "下载内容超过大小限制");
    Ok(bytes)
}

fn validate_image_bytes(bytes: &[u8]) -> Result<image::ImageFormat> {
    let reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let format = reader.format().context("无法识别图片格式")?;
    ensure!(
        matches!(
            format,
            image::ImageFormat::Jpeg
                | image::ImageFormat::Png
                | image::ImageFormat::Bmp
                | image::ImageFormat::WebP
        ),
        "只支持 JPG、PNG、BMP 和 WebP"
    );
    let (width, height) = reader.into_dimensions().context("图片文件损坏")?;
    ensure!(
        width > 0
            && height > 0
            && width <= 32768
            && height <= 32768
            && u64::from(width) * u64::from(height) <= 100_000_000,
        "图片尺寸超出支持范围"
    );
    // Dimension parsing is cheap; do one bounded decode before accepting the asset.
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().context("图片解码失败")?;
    Ok(format)
}

fn validate_image_file(path: &Path) -> Result<()> {
    ensure!(fs::metadata(path)?.len() <= MAX_IMAGE_BYTES, "图片过大");
    validate_image_bytes(&fs::read(path)?)?;
    Ok(())
}

pub fn is_supported_video_extension(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mp4" | "mov" | "mkv" | "webm" | "m4v" | "avi"
    )
}

fn is_cached_video_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(is_supported_video_extension)
}

/// Versioned playback cache key: retain originals and invalidate stale proxy encodings.
pub fn video_optimized_cache_path(
    paths: &AppPaths,
    source: &Path,
    quality: VideoQualityMode,
) -> Option<PathBuf> {
    video_optimized_cache_path_with_version(paths, source, quality, b"\0v2")
}

/// Reconstruct the original v1 proxy key for a known source, before removing that source.
///
/// This path is for targeted cleanup only, after the player has safely switched away from
/// the legacy proxy. It must not be used as a fallback playback cache hit.
pub fn legacy_video_optimized_cache_path(
    paths: &AppPaths,
    source: &Path,
    quality: VideoQualityMode,
) -> Option<PathBuf> {
    video_optimized_cache_path_with_version(paths, source, quality, b"")
}

fn video_optimized_cache_path_with_version(
    paths: &AppPaths,
    source: &Path,
    quality: VideoQualityMode,
    version: &[u8],
) -> Option<PathBuf> {
    let suffix = match quality {
        VideoQualityMode::EcoQuality => "1080p10",
        VideoQualityMode::EcoSmooth => "720p20",
        VideoQualityMode::Balanced | VideoQualityMode::High => return None,
    };
    let normalized = source.to_string_lossy().replace('/', "\\").to_lowercase();
    let size = fs::metadata(source).map(|meta| meta.len()).unwrap_or(0);
    let mut key = normalized.into_bytes();
    key.push(0);
    key.extend_from_slice(&size.to_le_bytes());
    key.extend_from_slice(version);
    Some(
        paths
            .video_optimized_dir()
            .join(format!("{}-{suffix}.mp4", stable_hash(&key))),
    )
}

fn all_video_optimized_cache_paths(paths: &AppPaths, source: &Path) -> [PathBuf; 4] {
    [
        video_optimized_cache_path(paths, source, VideoQualityMode::EcoQuality)
            .expect("eco profile has a proxy"),
        video_optimized_cache_path(paths, source, VideoQualityMode::EcoSmooth)
            .expect("eco profile has a proxy"),
        legacy_video_optimized_cache_path(paths, source, VideoQualityMode::EcoQuality)
            .expect("eco profile has a legacy proxy"),
        legacy_video_optimized_cache_path(paths, source, VideoQualityMode::EcoSmooth)
            .expect("eco profile has a legacy proxy"),
    ]
}

fn is_optimized_video_file(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("mp4" | "pending")
    )
}

fn protected_optimized_path(active: Option<&Path>, optimized: Option<&Path>, path: &Path) -> bool {
    same_path_opt(active, path)
        || same_path_opt(optimized, path)
        || optimized.is_some_and(|optimized| {
            same_path_opt(Some(&optimized.with_extension("mp4.pending")), path)
        })
}

fn same_path_opt(a: Option<&Path>, b: &Path) -> bool {
    let Some(a) = a else {
        return false;
    };
    a.to_string_lossy()
        .replace('/', "\\")
        .eq_ignore_ascii_case(&b.to_string_lossy().replace('/', "\\"))
}

fn validate_video_header(header: &[u8], ext: &str) -> Result<()> {
    ensure!(header.len() >= 12, "视频文件头不完整");
    let valid = match ext.to_ascii_lowercase().as_str() {
        "mp4" | "mov" | "m4v" => {
            matches!(
                &header[4..8],
                b"ftyp" | b"moov" | b"mdat" | b"wide" | b"free" | b"skip"
            )
        }
        "mkv" | "webm" => header.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]),
        "avi" => header.starts_with(b"RIFF") && &header[8..12] == b"AVI ",
        _ => false,
    };
    ensure!(valid, "文件内容不是有效的 {ext} 视频格式");
    Ok(())
}

fn validate_video_file(path: &Path) -> Result<()> {
    let meta = fs::metadata(path)?;
    ensure!(
        meta.len() >= 1024 && meta.len() <= MAX_VIDEO_BYTES,
        "视频文件大小异常"
    );
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("mov");
    let mut file = fs::File::open(path)?;
    let mut header = [0u8; 64];
    let n = file.read(&mut header)?;
    validate_video_header(&header[..n], ext)
}

pub(crate) fn replace_file_atomically(pending: &Path, destination: &Path) -> Result<()> {
    let previous = destination.with_extension("previous");
    if destination.exists() {
        if previous.exists() {
            let _ = fs::remove_file(&previous);
        }
        fs::rename(destination, &previous)?;
    }
    if let Err(error) = fs::rename(pending, destination) {
        if previous.exists() {
            let _ = fs::rename(&previous, destination);
        }
        return Err(error.into());
    }
    if previous.exists() {
        let _ = fs::remove_file(previous);
    }
    Ok(())
}

fn bing_cache_path(paths: &AppPaths, image: &BingImage) -> PathBuf {
    paths.wallpapers.join("bing").join(format!(
        "{}-{}.jpg",
        image.date,
        stable_hash(image.url_base.as_bytes())
    ))
}

pub fn bing_thumbnail_cache_path(paths: &AppPaths, date: NaiveDate) -> PathBuf {
    paths
        .wallpapers
        .join("bing")
        .join("thumbs")
        .join(format!("{date}.jpg"))
}

fn stable_hash(bytes: &[u8]) -> String {
    // Stable cache identifier, not a trust or authentication decision.
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

fn valid_market(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 5
        && bytes[2] == b'-'
        && bytes[..2].iter().all(u8::is_ascii_alphabetic)
        && bytes[3..].iter().all(u8::is_ascii_alphabetic)
}

fn official_paper(value: &str) -> bool {
    let Some((scheme, rest)) = value.split_once("://") else {
        return false;
    };
    if !matches!(scheme, "http" | "https") {
        return false;
    }
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    host == "www.gov.cn" || host == "gov.cn"
}

fn trusted_bing_url(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("https://") else {
        return false;
    };
    matches!(
        rest.split('/').next(),
        Some("www.bing.com" | "cn.bing.com" | "bing.com")
    )
}

fn bing_url(value: &str) -> Result<String> {
    let url = if value.starts_with('/') && !value.starts_with("//") {
        format!("https://www.bing.com{value}")
    } else {
        value.to_owned()
    };
    ensure!(
        trusted_bing_url(&url),
        "Bing 返回了非 HTTPS 或未知域名的地址"
    );
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_streaming_has_idle_timeout_and_large_file_budget() {
        let agent = SyncService::streaming_agent();
        assert_eq!(
            agent.config().timeout_per_read(),
            Some(Duration::from_secs(60))
        );
        assert_eq!(
            agent.config().timeouts().recv_body,
            Some(Duration::from_secs(3600))
        );
        assert_eq!(
            agent.config().timeouts().connect,
            Some(Duration::from_secs(20))
        );
        assert_eq!(
            agent.config().timeouts().recv_response,
            Some(Duration::from_secs(30))
        );
    }

    #[test]
    fn apple_roots_are_embedded_and_agents_keep_transfer_budgets() {
        for der in [
            APPLE_ROOT_CA_G1_DER,
            APPLE_ROOT_CA_G2_DER,
            APPLE_ROOT_CA_G3_DER,
        ] {
            assert!(der.len() > 500);
            assert_eq!(der[0], 0x30, "X.509 certificate must be a DER sequence");
            assert_eq!(ureq::tls::Certificate::from_der(der).der(), der);
        }
        let thumbnail_agent = SyncService::apple_aerial_agent(false);
        assert_eq!(
            thumbnail_agent.config().timeouts().global,
            Some(Duration::from_secs(30))
        );
        let video_agent = SyncService::apple_aerial_agent(true);
        assert_eq!(video_agent.config().timeouts().global, None);
        assert_eq!(
            video_agent.config().timeout_per_read(),
            Some(Duration::from_secs(60))
        );
        assert_eq!(
            video_agent.config().timeouts().recv_body,
            Some(Duration::from_secs(3600))
        );
        assert!(SyncService::new().is_ok());
    }

    #[test]
    #[ignore = "requires live Apple Aerials HTTPS access"]
    fn live_apple_aerial_thumbnail_and_video_stream_succeeds() -> Result<()> {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-profiles")
            .join(format!(
                "apple-aerials-{}-{}",
                std::process::id(),
                Utc::now().timestamp_nanos_opt().unwrap()
            ));
        let paths = AppPaths::at(&root);
        let preset = crate::video_catalog()
            .iter()
            .find(|preset| preset.name == "Tahoe Day")
            .context("Tahoe Day preset missing")?;
        let result = (|| -> Result<()> {
            let thumbnail = SyncService::new()?.download_video_thumbnail(&paths, preset)?;
            let bytes = fs::read(thumbnail)?;
            assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
            validate_image_bytes(&bytes)?;
            println!("Tahoe Day thumbnail: valid PNG, {} bytes", bytes.len());

            let agent = SyncService::apple_aerial_agent(true);
            let mut response = SyncService::get_apple_aerial(
                &agent,
                SyncService::streaming_agent,
                &preset.video_url,
            )?;
            assert_eq!(response.status().as_u16(), 200);
            let total = response
                .headers()
                .get("content-length")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u64>().ok());
            assert!(total.is_some_and(|size| size > 10_000_000));
            let mut header = [0u8; 64];
            response.body_mut().as_reader().read_exact(&mut header)?;
            validate_video_header(&header, "mov")?;
            println!("Tahoe Day video: HTTP 200, Content-Length={total:?}, valid MOV header");
            drop(response);

            let cancel = AtomicBool::new(false);
            let mut streamed = 0;
            let error =
                SyncService::download_video_preset(&paths, preset, &cancel, |done, size| {
                    assert_eq!(size, total);
                    streamed = done;
                    if done >= 256 * 1024 {
                        cancel.store(true, Ordering::Relaxed);
                    }
                })
                .expect_err("test should stop the large transfer by cancellation");
            assert!(streamed >= 256 * 1024);
            assert!(error.to_string().contains("已取消下载"), "{error:#}");
            let destination = video_preset_cache_path(&paths, preset);
            assert!(!destination.exists());
            assert!(!destination.with_extension("mov.pending").exists());
            println!("Streamed {streamed} bytes over TLS; cancellation removed pending MOV");
            Ok(())
        })();
        let _ = fs::remove_dir_all(root);
        result
    }

    #[test]
    fn announcement_year_is_not_forced_to_equal_day_year() {
        let json = r#"{"year":2027,"papers":["https://www.gov.cn/zhengce/test.htm"],"days":[{"date":"2026-12-31","name":"元旦","isOffDay":true}]}"#;
        let data = HolidayDataset::parse(json, 2027).unwrap();
        assert_eq!(data.holidays()[0].source_year, 2027);
        assert_eq!(data.days[0].date.year(), 2026);
        assert!(HolidayDataset::parse(json, 2026).is_err());
    }

    #[test]
    fn duplicate_dates_and_untraceable_sources_are_rejected() {
        let json = r#"{"year":2026,"papers":["https://www.gov.cn/paper"],"days":[{"date":"2026-01-01","name":"元旦","isOffDay":true},{"date":"2026-01-01","name":"元旦","isOffDay":false}]}"#;
        assert!(HolidayDataset::parse(json, 2026).is_err());
        assert!(!official_paper("https://www.gov.cn.attacker.example/paper"));
        assert!(!official_paper("https://www.gov.cn@attacker.example/paper"));
        assert!(
            !HolidayDataset::parse(r#"{"year":2028,"papers":[],"days":[]}"#, 2028)
                .unwrap()
                .is_published()
        );
    }

    #[test]
    fn bounded_downloads_and_image_validation_reject_html() {
        assert!(read_bounded(Cursor::new(b"12345"), 4).is_err());
        assert!(validate_image_bytes(b"<html>not a photo</html>").is_err());
        assert!(bing_url("//attacker.example/image.jpg").is_err());
        assert!(bing_url("https://www.bing.com.attacker.example/image.jpg").is_err());
        assert_eq!(
            bing_url("/th?id=x").unwrap(),
            "https://www.bing.com/th?id=x"
        );
    }

    #[test]
    fn thumbnail_cache_is_validated_and_pruned_independently() {
        let root = std::env::temp_dir().join(format!(
            "deskweave-thumbnails-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let paths = AppPaths::at(&root);
        paths.ensure().unwrap();
        let image = BingImage {
            date: NaiveDate::from_ymd_opt(2026, 12, 7).unwrap(),
            title: String::new(),
            copyright: String::new(),
            copyright_link: String::new(),
            url: String::new(),
            // A cache hit must work without making a request.
            url_base: "https://untrusted.example/image".into(),
            cached_path: None,
        };
        let path = bing_thumbnail_cache_path(&paths, image.date);
        image::RgbImage::from_pixel(2, 2, image::Rgb([128, 64, 32]))
            .save(&path)
            .unwrap();
        let directory = path.parent().unwrap();
        for day in 1..=16 {
            let older =
                bing_thumbnail_cache_path(&paths, NaiveDate::from_ymd_opt(2026, 11, day).unwrap());
            let file = fs::File::create(&older).unwrap();
            file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(u64::from(day)))
                .unwrap();
        }
        let original = paths.wallpapers.join("bing").join("wallpaper.jpg");
        fs::write(&original, b"full-size image").unwrap();
        let metadata = directory.join("history.json");
        fs::write(&metadata, b"metadata").unwrap();
        let nested = directory.join("directory.jpg");
        fs::create_dir(&nested).unwrap();
        let service = SyncService::new().unwrap();
        assert_eq!(
            service.download_bing_thumbnail(&paths, &image).unwrap(),
            path
        );
        let thumbnails = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_file() && path.extension().is_some_and(|ext| ext == "jpg"))
            .count();
        assert_eq!(thumbnails, 14);
        assert!(!directory.join("2026-11-03.jpg").exists());
        assert!(directory.join("2026-11-04.jpg").exists());
        assert!(original.exists() && metadata.exists() && nested.is_dir());

        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(MAX_THUMBNAIL_BYTES + 1)
            .unwrap();
        assert!(service.download_bing_thumbnail(&paths, &image).is_err());
        fs::write(&path, b"<html>not a thumbnail</html>").unwrap();
        assert!(service.download_bing_thumbnail(&paths, &image).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn importing_a_local_image_keeps_the_original_file() {
        let root = std::env::temp_dir().join(format!(
            "deskweave-import-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap()
        ));
        fs::create_dir_all(&root).unwrap();
        let source = root.join("original.png");
        image::RgbaImage::from_pixel(2, 2, image::Rgba([128, 64, 32, 255]))
            .save(&source)
            .unwrap();
        let paths = AppPaths::at(root.join("app"));
        let imported = SyncService::import_local(&paths, &source).unwrap();
        assert!(source.exists());
        assert!(imported.exists());
        assert_eq!(fs::read(&source).unwrap(), fs::read(&imported).unwrap());
        assert_eq!(
            SyncService::import_local(&paths, &source).unwrap(),
            imported
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn proxy_cache_v2_invalidates_the_exact_legacy_key_without_changing_profile_suffixes() {
        let root = std::env::temp_dir().join(format!(
            "deskweave-video-cache-keys-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let paths = AppPaths::at(&root);
        paths.ensure().unwrap();
        let source = paths.video_local_dir().join("Original.MOV");
        let sample = b"original video bytes";
        fs::write(&source, sample).unwrap();

        // Reproduce the pre-versioning key independently of the production helper.
        let mut old_key = source
            .to_string_lossy()
            .replace('/', "\\")
            .to_lowercase()
            .into_bytes();
        old_key.push(0);
        old_key.extend_from_slice(&(sample.len() as u64).to_le_bytes());
        let old_hash = stable_hash(&old_key);
        let mut current_key = old_key;
        current_key.extend_from_slice(b"\0v2");
        let current_hash = stable_hash(&current_key);
        assert_ne!(old_hash, current_hash);

        let mut expected = Vec::new();
        for (quality, suffix) in [
            (VideoQualityMode::EcoQuality, "1080p10"),
            (VideoQualityMode::EcoSmooth, "720p20"),
        ] {
            // Access via the crate root also verifies the public reexport.
            let legacy =
                crate::legacy_video_optimized_cache_path(&paths, &source, quality).unwrap();
            let current = video_optimized_cache_path(&paths, &source, quality).unwrap();
            assert_eq!(
                legacy,
                paths
                    .video_optimized_dir()
                    .join(format!("{old_hash}-{suffix}.mp4"))
            );
            assert_eq!(
                current,
                paths
                    .video_optimized_dir()
                    .join(format!("{current_hash}-{suffix}.mp4"))
            );
            assert_ne!(legacy, current);
            expected.extend([legacy, current]);
        }
        let all = all_video_optimized_cache_paths(&paths, &source);
        assert_eq!(all.len(), 4);
        assert!(expected.iter().all(|path| all.contains(path)));
        for quality in [VideoQualityMode::Balanced, VideoQualityMode::High] {
            assert!(video_optimized_cache_path(&paths, &source, quality).is_none());
            assert!(legacy_video_optimized_cache_path(&paths, &source, quality).is_none());
        }
        assert_eq!(fs::read(&source).unwrap(), sample);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn local_video_import_and_cache_management_protect_active_file() {
        let root = std::env::temp_dir().join(format!(
            "deskweave-video-cache-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap()
        ));
        fs::create_dir_all(&root).unwrap();
        let source = root.join("clip.mp4");
        let mut sample = vec![0u8; 2048];
        sample[0..4].copy_from_slice(&[0, 0, 0, 24]);
        sample[4..8].copy_from_slice(b"ftyp");
        sample[8..12].copy_from_slice(b"isom");
        fs::write(&source, &sample).unwrap();

        let paths = AppPaths::at(root.join("app"));
        let cancel = AtomicBool::new(false);
        let mut last_progress = 0u64;
        let imported = SyncService::import_local_video(&paths, &source, &cancel, |done, total| {
            last_progress = done;
            assert_eq!(total, Some(sample.len() as u64));
        })
        .unwrap();
        assert_eq!(last_progress, sample.len() as u64);
        assert!(source.exists());
        assert!(imported.exists());
        assert_eq!(fs::read(&imported).unwrap(), sample);

        // Deduplicated re-import returns the same cached path.
        assert_eq!(
            SyncService::import_local_video(&paths, &source, &cancel, |_, _| {}).unwrap(),
            imported
        );

        // Add an extra preset video file to test summary & prune.
        let extra = paths.video_presets_dir().join("extra.mov");
        fs::write(&extra, &sample).unwrap();
        let quality = VideoQualityMode::EcoQuality;
        let active_proxy = video_optimized_cache_path(&paths, &imported, quality).unwrap();
        let active_other =
            video_optimized_cache_path(&paths, &imported, VideoQualityMode::EcoSmooth).unwrap();
        let active_legacy = [VideoQualityMode::EcoQuality, VideoQualityMode::EcoSmooth]
            .map(|mode| legacy_video_optimized_cache_path(&paths, &imported, mode).unwrap());
        let extra_proxies = all_video_optimized_cache_paths(&paths, &extra);
        assert_eq!(
            active_proxy.parent(),
            Some(paths.video_optimized_dir().as_path())
        );
        assert!(active_proxy.to_string_lossy().ends_with("-1080p10.mp4"));
        assert!(active_other.to_string_lossy().ends_with("-720p20.mp4"));
        assert_ne!(active_proxy, active_other);
        assert_ne!(active_proxy, extra_proxies[0]);
        assert_eq!(
            Some(active_proxy.clone()),
            video_optimized_cache_path(&paths, &imported, quality)
        );
        assert!(
            video_optimized_cache_path(&paths, &imported, VideoQualityMode::Balanced).is_none()
        );
        assert!(video_optimized_cache_path(&paths, &imported, VideoQualityMode::High).is_none());
        fs::write(&active_proxy, b"active proxy").unwrap();
        let active_pending = active_proxy.with_extension("mp4.pending");
        fs::write(&active_pending, b"pending").unwrap();
        fs::write(&active_other, b"other profile").unwrap();
        for proxy in &active_legacy {
            fs::write(proxy, b"legacy proxy").unwrap();
            fs::write(proxy.with_extension("mp4.pending"), b"pending").unwrap();
        }
        for proxy in &extra_proxies {
            fs::write(proxy, b"extra proxy").unwrap();
            fs::write(proxy.with_extension("mp4.pending"), b"pending").unwrap();
        }
        let legacy_bytes = active_legacy.len() * (b"legacy proxy".len() + b"pending".len());
        let extra_proxy_bytes = extra_proxies.len() * (b"extra proxy".len() + b"pending".len());
        let summary = SyncService::video_cache_summary(&paths, Some(&imported), quality);
        assert_eq!(summary.file_count, 2);
        // Both legacy profiles and their pending files are unused, even for the active source.
        assert_eq!(
            summary.unused_count,
            2 + active_legacy.len() * 2 + extra_proxies.len() * 2
        );
        assert_eq!(
            summary.total_bytes,
            (sample.len() * 2 + 12 + 7 + 13 + legacy_bytes + extra_proxy_bytes) as u64
        );
        assert_eq!(
            summary.unused_bytes,
            (sample.len() + 13 + legacy_bytes + extra_proxy_bytes) as u64
        );

        // Protect the selected source and current profile, not its unused other profile.
        assert!(
            SyncService::delete_cached_video(&paths, &imported, Some(&imported), quality).is_err()
        );
        let (removed, bytes) =
            SyncService::prune_unused_videos(&paths, Some(&imported), quality).unwrap();
        assert_eq!(
            removed,
            2 + active_legacy.len() * 2 + extra_proxies.len() * 2
        );
        assert_eq!(
            bytes,
            (sample.len() + 13 + legacy_bytes + extra_proxy_bytes) as u64
        );
        assert!(source.exists());
        assert!(imported.exists());
        assert!(active_proxy.exists());
        assert!(active_pending.exists());
        for proxy in &active_legacy {
            assert!(!proxy.exists());
            assert!(!proxy.with_extension("mp4.pending").exists());
        }
        assert!(!active_other.exists());
        assert!(!extra.exists());
        for proxy in &extra_proxies {
            assert!(!proxy.exists());
            assert!(!proxy.with_extension("mp4.pending").exists());
        }

        // Direct deletion removes both generations of both profiles and their pending files.
        fs::write(&extra, &sample).unwrap();
        for proxy in &extra_proxies {
            fs::write(proxy, b"extra proxy").unwrap();
            fs::write(proxy.with_extension("mp4.pending"), b"pending").unwrap();
        }
        assert_eq!(
            SyncService::delete_cached_video(&paths, &extra, Some(&imported), quality).unwrap(),
            (sample.len() + extra_proxy_bytes) as u64
        );
        assert!(!extra.exists());
        assert!(source.exists());
        assert!(imported.exists());
        assert!(active_proxy.exists());
        assert!(active_pending.exists());
        for proxy in &extra_proxies {
            assert!(!proxy.exists());
            assert!(!proxy.with_extension("mp4.pending").exists());
        }
        fs::write(&extra, b"changed source size").unwrap();
        assert_ne!(
            Some(extra_proxies[0].clone()),
            video_optimized_cache_path(&paths, &extra, quality)
        );

        // After switching modes, prune protects the new proxy and can remove the old one.
        fs::write(&active_other, b"other profile").unwrap();
        let other_pending = active_other.with_extension("mp4.pending");
        fs::write(&other_pending, b"pending").unwrap();
        SyncService::prune_unused_videos(&paths, Some(&imported), VideoQualityMode::EcoSmooth)
            .unwrap();
        assert!(imported.exists());
        assert!(active_other.exists());
        assert!(other_pending.exists());
        assert!(!active_proxy.exists());
        assert!(!active_pending.exists());

        // Reject invalid magic header.
        let fake = root.join("fake.mp4");
        fs::write(&fake, b"<html>not a video file at all</html>").unwrap();
        assert!(SyncService::import_local_video(&paths, &fake, &cancel, |_, _| {}).is_err());

        // Cancellation cleans up pending temp files.
        let canceled = AtomicBool::new(true);
        assert!(SyncService::import_local_video(&paths, &source, &canceled, |_, _| {}).is_err());

        fs::remove_dir_all(root).unwrap();
    }
}
