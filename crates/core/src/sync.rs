use crate::{AppPaths, HolidayDay, Store, config::atomic_write};
use anyhow::{Context, Result, bail, ensure};
use chrono::{Datelike, Local, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    time::Duration,
};

const MAX_JSON_BYTES: u64 = 1024 * 1024;
const MAX_IMAGE_BYTES: u64 = 40 * 1024 * 1024;
const MAX_THUMBNAIL_BYTES: u64 = 2 * 1024 * 1024;
const MAX_CACHE_BYTES: u64 = 256 * 1024 * 1024;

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
        Ok(Self { agent })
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
}
