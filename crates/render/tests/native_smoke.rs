#![cfg(windows)]

use deskweave_render::{
    Canvas, FontWeight, Glyph, Rect, TextAlign, TextStyle, VAlign, prepare_background,
};
use windows::{
    Win32::{
        Foundation::HWND,
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
        UI::WindowsAndMessaging::*,
    },
    core::{Result, w},
};

struct Window(HWND);
impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

struct Com;
impl Drop for Com {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

/// Creates only a hidden test HWND. Never reparents, hides Explorer icons,
/// registers startup entries, or modifies a user's desktop wallpaper.
#[test]
#[ignore = "requires an interactive Windows desktop and GPU/WARP"]
fn hidden_native_canvas_decodes_draws_resizes_and_recreates() -> Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
    }
    let _com = Com;
    let window = Window(unsafe {
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            w!("STATIC"),
            w!("DeskWeave renderer smoke"),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            640,
            480,
            None,
            None,
            None,
            None,
        )?
    });
    let path =
        std::env::temp_dir().join(format!("deskweave-render-smoke-{}.bmp", std::process::id()));
    // 2x2 uncompressed 24-bit BMP, padded to an 8-byte row.
    let mut bmp = vec![0u8; 70];
    bmp[0..2].copy_from_slice(b"BM");
    bmp[2..6].copy_from_slice(&70u32.to_le_bytes());
    bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
    bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
    bmp[18..22].copy_from_slice(&2u32.to_le_bytes());
    bmp[22..26].copy_from_slice(&2u32.to_le_bytes());
    bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
    bmp[28..30].copy_from_slice(&24u16.to_le_bytes());
    bmp[54..70].copy_from_slice(&[0, 0, 255, 0, 255, 0, 0, 0, 255, 0, 0, 255, 255, 255, 0, 0]);
    std::fs::write(&path, bmp).unwrap();
    let worker_path = path.clone();
    let prepared = std::thread::spawn(move || prepare_background(&worker_path, 640, 480))
        .join()
        .unwrap()?;
    assert_eq!(prepared.source_dimensions(), (2, 2));
    let mut canvas = Canvas::new(window.0)?;
    canvas.set_shared_backdrop(&prepared, (640.0, 480.0), "fill", 0.15)?;
    let shared_luminance = canvas.shared_backdrop_luminance();
    assert!(shared_luminance > 0.0 && shared_luminance < prepared.luminance());
    let peer_window = Window(unsafe {
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            w!("STATIC"),
            w!("DeskWeave renderer shared smoke"),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            320,
            240,
            None,
            None,
            None,
            None,
        )?
    });
    let mut peer = Canvas::new(peer_window.0)?;
    assert_eq!(peer.shared_backdrop_luminance(), shared_luminance);
    for index in 0..129 {
        canvas.register_thumbnail(
            &format!("image-{index}"),
            prepare_background(&path, 160, 90)?,
        )?;
    }
    canvas.set_prepared_background(prepared)?;
    canvas.begin();
    canvas.clear([0.0, 0.0, 0.0, 0.0]);
    canvas.background(Rect::new(0.0, 0.0, 600.0, 400.0), "fill", 0.15, 2.0);
    canvas.round_rect(
        Rect::new(10.0, 10.0, 200.0, 160.0),
        16.0,
        [0.1, 0.1, 0.1, 0.7],
    );
    canvas.text(
        "日历 · 备忘",
        Rect::new(20.0, 20.0, 190.0, 60.0),
        18.0,
        [1.0; 4],
    );
    canvas.frosted_card(
        Rect::new(10.0, 10.0, 220.0, 180.0),
        (120.0, 80.0),
        16.0,
        [0.12, 0.14, 0.18, 0.4],
        [1.0, 1.0, 1.0, 0.25],
        [0.1, 0.1, 0.1, 1.0],
        0.2,
    );
    canvas.push_clip(Rect::new(0.0, 0.0, 640.0, 480.0));
    canvas.push_rounded_clip(Rect::new(12.0, 12.0, 218.0, 178.0), 12.0);
    canvas.stroke_round_rect(Rect::new(20.0, 80.0, 180.0, 120.0), 8.0, 1.5, [1.0; 4]);
    canvas.fill_circle(40.0, 145.0, 8.0, [0.2, 0.5, 0.9, 1.0]);
    canvas.stroke_circle(70.0, 145.0, 8.0, 1.5, [1.0; 4]);
    canvas.rainbow_circle(100.0, 145.0, 9.0);
    assert!(!canvas.draw_thumbnail("image-0", Rect::new(240.0, 10.0, 300.0, 60.0), 6.0));
    assert!(canvas.draw_thumbnail("image-128", Rect::new(120.0, 125.0, 180.0, 165.0), 6.0));
    canvas.pop_rounded_clip();
    canvas.pop_clip();
    for (index, weight) in [
        FontWeight::Regular,
        FontWeight::Medium,
        FontWeight::SemiBold,
        FontWeight::Bold,
    ]
    .into_iter()
    .enumerate()
    {
        canvas.text_styled(
            "日历 · 备忘\nwrapped text",
            Rect::new(
                240.0,
                10.0 + index as f32 * 44.0,
                440.0,
                52.0 + index as f32 * 44.0,
            ),
            TextStyle {
                size: 16.0,
                weight,
                align: [
                    TextAlign::Left,
                    TextAlign::Center,
                    TextAlign::Right,
                    TextAlign::Left,
                ][index],
                valign: [VAlign::Top, VAlign::Center, VAlign::Bottom, VAlign::Top][index],
                wrap: index % 2 == 0,
                strikethrough: index == 3,
            },
            [1.0; 4],
        );
    }
    for (index, glyph) in [
        Glyph::Folder,
        Glyph::Grid4,
        Glyph::Image,
        Glyph::ImagePlus,
        Glyph::Video,
        Glyph::Play,
        Glyph::Pause,
        Glyph::Download,
        Glyph::Calendar,
        Glyph::Settings,
        Glyph::Pencil,
        Glyph::Trash,
        Glyph::Pin,
        Glyph::PinFilled,
        Glyph::Check,
        Glyph::ChevronLeft,
        Glyph::ChevronRight,
        Glyph::ChevronDown,
        Glyph::ChevronUp,
        Glyph::Close,
        Glyph::MoreDots,
        Glyph::Plus,
        Glyph::Lock,
        Glyph::Unlock,
        Glyph::Refresh,
    ]
    .into_iter()
    .enumerate()
    {
        let x = 10.0 + (index % 12) as f32 * 28.0;
        let y = 200.0 + (index / 12) as f32 * 28.0;
        canvas.glyph(glyph, Rect::new(x, y, x + 24.0, y + 24.0), [1.0; 4], 1.5);
    }
    canvas.end()?;
    peer.begin();
    peer.clear([0.0; 4]);
    peer.frosted_card(
        Rect::new(10.0, 10.0, 220.0, 180.0),
        (200.0, 160.0),
        16.0,
        [0.1, 0.1, 0.1, 0.2],
        [1.0, 1.0, 1.0, 0.2],
        [0.1, 0.1, 0.1, 1.0],
        0.2,
    );
    peer.end()?;
    canvas.resize(320, 240)?;
    for dpi in [96.0, 144.0, 192.0] {
        canvas.set_dpi(dpi);
        for mode in ["fill", "fit", "center"] {
            canvas.begin();
            canvas.clear([0.0; 4]);
            canvas.background(
                Rect::new(0.0, 0.0, 320.0 * 96.0 / dpi, 240.0 * 96.0 / dpi),
                mode,
                0.1,
                12.0,
            );
            canvas.text_centered("2026", Rect::new(0.0, 0.0, 100.0, 40.0), 20.0, [1.0; 4]);
            canvas.end()?;
        }
    }
    canvas.set_dpi(144.0);
    canvas.recover()?;
    assert_eq!(canvas.shared_backdrop_luminance(), shared_luminance);
    canvas.begin();
    canvas.clear([0.0; 4]);
    assert!(!canvas.draw_thumbnail("image-128", Rect::new(0.0, 0.0, 50.0, 50.0), 4.0));
    canvas.end()?;
    canvas.clear_thumbnails();
    peer.clear_shared_backdrop();
    assert_eq!(peer.shared_backdrop_luminance(), 0.25);
    canvas.clear_shared_backdrop();
    canvas.begin();
    canvas.frosted_card(
        Rect::new(10.0, 10.0, 100.0, 100.0),
        (0.0, 0.0),
        12.0,
        [0.1, 0.1, 0.1, 0.4],
        [1.0, 1.0, 1.0, 0.2],
        [0.1, 0.1, 0.1, 1.0],
        0.1,
    );
    canvas.end()?;
    drop(peer);
    drop(canvas);
    let _ = std::fs::remove_file(path);
    Ok(())
}

/// Exercises successive BGRA uploads and monitor-aligned frosted rendering
/// without a decoder dependency or any changes to desktop wallpaper state.
#[test]
#[ignore = "requires an interactive Windows desktop and GPU/WARP"]
fn hidden_native_canvas_updates_video_and_shared_frosted_backdrop() -> Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
    }
    let _com = Com;
    let make_window = || -> Result<Window> {
        Ok(Window(unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP,
                w!("STATIC"),
                w!("DeskWeave video renderer smoke"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                640,
                480,
                None,
                None,
                None,
                None,
            )?
        }))
    };
    let window = make_window()?;
    let peer_window = make_window()?;
    let mut canvas = Canvas::new_opaque(window.0)?;
    let mut peer = Canvas::new(peer_window.0)?;
    assert!(canvas.set_present_scale(f32::NAN, 1.0).is_err());
    let _adapter = canvas.d3d_adapter_luid()?;
    assert!(
        canvas
            .update_video_frame_cpu(&[0; 3], (1, 1), (1, 1))
            .is_err()
    );
    assert!(
        canvas
            .sync_shared_backdrop_from_background((640.0, 480.0), "fill", 0.1)
            .is_err()
    );
    for dpi in [96.0, 144.0, 192.0] {
        canvas.set_dpi(dpi);
        peer.set_dpi(dpi);
        let monitor = (640.0 * 96.0 / dpi, 480.0 * 96.0 / dpi);
        for (mode, scale) in [("fill", 0.25), ("fit", 0.5), ("center", 1.0)] {
            canvas.resize((640.0 * scale) as u32, (480.0 * scale) as u32)?;
            canvas.set_present_scale(scale, scale)?;
            for bgra in [
                [255, 255, 255, 255],
                [0, 0, 0, 255],
                [0, 0, 255, 255],
                [0, 255, 0, 255],
            ] {
                let pixels = bgra.repeat(640 * 360);
                canvas.update_video_frame_cpu(&pixels, (640, 360), (3840, 2160))?;
                canvas.sync_shared_backdrop_from_background(monitor, mode, 0.1)?;
                assert_eq!(
                    peer.shared_backdrop_luminance(),
                    canvas.shared_backdrop_luminance()
                );
                if bgra == [0, 0, 0, 255] {
                    assert_eq!(peer.shared_backdrop_luminance(), 0.0);
                }
                if bgra == [255, 255, 255, 255] {
                    assert!(peer.shared_backdrop_luminance() > 0.7);
                }
                canvas.begin();
                canvas.clear([0.0; 4]);
                canvas.background(Rect::new(0.0, 0.0, monitor.0, monitor.1), mode, 0.1, 12.0);
                canvas.end()?;
                for radius in [0.0, 16.0] {
                    peer.begin();
                    peer.clear([0.0; 4]);
                    peer.frosted_card(
                        Rect::new(10.0, 10.0, 220.0, 180.0),
                        (80.0, 40.0),
                        radius,
                        [0.1, 0.1, 0.1, 0.2],
                        [1.0, 1.0, 1.0, 0.2],
                        [0.1, 0.1, 0.1, 1.0],
                        0.2,
                    );
                    peer.end()?;
                }
            }
        }
    }
    let second_peer_window = make_window()?;
    let mut second_peer = Canvas::new(second_peer_window.0)?;
    for dpi in [96.0, 144.0, 192.0] {
        canvas.set_dpi(dpi);
        peer.set_dpi(dpi);
        second_peer.set_dpi(dpi);
        let monitor = (640.0 * 96.0 / dpi, 480.0 * 96.0 / dpi);
        for mode in ["fill", "fit", "center"] {
            canvas.clear_live_video_backdrop();
            assert!(canvas.sync_live_video_backdrop(monitor, mode, 0.0)?);
            for (pane, radius, origin) in [
                (&mut peer, 16.0, (80.0, 40.0)),
                (&mut second_peer, 0.0, (220.0, 60.0)),
            ] {
                pane.begin();
                pane.clear([0.0; 4]);
                pane.frosted_card(
                    Rect::new(10.0, 10.0, 220.0, 180.0),
                    origin,
                    radius,
                    [0.1, 0.1, 0.1, 0.2],
                    [1.0, 1.0, 1.0, 0.2],
                    [0.1, 0.1, 0.1, 1.0],
                    0.2,
                );
                pane.end()?;
            }
            for bgra in [[0, 0, 0, 255], [255; 4], [0, 0, 255, 255], [0, 255, 0, 255]] {
                canvas.update_video_frame_cpu(&bgra.repeat(640 * 360), (640, 360), (3840, 2160))?;
                assert!(!canvas.sync_live_video_backdrop(monitor, mode, 0.0)?);
                canvas.begin();
                canvas.clear([0.0, 0.0, 0.0, 1.0]);
                canvas.background(Rect::new(0.0, 0.0, monitor.0, monitor.1), mode, 0.0, 12.0);
                canvas.end()?;
                // Deliberately do not redraw either peer. Their DComp content
                // comes from the shared composition surface that just advanced.
                assert_eq!(
                    peer.shared_backdrop_luminance(),
                    canvas.shared_backdrop_luminance()
                );
                assert_eq!(
                    second_peer.shared_backdrop_luminance(),
                    canvas.shared_backdrop_luminance()
                );
                if bgra == [0, 0, 0, 255] {
                    assert_eq!(peer.shared_backdrop_luminance(), 0.0);
                }
                if bgra == [255; 4] {
                    assert!(peer.shared_backdrop_luminance() > 0.99);
                }
            }
            peer.begin();
            peer.clear([0.0; 4]);
            peer.frosted_card(
                Rect::new(10.0, 10.0, 220.0, 180.0),
                (80.0, 40.0),
                16.0,
                [0.1, 0.1, 0.1, 1.0],
                [0.0; 4],
                [0.0; 4],
                0.0,
            );
            peer.end()?;
            canvas.clear_live_video_backdrop();
            canvas.sync_shared_backdrop_from_background(monitor, mode, 0.2)?;
            second_peer.begin();
            second_peer.clear([0.0; 4]);
            second_peer.frosted_card(
                Rect::new(10.0, 10.0, 220.0, 180.0),
                (220.0, 60.0),
                0.0,
                [0.1, 0.1, 0.1, 0.2],
                [0.0; 4],
                [0.0; 4],
                0.0,
            );
            second_peer.end()?;
        }
    }
    // Source dimension changes recreate resources; recovery must never open a
    // video path through WIC, and the next decoded frame resumes the pipeline.
    canvas.update_video_frame_cpu(&[0, 0, 255, 255].repeat(32 * 18), (32, 18), (1920, 1080))?;
    canvas.sync_shared_backdrop_from_background((640.0, 480.0), "fill", 0.2)?;
    canvas.resize(320, 240)?;
    canvas.set_present_scale(0.5, 0.5)?;
    canvas.recover()?;
    canvas.update_video_frame_cpu(&[255, 0, 0, 255].repeat(32 * 18), (32, 18), (1920, 1080))?;
    canvas.begin();
    canvas.clear([0.0, 0.0, 0.0, 1.0]);
    canvas.background(Rect::new(0.0, 0.0, 320.0, 240.0), "fill", 0.2, 18.0);
    canvas.end()?;
    canvas.sync_shared_backdrop_from_background((640.0, 480.0), "fill", 0.2)?;
    Ok(())
}

/// Optional real decoder coverage. NativeGraphics stays usable without fixtures;
/// set the two documented environment variables to exercise the owned GPU path.
#[test]
#[ignore = "requires an interactive GPU desktop; FFmpeg fixture is optional"]
fn hidden_native_canvas_presents_owned_shared_decoder_frames() -> Result<()> {
    use deskweave_render::video::{VideoFrame, VideoPlayer};
    use std::{
        path::PathBuf,
        sync::mpsc,
        time::{Duration, Instant},
    };
    use windows::{Win32::Foundation::E_FAIL, core::Error};

    let Some(source) = std::env::var_os("DESKWEAVE_VIDEO_TEST_FILE") else {
        eprintln!(
            "owned decoder smoke skipped: set DESKWEAVE_VIDEO_TEST_FILE and DESKWEAVE_FFMPEG_DIR"
        );
        return Ok(());
    };
    let runtime =
        PathBuf::from(std::env::var_os("DESKWEAVE_FFMPEG_DIR").expect("set FFmpeg runtime path"));
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
    }
    let _com = Com;
    let window = Window(unsafe {
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            w!("STATIC"),
            w!("Owned shared video smoke"),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            640,
            360,
            None,
            None,
            None,
            None,
        )?
    });
    let mut canvas = Canvas::new_opaque(window.0)?;
    canvas.resize(320, 180)?;
    canvas.set_dpi(144.0);
    canvas.set_present_scale(0.5, 0.5)?;
    let adapter = canvas.d3d_adapter_luid()?;
    let (sender, receiver) = mpsc::channel();
    let mut player = VideoPlayer::start(
        runtime,
        PathBuf::from(source),
        None,
        adapter,
        (640, 360),
        24,
        false,
        move || {
            let _ = sender.send(());
        },
    )?;
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut shared_frames = 0;
    let mut cpu_frames = 0;
    while shared_frames + cpu_frames < 18 {
        receiver
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|error| Error::new(E_FAIL, format!("decoder frame notification: {error}")))?;
        if let Some(error) = player.last_error() {
            return Err(Error::new(E_FAIL, error));
        }
        let Some(frame) = player.try_take_frame() else {
            continue;
        };
        match frame {
            VideoFrame::SharedTexture(frame) => {
                if !canvas.update_video_frame_shared_owned(frame)? {
                    continue;
                }
                shared_frames += 1;
            }
            VideoFrame::CpuBgra(frame) => {
                canvas.update_video_frame_cpu(&frame.pixels, frame.size, frame.original)?;
                cpu_frames += 1;
            }
        }
        let mode = ["fill", "fit", "center"][(shared_frames + cpu_frames) % 3];
        if (shared_frames + cpu_frames) % 6 == 0 {
            canvas.sync_shared_backdrop_from_background((640.0 / 1.5, 360.0 / 1.5), mode, 0.15)?;
        }
        canvas.begin();
        canvas.clear([0.0, 0.0, 0.0, 1.0]);
        canvas.background(
            Rect::new(0.0, 0.0, 640.0 / 1.5, 360.0 / 1.5),
            mode,
            0.15,
            12.0,
        );
        canvas.end()?;
    }
    assert!(
        shared_frames > 0,
        "fixture used only CPU fallback; owned shared GPU path was not exercised"
    );
    // Switching to CPU must return the held GPU surface before decoder shutdown.
    canvas.update_video_frame_cpu(&[0, 0, 255, 255].repeat(32 * 18), (32, 18), (1920, 1080))?;
    player.stop();
    canvas.recover()?;
    canvas.update_video_frame_cpu(&[255, 0, 0, 255].repeat(32 * 18), (32, 18), (1920, 1080))?;
    canvas.begin();
    canvas.clear([0.0, 0.0, 0.0, 1.0]);
    canvas.background(
        Rect::new(0.0, 0.0, 640.0 / 1.5, 360.0 / 1.5),
        "fill",
        0.0,
        12.0,
    );
    canvas.end()?;
    eprintln!("owned shared frames={shared_frames}, CPU fallback frames={cpu_frames}");
    Ok(())
}
