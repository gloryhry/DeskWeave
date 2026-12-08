//! Live network diagnostic. Requires an explicit scratch profile path and never touches AppData.
use anyhow::{Context, Result, bail};
use deskweave_core::{AppPaths, Store, SyncService};
use std::path::PathBuf;

fn main() -> Result<()> {
    let profile = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .context("用法: cargo run -p deskweave-core --example sync_check -- <临时 profile 目录>")?;
    let paths = AppPaths::at(profile);
    paths.ensure()?;
    let mut store = Store::open(&paths.database)?;
    let service = SyncService::new()?;
    let mut errors = Vec::new();
    println!("诊断 profile: {}", paths.root.display());

    for year in [2026, 2027] {
        match service.sync_holidays(&mut store, year, true) {
            Ok(report) => {
                println!(
                    "holiday {year}: {} / {} dates / {}",
                    report.status, report.count, report.message
                );
                if let Some(status) = store.sync_status(year)? {
                    println!("  source: {}", status.source_url);
                    println!("  papers: {}", status.papers.join(", "));
                    println!("  etag: {}", status.etag.as_deref().unwrap_or("(none)"));
                }
                if !matches!(report.status.as_str(), "updated" | "unchanged") {
                    errors.push(format!("holiday {year}: {}", report.status));
                }
            }
            Err(error) => {
                eprintln!("holiday {year}: {error:#}");
                errors.push(format!("holiday {year}: {error:#}"));
            }
        }
    }

    match service.refresh_bing_history(&paths, "zh-CN", true) {
        Ok(images) => {
            println!("Bing: {} metadata entries", images.len());
            if let Some(image) = images.first() {
                println!("  date: {}", image.date);
                println!("  title: {}", image.title);
                println!("  copyright: {}", image.copyright);
                println!("  copyright link: {}", image.copyright_link);
                match service.download_bing(&paths, image) {
                    Ok(path) => {
                        println!("  downloaded: {}", path.display());
                        println!("  bytes: {}", std::fs::metadata(path)?.len());
                    }
                    Err(error) => {
                        eprintln!("Bing image: {error:#}");
                        errors.push(format!("Bing image: {error:#}"));
                    }
                }
            }
        }
        Err(error) => {
            eprintln!("Bing metadata: {error:#}");
            errors.push(format!("Bing metadata: {error:#}"));
        }
    }

    if !errors.is_empty() {
        bail!("真实同步检查发现问题:\n{}", errors.join("\n"));
    }
    println!("真实同步检查通过。");
    Ok(())
}
