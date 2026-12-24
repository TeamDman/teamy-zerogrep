use sha2::Digest;
use sha2::Sha256;
use std::fmt::Write;
use std::fs;
use std::path::PathBuf;

/// SHA-256 of the generic placeholder `resources/main.ico` shipped in `teamy-rust-cli`.
const TEMPLATE_PLACEHOLDER_ICO_SHA256: &str =
    "44b47c236323efe91d323861e28aa18d18124f311c3d043fb025a1f8078d7f63";

#[test]
fn windows_resources_remain_wired_into_the_build() {
    let manifest = include_str!("../resources/app.manifest");
    assert!(manifest.contains("name=\"teamy-zerogrep\""));
    assert!(manifest.contains("PerMonitorV2,PerMonitor"));
    assert!(manifest.contains(">true/pm</dpiAware>"));
    assert!(manifest.contains("Microsoft.Windows.Common-Controls"));

    let resource = include_str!("../resources/app.rc");
    assert!(resource.contains("1 RT_MANIFEST \"app.manifest\""));
    assert!(resource.contains("main_icon ICON \"main.ico\""));

    let build = include_str!("../build.rs");
    assert!(build.contains("\"resources\""));
    assert!(build.contains("\"resources/app.rc\""));
    assert!(build.contains("\"resources/app.manifest\""));
    assert!(build.contains("\"resources/main.ico\""));
    assert!(build.contains(".manifest_required()"));
    assert!(build.contains("embed_resource::compile_for_everything("));

    let controller = include_str!("../src/gui/daemon_desktop_controller.rs");
    assert!(
        controller.contains(".with_icon(IconData::default())"),
        "eframe ViewportBuilder must suppress the built-in default icon on Windows"
    );

    let ico_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/main.ico");
    let ico_bytes = fs::read(&ico_path).expect("read resources/main.ico");
    let digest = Sha256::digest(ico_bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    assert_ne!(
        hex, TEMPLATE_PLACEHOLDER_ICO_SHA256,
        "resources/main.ico must not revert to the teamy-rust-cli template placeholder"
    );
}

#[cfg(windows)]
#[test]
fn built_executable_embeds_application_icon_at_standard_sizes() {
    use std::env;
    use std::ffi::c_void;
    use std::mem;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::FreeLibrary;
    use windows::Win32::Foundation::HINSTANCE;
    use windows::Win32::Graphics::Gdi::BITMAP;
    use windows::Win32::Graphics::Gdi::DeleteObject;
    use windows::Win32::Graphics::Gdi::GetObjectW;
    use windows::Win32::System::LibraryLoader::LOAD_LIBRARY_AS_DATAFILE;
    use windows::Win32::System::LibraryLoader::LOAD_LIBRARY_AS_IMAGE_RESOURCE;
    use windows::Win32::System::LibraryLoader::LoadLibraryExW;
    use windows::Win32::UI::WindowsAndMessaging::DestroyIcon;
    use windows::Win32::UI::WindowsAndMessaging::GetIconInfo;
    use windows::Win32::UI::WindowsAndMessaging::HICON;
    use windows::Win32::UI::WindowsAndMessaging::ICONINFO;
    use windows::Win32::UI::WindowsAndMessaging::IMAGE_ICON;
    use windows::Win32::UI::WindowsAndMessaging::LR_DEFAULTCOLOR;
    use windows::Win32::UI::WindowsAndMessaging::LoadImageW;
    use windows::core::PCWSTR;
    use windows::core::w;

    let executables = [
        PathBuf::from(env!("CARGO_BIN_EXE_teamy-zerogrep")),
        env::current_exe().expect("current test executable path"),
    ];

    for executable in executables {
        let wide_path: Vec<u16> = executable
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();
        // SAFETY: loads the PE image strictly as a non-executing resource datafile.
        let module = unsafe {
            LoadLibraryExW(
                PCWSTR(wide_path.as_ptr()),
                None,
                LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE,
            )
        }
        .unwrap_or_else(|error| {
            panic!(
                "failed to open executable resources for {}: {error}",
                executable.display()
            )
        });

        for size in [16_i32, 32, 256] {
            // SAFETY: loads an owned `HICON` copy (`!LR_SHARED`) from the open resource module.
            let handle = unsafe {
                LoadImageW(
                    Some(HINSTANCE(module.0)),
                    w!("main_icon"),
                    IMAGE_ICON,
                    size,
                    size,
                    LR_DEFAULTCOLOR,
                )
            }
            .unwrap_or_else(|error| {
                panic!(
                    "missing embedded main_icon ({size}x{size}) in {}: {error}",
                    executable.display()
                )
            });
            let hicon = HICON(handle.0);

            let mut info = ICONINFO::default();
            // SAFETY: inspects the owned `HICON` created above.
            unsafe { GetIconInfo(hicon, &raw mut info) }.expect("GetIconInfo succeeds");
            assert!(
                !info.hbmColor.is_invalid(),
                "expected color bitmap for {size}x{size}"
            );

            let mut bmp = BITMAP::default();
            let bmp_size = i32::try_from(mem::size_of::<BITMAP>()).expect("BITMAP size fits i32");
            // SAFETY: queries bitmap metadata for the owned `hbmColor` handle.
            let copied = unsafe {
                GetObjectW(
                    info.hbmColor.into(),
                    bmp_size,
                    Some((&raw mut bmp).cast::<c_void>()),
                )
            };
            assert_ne!(copied, 0, "GetObjectW failed for {size}x{size}");
            assert_eq!((bmp.bmWidth, bmp.bmHeight), (size, size));

            if !info.hbmColor.is_invalid() {
                // SAFETY: frees the owned color bitmap returned by `GetIconInfo`.
                let _ = unsafe { DeleteObject(info.hbmColor.into()) };
            }
            if !info.hbmMask.is_invalid() {
                // SAFETY: frees the owned mask bitmap returned by `GetIconInfo`.
                let _ = unsafe { DeleteObject(info.hbmMask.into()) };
            }
            // SAFETY: frees the owned `HICON` returned by `LoadImageW`.
            let _ = unsafe { DestroyIcon(hicon) };
        }

        // SAFETY: releases the datafile module opened by `LoadLibraryExW`.
        let _ = unsafe { FreeLibrary(module) };
    }
}
