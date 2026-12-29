//! Read a user-selected encrypted file or PNG/JPEG, or sample the camera only after an explicit
//! click. Never persist camera frames or launch a URL embedded in an image.
use std::{path::PathBuf, sync::atomic::AtomicBool};
pub(super) const IMAGE: &str = "請選擇有效的 .mimoconfig 檔案或清晰的 PNG、JPEG 設定碼圖片。";
pub(super) const CAMERA: &str = "無法使用相機，請檢查權限或改用圖片匯入。";
type Result<T> = std::result::Result<T, &'static str>;
const BYTES: u64 = 20 * 1024 * 1024;

pub(super) fn scan(idx: usize, cancel: &AtomicBool) -> Result<String> {
    if idx == 1 {
        return camera(cancel);
    }
    if idx != 0 {
        return Err(IMAGE);
    }
    let Some(path) = pick()? else {
        return Ok(String::new());
    };
    use std::io::Read;
    let config = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("mimoconfig"));
    let max = if config { 128 * 1024 } else { BYTES };
    let file = std::fs::File::open(path).map_err(|_| IMAGE)?;
    let info = file.metadata().map_err(|_| IMAGE)?;
    if !info.is_file() || info.len() > max {
        return Err(IMAGE);
    }
    let mut data = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut data)
        .map_err(|_| IMAGE)?;
    if data.len() as u64 > max {
        return Err(IMAGE);
    }
    if config {
        return decode_config(&data);
    }
    decode(&data)
}

// The file contains exactly the same encrypted frames as the QR carousel.
// Reject incomplete or mixed documents before opening the password prompt.
fn decode_config(bytes: &[u8]) -> Result<String> {
    let text = std::str::from_utf8(bytes).map_err(|_| IMAGE)?;
    let frames = text
        .split_whitespace()
        .take(257)
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let batch = mimo_engine::transfer::collect(&frames).map_err(|_| IMAGE)?;
    if !batch.complete {
        return Err(IMAGE);
    }
    Ok(batch.frames.join("\n"))
}
fn decode(bytes: &[u8]) -> Result<String> {
    if bytes.len() as u64 > BYTES {
        return Err(IMAGE);
    }
    let format = image::guess_format(bytes).map_err(|_| IMAGE)?;
    if !matches!(format, image::ImageFormat::Jpeg | image::ImageFormat::Png) {
        return Err(IMAGE);
    }
    let mut input = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(96 * 1024 * 1024);
    input.limits(limits);
    let img = input.decode().map_err(|_| IMAGE)?;
    let pixels = if img.width().max(img.height()) > 2400 {
        img.thumbnail(2400, 2400).into_luma8()
    } else {
        img.into_luma8()
    };
    let mut scan = quircs::Quirc::default();
    let mut codes = Vec::new();
    for symbol in scan
        .identify(pixels.width() as usize, pixels.height() as usize, &pixels)
        .flatten()
        .take(128)
    {
        if let Ok(decoded) = symbol.decode()
            && let Ok(link) = String::from_utf8(decoded.payload)
            && link.starts_with("mimotrip://config/v1/")
        {
            codes.push(link);
        }
    }
    if codes.is_empty() {
        Err(IMAGE)
    } else {
        Ok(codes.join("\n"))
    }
}
#[cfg(windows)]
fn pick() -> Result<Option<PathBuf>> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    let filter: Vec<_> = "MimoTrip · Config / QR\0*.mimoconfig;*.png;*.jpg;*.jpeg\0\0"
        .encode_utf16()
        .collect();
    let mut path = vec![0u16; 32768];
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: filter.as_ptr(),
        lpstrFile: path.as_mut_ptr(),
        nMaxFile: path.len() as u32,
        Flags: OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_NOCHANGEDIR
            | OFN_EXPLORER
            | OFN_HIDEREADONLY,
        ..Default::default()
    };
    // All pointers refer to local buffers which outlive the blocking picker.
    if unsafe { GetOpenFileNameW(&mut dialog) } == 0 {
        return if unsafe { CommDlgExtendedError() } == 0 {
            Ok(None)
        } else {
            Err(IMAGE)
        };
    }
    let n = path.iter().position(|&x| x == 0).ok_or(IMAGE)?;
    Ok(Some(std::ffi::OsString::from_wide(&path[..n]).into()))
}
#[cfg(not(windows))]
fn pick() -> Result<Option<PathBuf>> {
    use std::process::Command;
    #[cfg(target_os="macos")]
    let out=Command::new("/usr/bin/osascript").args(["-e",r#"POSIX path of (choose file with prompt "MimoTrip · Config / QR" of type {"public.png","public.jpeg","mimoconfig"})"#]).output();
    #[cfg(not(target_os = "macos"))]
    let out = Command::new("zenity")
        .args([
            "--file-selection",
            "--title=MimoTrip · Config / QR",
            "--file-filter=*.mimoconfig *.png *.jpeg *.jpg",
        ])
        .output()
        .or_else(|_| {
            Command::new("kdialog")
                .args(["--getopenfilename", ".", "*.mimoconfig *.png *.jpg *.jpeg"])
                .output()
        });
    let out = out.map_err(|_| IMAGE)?;
    if !out.status.success() {
        return Ok(None);
    }
    Ok(Some(
        String::from_utf8(out.stdout)
            .map_err(|_| IMAGE)?
            .trim_end_matches('\n')
            .into(),
    ))
}
#[cfg(windows)]
fn camera(cancel: &AtomicBool) -> Result<String> {
    #[link(name = "runtimeobject")]
    unsafe extern "system" {
        fn RoInitialize(kind: u32) -> i32;
        fn RoUninitialize();
    }
    // Dedicated worker, video only. Do not initialize a microphone or write a photo.
    if unsafe { RoInitialize(1) } < 0 {
        return Err(CAMERA);
    }
    let value = run_capture(cancel);
    unsafe { RoUninitialize() }
    value.map_err(|_| CAMERA)?.ok_or(IMAGE)
}
#[cfg(windows)]
fn run_capture(cancel: &AtomicBool) -> windows::core::Result<Option<String>> {
    use windows::{
        Media::{
            Capture::{MediaCapture, MediaCaptureInitializationSettings, StreamingCaptureMode},
            MediaProperties::ImageEncodingProperties,
        },
        Storage::Streams::{DataReader, InMemoryRandomAccessStream},
    };
    let settings = MediaCaptureInitializationSettings::new()?;
    settings.SetStreamingCaptureMode(StreamingCaptureMode::Video)?;
    let cam = MediaCapture::new()?;
    cam.InitializeWithSettingsAsync(&settings)?.join()?;
    let jpeg = ImageEncodingProperties::CreateJpeg()?;
    let start = std::time::Instant::now();
    let mut result = None;
    while start.elapsed().as_secs() < 20 && !cancel.load(std::sync::atomic::Ordering::Acquire) {
        let stream = InMemoryRandomAccessStream::new()?;
        cam.CapturePhotoToStreamAsync(&jpeg, &stream)?.join()?;
        let n = stream.Size()?;
        if n == 0 || n > BYTES {
            break;
        }
        let input = stream.GetInputStreamAt(0)?;
        let reader = DataReader::CreateDataReader(&input)?;
        if reader.LoadAsync(n as u32)?.join()? == n as u32 {
            let mut buf = vec![0; n as usize];
            reader.ReadBytes(&mut buf)?;
            if let Ok(qr) = decode(&buf) {
                result = Some(qr);
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    cam.Close()?;
    Ok(result)
}
#[cfg(target_os = "macos")]
fn camera(cancel: &AtomicBool) -> Result<String> {
    unsafe extern "C" {
        fn mimo_scan_camera(
            dst: *mut u8,
            limit: usize,
            ctx: *const AtomicBool,
            stopped: extern "C" fn(*const AtomicBool) -> bool,
        ) -> i32;
    }
    extern "C" fn stopped(ctx: *const AtomicBool) -> bool {
        unsafe { (*ctx).load(std::sync::atomic::Ordering::Acquire) }
    }
    let mut frame = [0; 1024];
    // Synchronous capture. The output buffer and cancellation flag live until return.
    let len = unsafe { mimo_scan_camera(frame.as_mut_ptr(), frame.len(), cancel, stopped) };
    if len < 0 {
        return Err(CAMERA);
    }
    if len == 0 {
        return Err(IMAGE);
    }
    String::from_utf8(frame[..len as usize].to_vec()).map_err(|_| IMAGE)
}
#[cfg(not(any(target_os = "macos", windows)))]
fn camera(_: &AtomicBool) -> Result<String> {
    Err(CAMERA)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mimo_engine::transfer;
    #[test]
    fn config_attachment_is_ciphertext_only() {
        let mut input = transfer::Config::default();
        input
            .subscriptions
            .push("https://example.test/config".into());
        let password = &"p".repeat(12);
        let frames = transfer::seal(input.clone(), password).unwrap();
        let file = frames.join("\r\n");
        let text = decode_config(file.as_bytes()).unwrap();
        assert!(!text.contains("example.test"));
        assert!(
            transfer::open(
                &text.lines().map(str::to_owned).collect::<Vec<_>>(),
                password
            )
            .unwrap()
                == input
        );
        for invalid in [
            "https://example.test",
            "",
            "mimotrip://config/v1/aaaaaaaaaaaaaaaa/2/2/test",
        ] {
            assert!(decode_config(invalid.as_bytes()).is_err());
        }
    }
    #[test]
    fn rendered_qr_decodes_but_no_url_is_followed() {
        use std::io::Cursor;
        for payload in [
            "mimotrip://config/v1/".to_owned() + &"a".repeat(970),
            "https://example.test".to_owned(),
        ] {
            let grid = crate::quick_rules::bitmap(&payload);
            let n = grid.lines().count();
            let mut pixels = image::GrayImage::from_pixel(
                ((n + 8) * 4) as u32,
                ((n + 8) * 4) as u32,
                image::Luma([255]),
            );
            for (y, line) in grid.lines().enumerate() {
                for (x, bit) in line.bytes().enumerate() {
                    if bit == b'1' {
                        for a in 0..4 {
                            for b in 0..4 {
                                pixels.put_pixel(
                                    (16 + x * 4 + a) as u32,
                                    (16 + y * 4 + b) as u32,
                                    image::Luma([0]),
                                );
                            }
                        }
                    }
                }
            }
            let mut buf = Cursor::new(Vec::new());
            pixels.write_to(&mut buf, image::ImageFormat::Png).unwrap();
            if payload.starts_with("https") {
                assert!(decode(buf.get_ref()).is_err());
            } else {
                assert_eq!(decode(buf.get_ref()).unwrap(), payload);
            }
        }
    }
    #[test]
    #[ignore = "Requires synthetic ConfigEncryptedQR XCTest screenshot"]
    fn iphone_config_image() {
        let image = std::fs::read(std::env::var_os("MIMO_QA_QR").unwrap()).unwrap();
        let frames = decode(&image).unwrap();
        let config = transfer::open(&[frames], &"q".repeat(12)).unwrap();
        assert_eq!(config.nodes[0].name, "Osaka Edge");
        assert_eq!(config.subscriptions.len(), 1);
        assert!(!config.groups.is_empty());
    }
}
